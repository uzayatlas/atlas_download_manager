//! `HttpDownloadJob`, `HttpPartDownloader`, `PartDownloader` and `SimpleDownloadDestination`.

use std::collections::VecDeque;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::error::DownloadError;
use crate::parts::{RangedPart, split_to_range};
use crate::{AttemptEnd, Inner, Job, JobStatus, prepare_folder, run_with_retries, setup_failed};

/// `DEFAULT_BUFFER_SIZE` of Kotlin: the read size the safe zone is measured against.
const BUFFER_SIZE: i64 = 8192;

pub(crate) async fn run(inner: Arc<Inner>, job: Arc<Job>) {
    // `actualBoot`: two or more saved parts mean the server supported ranges before.
    job.update(|st| {
        if !st.booted {
            st.booted = true;
            st.supports_concurrent = (st.parts.len() >= 2).then_some(true);
        }
    });
    let file = output_target(&inner, &job);
    run_with_retries(
        &inner,
        &job,
        |first| attempt(inner.clone(), job.clone(), file.clone(), first),
        || finish(inner.clone(), job.clone(), file.clone()),
    )
    .await;
}

/// The file the parts are written to: the output file, or `<name>.dl-<id>.atdm.part`.
pub(crate) fn output_target(inner: &Inner, job: &Job) -> PathBuf {
    let out = job.output_file();
    if inner.settings().append_extension_to_incomplete_downloads {
        incomplete_file(&out, job.id)
    } else {
        out
    }
}

/// `IncompleteFileUtil.addIncompleteIndicator`.
pub fn incomplete_file(file: &Path, id: u64) -> PathBuf {
    let ext = format!(".dl-{id}.atdm.part");
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.ends_with(&ext) {
        return file.to_path_buf();
    }
    let parent = file.parent().unwrap_or(Path::new(""));
    let keep = if cfg!(windows) {
        let parent_len = parent.to_string_lossy().chars().count() + 1;
        259usize.saturating_sub(parent_len + ext.len())
    } else {
        255 - ext.len()
    };
    let trimmed: String = name.chars().take(keep).collect();
    parent.join(trimmed + &ext)
}

/// A `.part` file of an earlier version, whose name has other letters between the id and
/// `.part`, gets the name of this one, so that the download goes on.
pub fn keep_part_file(out: &Path, id: u64) {
    let new = incomplete_file(out, id);
    if new.exists() {
        return;
    }
    let name = new.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let Some(start) = name.strip_suffix("atdm.part") else {
        return;
    };
    let entries = new.parent().and_then(|p| std::fs::read_dir(p).ok());
    for entry in entries.into_iter().flatten().flatten() {
        let old = entry.file_name().to_string_lossy().into_owned();
        let middle = old.strip_prefix(start).and_then(|r| r.strip_suffix(".part"));
        if middle.is_some_and(|m| m.len() == 4 && m.chars().all(|c| c.is_ascii_lowercase())) {
            if let Err(e) = std::fs::rename(entry.path(), &new) {
                eprintln!("can't rename {}: {e}", entry.path().display());
            }
            return;
        }
    }
}

async fn finish(inner: Arc<Inner>, job: Arc<Job>, file: PathBuf) -> Result<(), DownloadError> {
    // `SimpleDownloadDestination.onAllPartsCompleted`.
    if inner.settings().append_extension_to_incomplete_downloads && file.exists() {
        let out = job.output_file();
        if out.exists() {
            let _ = std::fs::remove_file(&out);
        }
        std::fs::rename(&file, &out).map_err(|e| {
            DownloadError::Other(format!(
                "failed to move .part file to the actual output file! {e}"
            ))
        })?;
    }
    // `onDownloadFinishedBeforeSave`: a blind single part gives the length.
    job.update(|st| {
        if st.content_length == -1 && st.parts.len() == 1 {
            st.content_length = st.parts[0].how_much_proceed();
        }
    });
    // `updateLastModified`. Kotlin sets it on the `.part` file it has just moved away when
    // the incomplete extension is on, so the finished file kept the time of the download;
    // here the finished file takes it.
    apply_last_modified(&job, &job.output_file());
    Ok(())
}

/// `updateLastModified`: the file takes the server's `Last-Modified` time when it was asked
/// for (`setLastModified` after the file was prepared); errors are ignored, as in Kotlin.
pub(crate) fn apply_last_modified(job: &Job, file: &Path) {
    let Some(ms) = job
        .state
        .lock()
        .expect("state lock")
        .requested_last_modified
    else {
        return;
    };
    let epoch = std::time::UNIX_EPOCH;
    let delta = std::time::Duration::from_millis(ms.unsigned_abs());
    let time = if ms >= 0 {
        epoch.checked_add(delta)
    } else {
        epoch.checked_sub(delta)
    };
    if let (Some(time), Ok(f)) = (time, std::fs::OpenOptions::new().write(true).open(file)) {
        let _ = f.set_modified(time);
    }
}

async fn attempt(inner: Arc<Inner>, job: Arc<Job>, file: PathBuf, first: bool) -> AttemptEnd {
    {
        let st = job.state.lock().expect("state lock");
        if !st.parts.is_empty() && st.parts.iter().all(RangedPart::is_completed) {
            return AttemptEnd::Finished;
        }
    }
    job.update(|st| st.job_status = JobStatus::Resuming);
    if let Err(e) = fetch_and_validate(&inner, &job).await {
        return setup_failed(e, first);
    }
    if let Err(e) = create_parts(&inner, &job) {
        return setup_failed(e, first);
    }
    job.update(|st| {
        st.job_status = JobStatus::PreparingFile;
        st.prepare_percent = Some(0);
    });
    let sparse = inner.settings().use_sparse_file_allocation;
    if let Err(e) = prepare_destination(&job, &file, sparse).await {
        return setup_failed(e, first);
    }
    // `destination.setLastModified(serverLastModified.takeIf { useServerLastModifiedTime })`.
    let use_server_time = inner.settings().use_server_last_modified_time;
    {
        let mut st = job.state.lock().expect("state lock");
        st.requested_last_modified = st.server_last_modified.filter(|_| use_server_time);
    }
    job.started();
    download_parts(inner, job, file).await
}

/// `fetchDownloadInfoAndValidate`.
async fn fetch_and_validate(inner: &Inner, job: &Job) -> Result<(), DownloadError> {
    let response = inner.client().test(&job.credentials()).await?;
    response.expect_success()?;
    let mut st = job.state.lock().expect("state lock");
    if st.supports_concurrent == Some(true) && !response.resume_support() {
        return Err(DownloadError::ServerResumeSupportChanged);
    }
    st.supports_concurrent = Some(response.resume_support());
    st.server_last_modified = response.last_modified().and_then(crate::http_date::parse);
    if response.is_web_page() {
        if job.name().to_ascii_lowercase().ends_with(".html") {
            st.strict = false;
            st.supports_concurrent = Some(false);
            st.content_length = -1;
            st.etag = None;
        } else {
            return Err(DownloadError::GotAWebPage);
        }
    }
    let total = response.total_length().map(|t| t as i64);
    let new_etag = response.etag().map(str::to_string);
    if st.content_length == -1 {
        st.content_length = total.unwrap_or(-1);
        st.etag = new_etag;
    } else {
        if total != Some(st.content_length) {
            return Err(DownloadError::LengthChanged {
                old: st.content_length,
                new: total.unwrap_or(-1),
            });
        }
        if let (Some(old), Some(new)) = (&st.etag, &new_etag)
            && old != new
        {
            return Err(DownloadError::ETagChanged {
                old: old.clone(),
                new: new.clone(),
            });
        }
    }
    drop(st);
    job.changed.send_modify(|v| *v += 1);
    Ok(())
}

/// `createPartsIfNotCreated`.
fn create_parts(inner: &Inner, job: &Job) -> Result<(), DownloadError> {
    let mut st = job.state.lock().expect("state lock");
    if !st.parts.is_empty() {
        return Ok(());
    }
    let length = st.content_length;
    st.parts = if length == -1 {
        vec![RangedPart::new(0, None)]
    } else if st.supports_concurrent == Some(true) {
        split_to_range(
            length,
            inner.settings().min_part_size,
            st.preferred_connection_count
                .map_or(inner.settings().thread_count as i64, i64::from),
        )
        .map_err(DownloadError::Other)?
        .into_iter()
        .map(|(a, b)| RangedPart::new(a, Some(b)))
        .collect()
    } else {
        vec![RangedPart::new(0, Some(length - 1).filter(|t| *t >= 0))]
    };
    Ok(())
}

/// `prepareDestination` with `EmptyFileCreator.prepareFile`.
async fn prepare_destination(job: &Job, file: &Path, sparse: bool) -> Result<(), DownloadError> {
    let output_size = {
        let st = job.state.lock().expect("state lock");
        if st.strict && st.supports_concurrent != Some(false) {
            st.content_length
        } else {
            -1
        }
    };
    prepare_folder(file).map_err(|e| DownloadError::PrepareDestinationFailed(e.to_string()))?;
    // `isDownloadedPartsIsValid`: the file was deleted or has another size; start over.
    let valid = std::fs::metadata(file).is_ok_and(|m| m.len() as i64 == output_size);
    if !valid {
        job.update(|st| st.parts.iter_mut().for_each(RangedPart::reset_current));
    }
    prepare_file(job, file, output_size, sparse)
        .await
        .map_err(|e| DownloadError::PrepareDestinationFailed(e.to_string()))
}

/// `NoSpaceInStorageException` (wrapped in `PrepareDestinationFailedException` by the caller):
/// the free space of the file's folder is less than the bytes the file still needs.
fn check_space(file: &Path, length: i64) -> std::io::Result<()> {
    let current = std::fs::metadata(file).ok().map(|m| m.len() as i64);
    let required = length - current.unwrap_or(0);
    let available = crate::disk::free_space(file.parent().unwrap_or(Path::new("")));
    if available < required {
        return Err(std::io::Error::other(format!(
            "No space available required={required} , available={available}"
        )));
    }
    Ok(())
}

/// `EmptyFileCreator.prepareFile`: -1 empties the file, a length makes a file of that length
/// when the folder's drive has room for it. With `useSparseFileAllocation` on a file system
/// of the list, a growing file is made anew as a sparse file (the old bytes are gone) with a
/// zero at its end; otherwise zeros are appended up to the length, telling the percent.
async fn prepare_file(job: &Job, file: &Path, length: i64, sparse: bool) -> std::io::Result<()> {
    if length == -1 {
        let f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(file)?;
        return f.set_len(0);
    }
    check_space(file, length)?;
    let can_sparse = sparse && crate::file_alloc::can_create_sparse(file);
    match std::fs::metadata(file).ok().map(|m| m.len() as i64) {
        Some(current) if current > length => {
            std::fs::OpenOptions::new()
                .write(true)
                .open(file)?
                .set_len(length as u64)?;
        }
        Some(current) if current < length => {
            if can_sparse {
                std::fs::remove_file(file)
                    .map_err(|_| std::io::Error::other("can't delete file"))?;
                if crate::file_alloc::create_sparse(file) {
                    job.prepared(None);
                    write_at_last(file, length)?;
                } else {
                    create_file(file)?;
                    fill_zeros(job, file, length).await?;
                }
            } else {
                fill_zeros(job, file, length).await?;
            }
        }
        Some(_) => {}
        None => {
            if can_sparse && crate::file_alloc::create_sparse(file) {
                job.prepared(None);
                write_at_last(file, length)?;
            } else {
                create_file(file)?;
                fill_zeros(job, file, length).await?;
            }
        }
    }
    Ok(())
}

/// `File.createNewFile`: makes the file when it is missing.
fn create_file(file: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(file)
        .map(drop)
}

/// `writeAtLast`: one zero byte at the end, so the file has its length. A length of 0 fails
/// as `RandomAccessFile.seek(-1)` does.
fn write_at_last(file: &Path, length: i64) -> std::io::Result<()> {
    use std::io::{Seek, Write};
    if length < 1 {
        return Err(std::io::Error::other("Negative seek offset"));
    }
    let mut f = std::fs::OpenOptions::new().write(true).open(file)?;
    f.seek(SeekFrom::Start(length as u64 - 1))?;
    f.write_all(&[0])
}

/// `fillOutput`: zeros appended up to the length, checking the free space again. Each write
/// awaits, so a pause stops it (Kotlin checks `isActive`).
pub(crate) async fn fill_zeros(job: &Job, file: &Path, length: i64) -> std::io::Result<()> {
    let current = std::fs::metadata(file)?.len() as i64;
    check_space(file, length)?;
    let mut f = tokio::fs::OpenOptions::new()
        .append(true)
        .open(file)
        .await?;
    // Kotlin writes 8 KiB at a time; the file is the same with larger writes.
    let buffer = vec![0u8; 1024 * 1024];
    let mut left = length - current;
    while left > 0 {
        let n = left.min(buffer.len() as i64) as usize;
        f.write_all(&buffer[..n]).await?;
        left -= n as i64;
        let much = length - current;
        job.prepared(Some(crate::calc_percent(much - left, much)));
    }
    f.flush().await
}

/// What a part downloader tells the job (`statusFlow` and `onTooManyErrors`).
enum PartEvent {
    /// `PartDownloadStatus.Completed`: the part ended (it may still be incomplete after an
    /// early end of the body, in which case the job starts it again).
    Completed,
    /// The part stopped without an error: split away or cancelled.
    Idle,
    /// `onTooManyErrors`: too many tries, or a critical error.
    TooManyErrors(DownloadError),
}

struct PartCtx {
    inner: Arc<Inner>,
    job: Arc<Job>,
    file: PathBuf,
    strict: bool,
    events: mpsc::UnboundedSender<PartEvent>,
}

/// Runs the parts until all are complete or the job has to stop or retry.
async fn download_parts(inner: Arc<Inner>, job: Arc<Job>, file: PathBuf) -> AttemptEnd {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let strict = job.state.lock().expect("state lock").strict;
    let ctx = Arc::new(PartCtx {
        inner,
        job: job.clone(),
        file,
        strict,
        events: tx,
    });
    job.update(|st| {
        for p in &mut st.parts {
            p.active = false;
            p.injured = false;
        }
    });
    let mut set = JoinSet::new();
    begin_parts(&ctx, &mut set);
    // `ctx` keeps a sender, so this waits for ever when no part runs (as Kotlin does).
    while let Some(event) = rx.recv().await {
        match event {
            PartEvent::Completed | PartEvent::Idle => {
                // A part has all its bytes before they are written and its file is closed: the
                // download ends with the last part that is no longer active, so that nothing is
                // written after the file is moved and gets its time.
                let all = job
                    .state
                    .lock()
                    .expect("state lock")
                    .parts
                    .iter()
                    .all(|p| p.is_completed() && !p.active);
                if all {
                    set.abort_all();
                    return AttemptEnd::Finished;
                }
                if matches!(event, PartEvent::Completed) {
                    begin_parts(&ctx, &mut set);
                }
            }
            PartEvent::TooManyErrors(e) => {
                // `onPartHaveToManyError`.
                if e.is_critical() {
                    set.abort_all();
                    return AttemptEnd::Stop(e);
                }
                let all_injured = job
                    .state
                    .lock()
                    .expect("state lock")
                    .parts
                    .iter()
                    .filter(|p| p.active)
                    .all(|p| p.injured);
                if all_injured {
                    set.abort_all();
                    job.update(|st| st.parts.iter_mut().for_each(|p| p.active = false));
                    return AttemptEnd::Failed(e, false);
                }
            }
        }
    }
    AttemptEnd::Stop(DownloadError::Cancelled)
}

/// `beginDownloadParts`: keep `thread_count` parts running, starting idle parts first and then
/// splitting the part with the most bytes left.
fn begin_parts(ctx: &Arc<PartCtx>, set: &mut JoinSet<()>) {
    let settings = ctx.inner.settings();
    let mut to_start = Vec::new();
    {
        let mut st = ctx.job.state.lock().expect("state lock");
        let active = st.parts.iter().filter(|p| p.active).count();
        let threads = st
            .preferred_connection_count
            .map_or(settings.thread_count as i64, i64::from);
        let how_much = threads - active as i64;
        if how_much <= 0 {
            return;
        }
        let mut idle: Vec<i64> = st
            .parts
            .iter()
            .filter(|p| !p.active && !p.is_completed())
            .map(|p| p.from)
            .collect();
        idle.sort_unstable();
        let mut idle: VecDeque<i64> = idle.into();
        let splittable = st.supports_concurrent == Some(true) && settings.dynamic_part_creation;
        for _ in 0..how_much {
            let next = idle.pop_front().or_else(|| {
                if !splittable {
                    return None;
                }
                let min = settings.min_part_size;
                let mut candidates: Vec<usize> = (0..st.parts.len())
                    .filter(|&i| st.parts[i].can_split(min))
                    .collect();
                candidates.sort_by_key(|&i| std::cmp::Reverse(st.parts[i].remaining_length()));
                for i in candidates {
                    if let Some(tail) = st.parts[i].split(min) {
                        let from = tail.from;
                        st.parts.push(tail);
                        st.parts.sort_by_key(|p| p.from);
                        return Some(from);
                    }
                }
                None
            });
            let Some(from) = next else { break };
            let part = st
                .parts
                .iter_mut()
                .find(|p| p.from == from)
                .expect("part");
            if part.is_completed() {
                continue;
            }
            part.active = true;
            part.injured = false;
            to_start.push(from);
        }
    }
    for from in to_start {
        let ctx = ctx.clone();
        set.spawn(async move { part_worker(ctx, from).await });
    }
}

fn with_part<T>(job: &Job, from: i64, f: impl FnOnce(&mut RangedPart) -> T) -> T {
    let mut st = job.state.lock().expect("state lock");
    let part = st
        .parts
        .iter_mut()
        .find(|p| p.from == from)
        .expect("part");
    f(part)
}

enum Outcome {
    /// `onFinish`: the body ended or the part is complete.
    Finished,
    /// The part was split and its range is done: cancelled, not retried.
    SplitAway,
}

/// `PartDownloader.start`.
async fn part_worker(ctx: Arc<PartCtx>, from: i64) {
    let settings = ctx.inner.settings();
    let mut tries: u32 = 0;
    let mut last_error: Option<DownloadError> = None;
    loop {
        if tries > 0 {
            tokio::time::sleep(settings.part_retry_delay).await;
        }
        if tries >= settings.part_max_tries {
            // Kotlin reports and keeps trying: the part may still recover.
            with_part(&ctx.job, from, |p| p.injured = true);
            let cause = last_error.clone().unwrap_or(DownloadError::Other(
                "too many errors without an error".to_string(),
            ));
            let _ = ctx
                .events
                .send(PartEvent::TooManyErrors(DownloadError::PartTooManyErrors(Box::new(cause))));
        }
        match download_once(&ctx, from, &mut tries).await {
            Ok(Outcome::Finished) => {
                with_part(&ctx.job, from, |p| {
                    if p.is_blind() {
                        p.set_blind_as_completed();
                    }
                    p.active = false;
                });
                ctx.job.changed.send_modify(|v| *v += 1);
                let _ = ctx.events.send(PartEvent::Completed);
                return;
            }
            Ok(Outcome::SplitAway) => {
                with_part(&ctx.job, from, |p| p.active = false);
                let _ = ctx.events.send(PartEvent::Idle);
                return;
            }
            Err(e) => {
                tries += 1;
                if e.is_cancelled() {
                    with_part(&ctx.job, from, |p| p.active = false);
                    let _ = ctx.events.send(PartEvent::Idle);
                    return;
                }
                if e.is_critical() {
                    with_part(&ctx.job, from, |p| {
                        p.injured = true;
                        p.active = false;
                    });
                    let _ = ctx.events.send(PartEvent::TooManyErrors(e));
                    return;
                }
                last_error = Some(e);
            }
        }
    }
}

/// `HttpPartDownloader.connectAndVerify` and `PartDownloader.copyDataSync`.
async fn download_once(ctx: &PartCtx, from: i64, tries: &mut u32) -> Result<Outcome, DownloadError> {
    let (current, to, remaining) = with_part(&ctx.job, from, |p| (p.current, p.to, p.remaining_length()));
    let (response, info) = ctx
        .inner
        .client()
        .connect(&ctx.job.credentials(), Some(current as u64), to.map(|t| t as u64))
        .await?;
    info.expect_success()?;
    let content_length = info.content_length().map(|l| l as i64);
    if content_length != remaining {
        // Kotlin throws in both modes; strict mode lets a response through when it starts
        // where we asked.
        let mut throw = true;
        if ctx.strict
            && let Some(range) = info.content_range().and_then(|r| r.range)
            && range.0 as i64 == current
        {
            throw = false;
        }
        if throw {
            return Err(DownloadError::ServerPartMismatch {
                start: current as u64,
                end: to.map(|t| t as u64),
                expected: remaining.map(|r| r as u64),
                actual: content_length.map(|l| l as u64),
            });
        }
    }
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&ctx.file)
        .await
        .map_err(|e| DownloadError::DestinationWrite(e.to_string()))?;
    file.seek(SeekFrom::Start(current as u64))
        .await
        .map_err(|e| DownloadError::DestinationWrite(e.to_string()))?;
    let mut response = response;
    let mut pending = bytes::Bytes::new();
    let mut first_loop = true;
    let result = loop {
        let allowed = with_part(&ctx.job, from, |p| p.how_much_can_read(BUFFER_SIZE));
        if allowed <= 0 {
            let completed = with_part(&ctx.job, from, |p| p.is_completed());
            break Ok(if completed {
                Outcome::Finished
            } else {
                Outcome::SplitAway
            });
        }
        if pending.is_empty() {
            match response.chunk().await {
                Ok(None) => break Ok(Outcome::Finished),
                Err(e) => break Err(DownloadError::from_reqwest(e)),
                Ok(Some(chunk)) => {
                    pending = chunk;
                    continue;
                }
            }
        }
        // `copyDataSync` reads at most `DEFAULT_BUFFER_SIZE` at a time, through the download's
        // speed limiter and the global one.
        let want = allowed.min(pending.len() as i64).min(BUFFER_SIZE);
        let n = crate::speed::take(&ctx.job.throttler, &ctx.inner.global_speed, want).await as usize;
        if let Err(e) = file.write_all(&pending[..n]).await {
            break Err(DownloadError::DestinationWrite(e.to_string()));
        }
        pending = pending.slice(n..);
        with_part(&ctx.job, from, |p| {
            p.current += n as i64;
            if first_loop {
                p.injured = false;
            }
        });
        if first_loop {
            *tries = 0;
            first_loop = false;
        }
    };
    if let Err(e) = file.flush().await
        && result.is_ok()
    {
        return Err(DownloadError::DestinationWrite(e.to_string()));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_name() {
        let f = incomplete_file(Path::new("/d/a.bin"), 3);
        assert_eq!(f.file_name().unwrap().to_string_lossy(), "a.bin.dl-3.atdm.part");
        assert_eq!(incomplete_file(&f, 3), f);
    }

    #[test]
    fn part_file_of_an_earlier_version_is_kept() {
        let dir = std::env::temp_dir().join(format!("atlas-part-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.bin.dl-3.abcd.part", "a.bin.dl-33.abcd.part", "b.bin.dl-3.abcd.part"] {
            std::fs::write(dir.join(name), name).unwrap();
        }
        let out = dir.join("a.bin");
        keep_part_file(&out, 3);
        let new = incomplete_file(&out, 3);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "a.bin.dl-3.abcd.part");
        assert!(!dir.join("a.bin.dl-3.abcd.part").exists());
        assert!(dir.join("a.bin.dl-33.abcd.part").exists());
        // The file of this version is never replaced.
        std::fs::write(dir.join("a.bin.dl-3.abcd.part"), "other").unwrap();
        keep_part_file(&out, 3);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "a.bin.dl-3.abcd.part");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
