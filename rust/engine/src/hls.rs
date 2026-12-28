//! `HLSDownloadJob`, `HLSPartDownloader`, `HLSResponseInfo` and `SegmentedDownloadDestination`.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::error::DownloadError;
use crate::http::Credentials;
use crate::names::{extension, extract_name_from_link};
use crate::{AttemptEnd, Inner, Job, JobStatus, MediaSegment, prepare_folder, run_with_retries, setup_failed};

/// `HLSResponseInfo.MAXIMUM_ALLOWED_SIZE`.
const MAXIMUM_ALLOWED_SIZE: u64 = 2 * 1024 * 1024;
const HLS_CONTENT_TYPES: [&str; 2] = ["application/x-mpegurl", "application/vnd.apple.mpegurl"];

pub(crate) async fn run(inner: Arc<Inner>, job: Arc<Job>) {
    job.update(|st| st.booted = true);
    let temp = inner.settings().data_dir.join(job.id.to_string());
    run_with_retries(
        &inner,
        &job,
        |first| attempt(inner.clone(), job.clone(), temp.clone(), first),
        || finish(job.clone(), temp.clone()),
    )
    .await;
}

async fn attempt(inner: Arc<Inner>, job: Arc<Job>, temp: PathBuf, first: bool) -> AttemptEnd {
    {
        let st = job.state.lock().expect("state lock");
        if !st.segments.is_empty() && st.segments.iter().all(|s| s.completed) {
            return AttemptEnd::Finished;
        }
    }
    job.update(|st| st.job_status = JobStatus::Resuming);
    if let Err(e) = fetch_and_validate(&inner, &job, &temp).await {
        return setup_failed(e, first);
    }
    job.started();
    download_segments(inner, job, temp).await
}

/// `fetchDownloadInfoAndValidate`.
async fn fetch_and_validate(inner: &Inner, job: &Job, temp: &std::path::Path) -> Result<(), DownloadError> {
    let empty = job.state.lock().expect("state lock").segments.is_empty();
    if empty {
        let segments = fetch_playlist(inner, job).await?.into_segments();
        job.update(|st| {
            st.duration = Some(segments.iter().map(|s| s.duration).sum());
            // `updateParts` on a first fetch; an edit of the link brings a new list.
            st.segments = segments;
        });
    }
    job.update(|st| {
        for s in &mut st.segments {
            if s.completed && !temp.join(s.index.to_string()).exists() {
                s.completed = false;
            }
        }
    });
    Ok(())
}

/// `MediaPlaylist`.
#[derive(Debug, Clone)]
pub struct Playlist {
    pub(crate) media_sequence: i64,
    pub(crate) segments: Vec<Segment>,
}

impl Playlist {
    /// The segments as `updateParts` numbers them, none of them started.
    pub(crate) fn into_segments(self) -> Vec<MediaSegment> {
        let first = self.media_sequence;
        self.segments
            .into_iter()
            .enumerate()
            .map(|(i, s)| MediaSegment {
                index: first + i as i64,
                link: s.uri,
                duration: s.duration,
                completed: false,
                length: None,
                current: 0,
                active: false,
                injured: false,
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Segment {
    pub uri: String,
    pub duration: f64,
    pub encrypted: bool,
}

/// `initialParts` with `HLSResponseInfo.fromConnection`.
async fn fetch_playlist(inner: &Inner, job: &Job) -> Result<Playlist, DownloadError> {
    fetch(&inner.client(), &job.credentials()).await.map(|(_, playlist)| playlist)
}

/// `HLSLinkChecker.actualCheck`: the playlist answer and its duration, `None` when it is 0.
pub(crate) async fn check(
    client: &crate::http::Client,
    credentials: &Credentials,
) -> Result<crate::HlsInfo, DownloadError> {
    let (response, playlist) = fetch(client, credentials).await?;
    let duration: f64 = playlist.segments.iter().map(|s| s.duration).sum();
    Ok(crate::HlsInfo {
        response,
        duration: (duration > 0.0).then_some(duration),
        playlist,
    })
}

/// `client.connect` and `HLSResponseInfo.fromConnection`.
async fn fetch(
    client: &crate::http::Client,
    credentials: &Credentials,
) -> Result<(crate::http::ResponseInfo, Playlist), DownloadError> {
    let (response, info) = client.connect(credentials, None, None).await?;
    info.expect_success()?;
    // `expectSuccess`: Kotlin checks whether a known HLS type starts with the given type,
    // so a type with parameters fails; a small enough body passes anyway.
    let error = match info.header("content-type") {
        None => Some("no content type is provided".to_string()),
        Some(t) => (!HLS_CONTENT_TYPES
            .iter()
            .any(|h| h.to_ascii_lowercase().starts_with(&t.to_ascii_lowercase())))
        .then(|| format!("content type is not hls compatible: {t}")),
    };
    if let Some(mut error) = error {
        match info.content_length() {
            None => {
                error += ", and content length is unknown";
                return Err(DownloadError::BadHls(error));
            }
            Some(l) if l > MAXIMUM_ALLOWED_SIZE => {
                error += ", and returned content length is too big for hls playlist";
                return Err(DownloadError::BadHls(error));
            }
            Some(_) => {}
        }
    }
    let body = response.bytes().await.map_err(DownloadError::from_reqwest)?;
    let text = String::from_utf8_lossy(&body);
    let playlist = parse_media_playlist(&text)
        .map_err(|e| DownloadError::BadHls(format!("can't parse HLS playlist: {e}")))?;
    let Some(first) = playlist.segments.first() else {
        return Err(DownloadError::UnsupportedHls("playlist has no segments".to_string()));
    };
    let first_extension = url::Url::parse(&info.request_url)
        .ok()
        .and_then(|base| base.join(&first.uri).ok())
        .and_then(|u| extract_name_from_link(u.as_str()))
        .and_then(|n| extension(&n).map(str::to_ascii_lowercase));
    if first_extension.as_deref() != Some("ts") {
        return Err(DownloadError::UnsupportedHls(format!(
            "Only HLS .ts segments supported at the moment, but '{}' provided",
            first_extension.as_deref().unwrap_or("null")
        )));
    }
    if playlist.segments.iter().any(|s| s.encrypted) {
        return Err(DownloadError::UnsupportedHls(
            "Encrypted HLS playlists are not supported".to_string(),
        ));
    }
    Ok((info, playlist))
}

/// A lenient media playlist reader: `#EXTM3U` first, `#EXT-X-MEDIA-SEQUENCE`, `#EXTINF`
/// durations, `#EXT-X-KEY` methods, and every other non-comment line as a segment URI.
pub(crate) fn parse_media_playlist(text: &str) -> Result<Playlist, String> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next() != Some("#EXTM3U") {
        return Err("missing #EXTM3U".to_string());
    }
    let mut media_sequence = 0;
    let mut duration = 0.0;
    let mut encrypted = false;
    let mut segments = Vec::new();
    for line in lines {
        if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            media_sequence = v.trim().parse().map_err(|_| format!("bad media sequence: {v}"))?;
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            let d = v.split(',').next().unwrap_or("").trim();
            duration = d.parse().map_err(|_| format!("bad duration: {d}"))?;
        } else if let Some(v) = line.strip_prefix("#EXT-X-KEY:") {
            let method = v
                .split(',')
                .find_map(|a| a.trim().strip_prefix("METHOD="))
                .unwrap_or("NONE");
            encrypted = method != "NONE";
        } else if line.starts_with('#') {
            continue;
        } else {
            segments.push(Segment {
                uri: line.to_string(),
                duration,
                encrypted,
            });
            duration = 0.0;
        }
    }
    Ok(Playlist {
        media_sequence,
        segments,
    })
}

enum SegmentEvent {
    Completed,
    Idle,
    TooManyErrors(DownloadError),
}

struct SegmentCtx {
    inner: Arc<Inner>,
    job: Arc<Job>,
    temp: PathBuf,
    events: mpsc::UnboundedSender<SegmentEvent>,
}

async fn download_segments(inner: Arc<Inner>, job: Arc<Job>, temp: PathBuf) -> AttemptEnd {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let ctx = Arc::new(SegmentCtx {
        inner,
        job: job.clone(),
        temp,
        events: tx,
    });
    job.update(|st| {
        for s in &mut st.segments {
            s.active = false;
            s.injured = false;
        }
    });
    let mut set = JoinSet::new();
    begin_segments(&ctx, &mut set);
    // A segment that answers with an error status stops without retry and is only started
    // again when another one completes (Kotlin): the last such segment waits for ever.
    while let Some(event) = rx.recv().await {
        match event {
            SegmentEvent::Completed => {
                let all = job
                    .state
                    .lock()
                    .expect("state lock")
                    .segments
                    .iter()
                    .all(|s| s.completed);
                if all {
                    set.abort_all();
                    return AttemptEnd::Finished;
                }
                begin_segments(&ctx, &mut set);
            }
            SegmentEvent::Idle => {}
            SegmentEvent::TooManyErrors(e) => {
                if e.is_critical() {
                    set.abort_all();
                    return AttemptEnd::Stop(e);
                }
                let all_injured = job
                    .state
                    .lock()
                    .expect("state lock")
                    .segments
                    .iter()
                    .filter(|s| s.active)
                    .all(|s| s.injured);
                if all_injured {
                    set.abort_all();
                    job.update(|st| st.segments.iter_mut().for_each(|s| s.active = false));
                    return AttemptEnd::Failed(e, false);
                }
            }
        }
    }
    AttemptEnd::Stop(DownloadError::Cancelled)
}

/// `beginDownloadParts` of HLS: idle segments in order, no splitting.
fn begin_segments(ctx: &Arc<SegmentCtx>, set: &mut JoinSet<()>) {
    let mut to_start = Vec::new();
    {
        let mut st = ctx.job.state.lock().expect("state lock");
        let active = st.segments.iter().filter(|s| s.active).count() as i64;
        let threads = st
            .preferred_connection_count
            .map_or(ctx.inner.settings().thread_count as i64, i64::from);
        let how_much = threads - active;
        if how_much <= 0 {
            return;
        }
        let mut idle: Vec<i64> = st
            .segments
            .iter()
            .filter(|s| !s.active && !s.completed)
            .map(|s| s.index)
            .collect();
        idle.sort_unstable();
        let mut idle: VecDeque<i64> = idle.into();
        for _ in 0..how_much {
            let Some(index) = idle.pop_front() else { break };
            let s = st
                .segments
                .iter_mut()
                .find(|s| s.index == index)
                .expect("segment");
            s.active = true;
            s.injured = false;
            to_start.push(index);
        }
    }
    for index in to_start {
        let ctx = ctx.clone();
        set.spawn(async move { segment_worker(ctx, index).await });
    }
}

fn with_segment<T>(job: &Job, index: i64, f: impl FnOnce(&mut MediaSegment) -> T) -> T {
    let mut st = job.state.lock().expect("state lock");
    let s = st
        .segments
        .iter_mut()
        .find(|s| s.index == index)
        .expect("segment");
    f(s)
}

async fn segment_worker(ctx: Arc<SegmentCtx>, index: i64) {
    let settings = ctx.inner.settings();
    let mut tries: u32 = 0;
    let mut last_error: Option<DownloadError> = None;
    loop {
        if tries > 0 {
            tokio::time::sleep(settings.part_retry_delay).await;
        }
        if tries >= settings.part_max_tries {
            with_segment(&ctx.job, index, |s| s.injured = true);
            let cause = last_error.clone().unwrap_or(DownloadError::Other(
                "too many errors without an error".to_string(),
            ));
            let _ = ctx
                .events
                .send(SegmentEvent::TooManyErrors(DownloadError::PartTooManyErrors(Box::new(cause))));
        }
        let result = download_segment(&ctx, index, &mut tries).await;
        match result {
            Ok(()) => {
                with_segment(&ctx.job, index, |s| {
                    s.completed = true;
                    s.active = false;
                });
                ctx.job.changed.send_modify(|v| *v += 1);
                let _ = ctx.events.send(SegmentEvent::Completed);
                return;
            }
            Err(e) => {
                // `HLSPartDownloader.onCanceled`: a failed segment starts over.
                with_segment(&ctx.job, index, |s| s.current = 0);
                tries += 1;
                if e.is_cancelled() {
                    with_segment(&ctx.job, index, |s| s.active = false);
                    let _ = ctx.events.send(SegmentEvent::Idle);
                    return;
                }
                if e.is_critical() {
                    with_segment(&ctx.job, index, |s| {
                        s.injured = true;
                        s.active = false;
                    });
                    let _ = ctx.events.send(SegmentEvent::TooManyErrors(e));
                    return;
                }
                last_error = Some(e);
            }
        }
    }
}

/// `HLSPartDownloader.connectAndVerify` and the copy loop.
async fn download_segment(ctx: &SegmentCtx, index: i64, tries: &mut u32) -> Result<(), DownloadError> {
    let link = with_segment(&ctx.job, index, |s| s.link.clone());
    let full = match url::Url::parse(&link) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => u,
        _ => url::Url::parse(&ctx.job.credentials().link)
            .and_then(|base| base.join(&link))
            .map_err(|_| DownloadError::Other(format!("link is incorrect! {link}")))?,
    };
    // A fresh request without the download's headers, as Kotlin builds it.
    let (response, info) = ctx
        .inner
        .client()
        .connect(&Credentials::new(full.as_str()), None, None)
        .await?;
    if !info.is_successful() {
        return Err(DownloadError::Cancelled);
    }
    let length = info.content_length().map(|l| l as i64);
    with_segment(&ctx.job, index, |s| s.length = length);
    std::fs::create_dir_all(&ctx.temp).map_err(|e| DownloadError::DestinationWrite(e.to_string()))?;
    let mut file = tokio::fs::File::create(ctx.temp.join(index.to_string()))
        .await
        .map_err(|e| DownloadError::DestinationWrite(e.to_string()))?;
    let mut response = response;
    let mut first_loop = true;
    let mut pending = bytes::Bytes::new();
    loop {
        if pending.is_empty() {
            match response.chunk().await.map_err(DownloadError::from_reqwest)? {
                Some(chunk) => pending = chunk,
                None => break,
            }
            continue;
        }
        // Through the download's speed limiter and the global one, `DEFAULT_BUFFER_SIZE`
        // at most at a time.
        let want = (pending.len() as i64).min(8192);
        let n = crate::speed::take(&ctx.job.throttler, &ctx.inner.global_speed, want).await as usize;
        let chunk = pending.split_to(n);
        file.write_all(&chunk)
            .await
            .map_err(|e| DownloadError::DestinationWrite(e.to_string()))?;
        with_segment(&ctx.job, index, |s| {
            s.current += chunk.len() as i64;
            if first_loop {
                s.injured = false;
            }
        });
        if first_loop {
            *tries = 0;
            first_loop = false;
        }
    }
    file.flush()
        .await
        .map_err(|e| DownloadError::DestinationWrite(e.to_string()))?;
    Ok(())
}

/// `SegmentedDownloadDestination.onAllPartsCompleted`: join the segments in index order into
/// the output file, then remove the temporary folder.
async fn finish(job: Arc<Job>, temp: PathBuf) -> Result<(), DownloadError> {
    let mut indexes: Vec<i64> = job
        .state
        .lock()
        .expect("state lock")
        .segments
        .iter()
        .map(|s| s.index)
        .collect();
    indexes.sort_unstable();
    let out = job.output_file();
    let joined = tokio::task::spawn_blocking({
        let (job, out, temp) = (job.clone(), out.clone(), temp.clone());
        move || -> std::io::Result<u64> {
            prepare_folder(&out)?;
            use std::io::{Read, Write};
            let mut dst = std::fs::File::create(&out)?;
            let files: Vec<PathBuf> = indexes.iter().map(|i| temp.join(i.to_string())).collect();
            let mut length = 0;
            for file in &files {
                length += std::fs::metadata(file)?.len();
            }
            // `assemble`, telling the percent.
            let mut total = 0;
            let mut buffer = vec![0u8; 256 * 1024];
            for file in &files {
                let mut src = std::fs::File::open(file)?;
                loop {
                    let n = src.read(&mut buffer)?;
                    if n == 0 {
                        break;
                    }
                    dst.write_all(&buffer[..n])?;
                    total += n as u64;
                    job.prepared(Some(crate::calc_percent(total as i64, length as i64)));
                }
            }
            Ok(total)
        }
    })
    .await
    .map_err(|e| DownloadError::Other(e.to_string()))?
    .map_err(|e| DownloadError::Other(e.to_string()))?;
    let _ = std::fs::remove_dir_all(&temp);
    job.update(|st| st.content_length = joined as i64);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_media_playlist() {
        let p = parse_media_playlist(
            "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:5\n#EXTINF:4.0,\nseg0.ts\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:2.5,t\nseg1.ts\n#EXT-X-ENDLIST\n",
        )
        .unwrap();
        assert_eq!(p.media_sequence, 5);
        assert_eq!(p.segments.len(), 2);
        assert_eq!(p.segments[1].duration, 2.5);
        assert!(!p.segments[0].encrypted);
        assert!(p.segments[1].encrypted);
        assert!(parse_media_playlist("seg.ts").is_err());
    }
}
