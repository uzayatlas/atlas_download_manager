//! The video of a web page, by `yt-dlp` and `ffmpeg` (no Kotlin counterpart; asked for by the
//! user on 2026-12-22): sites such as YouTube give the picture and the sound apart and hide
//! their links, so the page is what is downloaded.
//!
//! Such a download is an HTTP one whose link carries the wanted quality in its fragment, which
//! no server ever sees: `https://site/page#atlas-video=1080`. Everything that keeps, lists,
//! shares or edits a download works with it as it is; only the link check and the run differ.
//! `<data_dir>/<id>` keeps the files until they are joined, so a pause or a restart goes on.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::auto_proxy::Hop;
use crate::error::DownloadError;
use crate::http::ResponseInfo;
use crate::parts::RangedPart;
use crate::proxy::Route;
use crate::{AttemptEnd, Inner, Job, JobStatus, prepare_folder, run_with_retries, setup_failed};

const MARK: &str = "atlas-video=";
const AUDIO: &str = "audio";
/// The start of the lines this module asks yt-dlp to write.
const INFO: &str = "ATLAS-INFO ";
const PROGRESS: &str = "ATLAS-PROGRESS ";
const POST: &str = "ATLAS-POST";
/// Sites change often, and an old yt-dlp stops working with them.
const UPDATE_AFTER: Duration = Duration::from_secs(3 * 24 * 60 * 60);
/// One update at a time, and no start while it runs.
static UPDATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The quality a link asks for (`best`, a height or `audio`); `None` for an ordinary link.
pub fn quality(link: &str) -> Option<&str> {
    let (_, quality) = link.split_once('#')?.1.split_once(MARK)?;
    let known = quality == AUDIO || quality == "best" || quality.parse::<u32>().is_ok();
    known.then_some(quality)
}

/// The name of a page video added without one: the link of its page makes none.
pub(crate) fn default_name(link: &str) -> Option<String> {
    quality(link).map(|q| format!("video.{}", extension(q)))
}

/// The link of the page, without the quality.
fn page(link: &str) -> &str {
    link.split_once('#').map_or(link, |(page, _)| page)
}

fn extension(quality: &str) -> &'static str {
    if quality == AUDIO { "mp3" } else { "mp4" }
}

/// What to take, and that it ends as one mp4 (or mp3) file. Of one height the codecs that every
/// player knows come first.
fn format_arguments(quality: &str) -> Vec<String> {
    let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
    if quality == AUDIO {
        return list(&[
            "-f",
            "ba/b",
            "-x",
            "--audio-format",
            "mp3",
            "--audio-quality",
            "0",
        ]);
    }
    let height = quality
        .parse::<u32>()
        .map_or("res".to_string(), |h| format!("res:{h}"));
    let mut arguments: Vec<String> = list(&[
        "-f",
        "bv*+ba/b",
        "--merge-output-format",
        "mp4",
        "--remux-video",
        "mp4",
    ]);
    arguments.extend([
        "-S".to_string(),
        format!("{height},fps,vcodec:h264,acodec:aac"),
    ]);
    arguments
}

/// A process that takes those it started with it when it is dropped: `yt-dlp.exe` runs a second
/// one of itself, and `ffmpeg`.
struct Tree {
    child: Child,
    #[cfg(windows)]
    _group: Option<Group>,
}

impl Tree {
    fn start(mut command: Command) -> std::io::Result<Tree> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        let child = command.spawn()?;
        Ok(Tree {
            #[cfg(windows)]
            _group: child.raw_handle().and_then(Group::of),
            child,
        })
    }
}

/// A job object whose processes end when its handle closes.
#[cfg(windows)]
struct Group(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl Group {
    fn of(process: std::os::windows::io::RawHandle) -> Option<Group> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        // SAFETY: no name and no attributes; the handle is checked and owned here.
        let group = unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return None;
            }
            Group(OwnedHandle::from_raw_handle(handle))
        };
        // SAFETY: zeros are a valid value of this plain struct.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the struct and its size match the class; both handles are open.
        let done = unsafe {
            SetInformationJobObject(
                group.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            ) != 0
                && AssignProcessToJobObject(group.0.as_raw_handle(), process) != 0
        };
        done.then_some(group)
    }
}

fn program(tools: &Path) -> PathBuf {
    tools.join(if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    })
}

/// `yt-dlp` with what every call needs: no settings of the user's own yt-dlp, and the proxy and
/// certificate check of the app.
async fn command(inner: &Inner, link: &str) -> Result<Command, DownloadError> {
    let settings = inner.settings();
    let tools = settings.tools_dir.clone().unwrap_or_default();
    let program = program(&tools);
    if !program.is_file() {
        // Critical: trying again does not bring it.
        return Err(DownloadError::PrepareDestinationFailed(format!(
            "{} is missing",
            program.display()
        )));
    }
    let mut command = Command::new(program);
    command
        .args([
            "--ignore-config",
            "--no-playlist",
            "--color",
            "never",
            "--encoding",
            "utf-8",
        ])
        .arg("--ffmpeg-location")
        .arg(tools.join("ffmpeg"));
    // Without it yt-dlp takes the proxy of the system.
    command.arg("--proxy").arg(proxy(inner, link).await?);
    if settings.ignore_ssl_certificates {
        command.arg("--no-check-certificates");
    }
    Ok(command)
}

/// The proxy for the page, used for its files too; empty for none.
async fn proxy(inner: &Inner, link: &str) -> Result<String, DownloadError> {
    let route = inner.proxy.read().expect("proxy lock").route(link);
    match route {
        Route::Direct => Ok(String::new()),
        Route::Via(proxy) => Ok(proxy),
        Route::Unsupported(what) => Err(DownloadError::UnsupportedProxy(what)),
        Route::Auto(source) => {
            let link = url::Url::parse(link).map_err(|e| DownloadError::Other(e.to_string()))?;
            let hops =
                tokio::task::spawn_blocking(move || crate::auto_proxy::resolve(&source, &link))
                    .await
                    .map_err(|e| DownloadError::Other(e.to_string()))?
                    .map_err(DownloadError::ProxyScript)?;
            Ok(match hops.into_iter().next() {
                Some(Hop::Via(proxy)) => proxy,
                _ => String::new(),
            })
        }
    }
}

/// `yt-dlp -U` when the last try was days ago. It checks what it gets; a failure changes nothing.
async fn update_if_old(inner: &Inner) {
    let settings = inner.settings();
    let Some(tools) = settings.tools_dir.filter(|_| settings.update_tools) else {
        return;
    };
    let _one = UPDATE.lock().await;
    let stamp = tools.join("last-update.txt");
    let recent = |file: &Path| {
        std::fs::metadata(file)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < UPDATE_AFTER))
    };
    // A folder that cannot be written to cannot be updated either.
    if recent(&stamp) || std::fs::write(&stamp, "").is_err() {
        return;
    }
    let Ok(mut command) = command(inner, "https://github.com/").await else {
        return;
    };
    command.arg("-U");
    if let Ok(mut tree) = Tree::start(command) {
        let _ = tokio::time::timeout(Duration::from_secs(60), tree.child.wait()).await;
    }
}

/// The last error yt-dlp wrote, without its bug report advice.
fn error_of(text: &str) -> DownloadError {
    let message = text
        .lines()
        .rev()
        .find_map(|l| l.trim().strip_prefix("ERROR: "))
        .unwrap_or("yt-dlp stopped without a reason");
    let message = message
        .split("; please report this issue")
        .next()
        .unwrap_or(message);
    let lower = message.to_ascii_lowercase();
    let passing = [
        "timed out",
        "timeout",
        "getaddrinfo",
        "connection",
        "http error 5",
        "incompleteread",
        "bytes read",
        // YouTube refuses a file link now and then; the next run gets a new one.
        "unable to download video data: http error 403",
    ];
    if passing.iter().any(|p| lower.contains(p)) {
        DownloadError::Io(message.to_string())
    } else {
        DownloadError::Other(message.to_string())
    }
}

/// What yt-dlp says of a video before it takes it.
#[derive(Debug, Default, PartialEq)]
struct Info {
    title: String,
    /// Of all files together; `None` when one of them is unknown.
    length: Option<i64>,
}

/// `INFO` and one JSON object: the title, the size, and those of the files that get joined.
const INFO_TEMPLATE: &str =
    "%(.{title,filesize,filesize_approx})j\t%(requested_formats.:.{filesize,filesize_approx})j";

fn parse_info(line: &str) -> Option<Info> {
    let (video, files) = line.strip_prefix(INFO)?.split_once('\t')?;
    let video: serde_json::Value = serde_json::from_str(video).ok()?;
    let size = |v: &serde_json::Value| {
        ["filesize", "filesize_approx"]
            .iter()
            .find_map(|k| v.get(k)?.as_f64())
            .map(|n| n as i64)
            .filter(|n| *n > 0)
    };
    let length = match serde_json::from_str::<serde_json::Value>(files) {
        Ok(serde_json::Value::Array(files)) if !files.is_empty() => files.iter().map(size).sum(),
        _ => size(&video),
    };
    Some(Info {
        title: video.get("title")?.as_str()?.to_string(),
        length,
    })
}

/// The link check: the title as the name, and the size, told as a server would.
pub(crate) async fn check(inner: &Inner, link: &str) -> Result<ResponseInfo, DownloadError> {
    let quality = quality(link).unwrap_or("best");
    let page = page(link);
    update_if_old(inner).await;
    let mut command = command(inner, page).await?;
    command
        .args(format_arguments(quality))
        .arg("--print")
        .arg(format!("{INFO}{INFO_TEMPLATE}"))
        .arg("--")
        .arg(page);
    let mut tree = Tree::start(command).map_err(|e| DownloadError::Other(e.to_string()))?;
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let (mut stdout, mut stderr) = (
        tree.child.stdout.take().expect("piped"),
        tree.child.stderr.take().expect("piped"),
    );
    let _ = tokio::join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err));
    let info = String::from_utf8_lossy(&out).lines().find_map(parse_info);
    let Some(info) = info else {
        return Err(error_of(&String::from_utf8_lossy(&err)));
    };
    Ok(answer(page, &info, extension(quality)))
}

fn answer(page: &str, info: &Info, extension: &str) -> ResponseInfo {
    // Room for the folder in a Windows path.
    let title: String = info.title.chars().take(120).collect();
    let name = format!("{}.{extension}", title.trim_end_matches(['.', ' ']));
    let name = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC);
    let mut headers = std::collections::BTreeMap::from([(
        "content-disposition".to_string(),
        format!("attachment; filename*=UTF-8''{name}"),
    )]);
    if let Some(length) = info.length {
        headers.insert("content-length".into(), length.to_string());
        headers.insert(
            "content-range".into(),
            format!("bytes 0-{}/{length}", length - 1),
        );
    }
    ResponseInfo {
        status: 206,
        message: String::new(),
        request_url: page.to_string(),
        headers,
    }
}

/// How far the files of one video are.
#[derive(Debug, Default)]
struct Progress {
    /// Of the files that are done.
    before: i64,
    /// Of the running one.
    now: i64,
    total: Option<i64>,
    exact: bool,
}

impl Progress {
    fn new(info: &Info) -> Self {
        Progress {
            total: info.length,
            exact: info.length.is_some(),
            ..Progress::default()
        }
    }

    /// A line of `PROGRESS`; true when something changed.
    fn read(&mut self, line: &str) -> bool {
        let Some(value) = line
            .strip_prefix(PROGRESS)
            .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        else {
            return false;
        };
        let number = |k: &str| {
            value
                .get(k)
                .and_then(serde_json::Value::as_f64)
                .map(|n| n as i64)
        };
        self.now = number("downloaded_bytes").unwrap_or(self.now);
        if !self.exact {
            self.total = number("total_bytes")
                .or_else(|| number("total_bytes_estimate"))
                .map(|t| self.before + t);
        }
        if value.get("status").and_then(serde_json::Value::as_str) == Some("finished") {
            self.before += self.now;
            self.now = 0;
        }
        true
    }

    fn done(&self) -> i64 {
        self.before + self.now
    }

    /// One part over the whole length, so far as it is known.
    fn show(&self, job: &Job) {
        let done = self.done();
        // An estimate may be too small.
        let total = self.total.map(|t| t.max(done));
        job.update(|st| {
            let mut part = RangedPart::new(0, total.map(|t| t - 1));
            part.current = done;
            part.active = true;
            st.parts = vec![part];
            st.content_length = total.unwrap_or(-1);
        });
    }
}

pub(crate) async fn run(inner: Arc<Inner>, job: Arc<Job>) {
    job.update(|st| {
        st.booted = true;
        st.supports_concurrent = Some(true);
    });
    let temp = inner.settings().data_dir.join(job.id.to_string());
    run_with_retries(
        &inner,
        &job,
        |first| attempt(inner.clone(), job.clone(), temp.clone(), first),
        || finish(job.clone(), temp.clone()),
    )
    .await;
}

/// The name of the files in the temporary folder. An edited link has its own, so that yt-dlp
/// does not go on with the file of another video or quality.
fn work_name(link: &str) -> String {
    let hash = link.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("video-{hash:016x}")
}

fn result_file(job: &Job, temp: &Path) -> PathBuf {
    let link = job.credentials().link;
    temp.join(format!(
        "{}.{}",
        work_name(&link),
        extension(quality(&link).unwrap_or("best"))
    ))
}

/// Bytes per second for this download: the smaller of its own limit and the one of all.
fn speed_limit(inner: &Inner, job: &Job) -> i64 {
    [
        job.throttler.bytes_per_second(),
        inner.global_speed.bytes_per_second(),
    ]
    .into_iter()
    .filter(|l| *l > 0)
    .min()
    .unwrap_or(0)
}

async fn attempt(inner: Arc<Inner>, job: Arc<Job>, temp: PathBuf, first: bool) -> AttemptEnd {
    job.update(|st| st.job_status = JobStatus::Resuming);
    update_if_old(&inner).await;
    loop {
        let limit = speed_limit(&inner, &job);
        match take(&inner, &job, &temp, limit).await {
            Ok(true) => return AttemptEnd::Finished,
            // Another speed limit: yt-dlp takes one at its start only, and goes on from the file.
            Ok(false) => {}
            // yt-dlp has retried by itself, and says when it makes no sense.
            Err(e @ DownloadError::Other(_)) => return AttemptEnd::Stop(e),
            Err(e) => return setup_failed(e, first),
        }
    }
}

/// Runs yt-dlp; false when it was stopped because the speed limit changed.
async fn take(inner: &Inner, job: &Job, temp: &Path, limit: i64) -> Result<bool, DownloadError> {
    let link = job.credentials().link;
    let page = page(&link);
    std::fs::create_dir_all(temp).map_err(|e| DownloadError::DestinationWrite(e.to_string()))?;
    let threads = {
        let own = job
            .state
            .lock()
            .expect("state lock")
            .preferred_connection_count;
        own.map_or(inner.settings().thread_count as i64, i64::from)
            .clamp(1, 16)
    };
    let mut command = command(inner, page).await?;
    command
        .args(format_arguments(quality(&link).unwrap_or("best")))
        .args(["--newline", "--progress", "--no-simulate", "--no-mtime", "--continue"])
        .arg("--concurrent-fragments")
        .arg(threads.to_string())
        .arg("--print")
        .arg(format!("before_dl:{INFO}{INFO_TEMPLATE}"))
        .arg("--progress-template")
        .arg(format!(
            "download:{PROGRESS}%(progress.{{status,downloaded_bytes,total_bytes,total_bytes_estimate}})j"
        ))
        .arg("--progress-template")
        .arg(format!("postprocess:{POST}"))
        .arg("-o")
        .arg(format!("{}.%(ext)s", work_name(&link)))
        .current_dir(temp);
    if limit > 0 {
        command.arg("--limit-rate").arg(limit.to_string());
    }
    command.arg("--").arg(page);
    let mut tree = Tree::start(command).map_err(|e| DownloadError::Other(e.to_string()))?;
    let mut lines = BufReader::new(tree.child.stdout.take().expect("piped")).split(b'\n');
    let mut stderr = tree.child.stderr.take().expect("piped");
    // Read all the time: a full pipe would stop it.
    let errors = tokio::spawn(async move {
        let mut text = Vec::new();
        let _ = stderr.read_to_end(&mut text).await;
        String::from_utf8_lossy(&text).into_owned()
    });
    let mut progress = Progress::default();
    let mut joining = false;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            line = lines.next_segment() => {
                let Ok(Some(line)) = line else { break };
                let line = String::from_utf8_lossy(&line);
                let line = line.trim_end();
                if let Some(info) = parse_info(line) {
                    progress = Progress::new(&info);
                    progress.show(job);
                    job.started();
                } else if progress.read(line) {
                    progress.show(job);
                } else if line.starts_with(POST) && !joining {
                    joining = true;
                    job.update(|st| {
                        st.job_status = JobStatus::PreparingFile;
                        st.prepare_percent = None;
                    });
                }
            }
            _ = tick.tick() => {
                if !joining && speed_limit(inner, job) != limit {
                    return Ok(false);
                }
            }
        }
    }
    let status = tree
        .child
        .wait()
        .await
        .map_err(|e| DownloadError::Other(e.to_string()))?;
    if status.success() && result_file(job, temp).is_file() {
        return Ok(true);
    }
    Err(error_of(&errors.await.unwrap_or_default()))
}

/// Moves the joined file to its place.
async fn finish(job: Arc<Job>, temp: PathBuf) -> Result<(), DownloadError> {
    let (from, to) = (result_file(&job, &temp), job.output_file());
    let length = tokio::task::spawn_blocking(move || -> std::io::Result<u64> {
        prepare_folder(&to)?;
        if to.exists() {
            std::fs::remove_file(&to)?;
        }
        if std::fs::rename(&from, &to).is_err() {
            // Another drive.
            std::fs::copy(&from, &to)?;
        }
        let length = std::fs::metadata(&to)?.len();
        let _ = std::fs::remove_dir_all(&temp);
        Ok(length)
    })
    .await
    .map_err(|e| DownloadError::Other(e.to_string()))?
    .map_err(|e| DownloadError::DestinationWrite(e.to_string()))?;
    let length = i64::try_from(length).unwrap_or(i64::MAX);
    job.update(|st| {
        let mut part = RangedPart::new(0, Some(length - 1));
        part.current = length;
        st.parts = vec![part];
        st.content_length = length;
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_with_a_quality() {
        assert_eq!(
            quality("https://h/watch?v=1#atlas-video=1080"),
            Some("1080")
        );
        assert_eq!(quality("https://h/a#atlas-video=audio"), Some("audio"));
        assert_eq!(quality("https://h/a#atlas-video=--exec"), None);
        assert_eq!(quality("https://h/a.zip#part"), None);
        assert_eq!(quality("https://h/a.zip"), None);
        assert_eq!(
            default_name("https://h/a#atlas-video=audio").as_deref(),
            Some("video.mp3")
        );
        assert_eq!(default_name("https://h/a.zip"), None);
        assert_eq!(
            page("https://h/watch?v=1#atlas-video=1080"),
            "https://h/watch?v=1"
        );
    }

    #[test]
    fn info_and_progress() {
        let info = parse_info(
            "ATLAS-INFO {\"title\": \"A: b\", \"filesize_approx\": 9.5}\t[{\"filesize\": 100}, {\"filesize_approx\": 20.7}]",
        )
        .unwrap();
        assert_eq!((info.title.as_str(), info.length), ("A: b", Some(120)));
        let one = parse_info("ATLAS-INFO {\"title\": \"x\", \"filesize\": 7}\tnull").unwrap();
        assert_eq!(one.length, Some(7));
        let unknown = parse_info("ATLAS-INFO {\"title\": \"x\"}\t[{\"filesize\": 1}, {}]").unwrap();
        assert_eq!(unknown.length, None);
        let mut p = Progress::new(&info);
        assert!(p.read("ATLAS-PROGRESS {\"status\": \"downloading\", \"downloaded_bytes\": 40, \"total_bytes\": 100}"));
        assert_eq!((p.done(), p.total), (40, Some(120)));
        p.read("ATLAS-PROGRESS {\"status\": \"finished\", \"downloaded_bytes\": 100, \"total_bytes\": 100}");
        p.read("ATLAS-PROGRESS {\"status\": \"downloading\", \"downloaded_bytes\": 5, \"total_bytes\": 20}");
        assert_eq!((p.done(), p.total), (105, Some(120)));
        let mut p = Progress::new(&unknown);
        p.read("ATLAS-PROGRESS {\"status\": \"downloading\", \"downloaded_bytes\": 1, \"total_bytes_estimate\": 50.2}");
        assert_eq!((p.done(), p.total), (1, Some(50)));
        assert!(!p.read("[download] something else"));
    }

    #[test]
    fn the_check_answers_like_a_server() {
        let info = Info {
            title: "Çok güzel: film?".into(),
            length: Some(500),
        };
        let a = answer("https://h/p", &info, "mp4");
        assert_eq!(a.file_name().as_deref(), Some("Çok güzel: film?.mp4"));
        assert_eq!(a.total_length(), Some(500));
        assert!(a.is_successful() && a.resume_support());
        let a = answer(
            "https://h/p",
            &Info {
                length: None,
                ..info
            },
            "mp3",
        );
        assert_eq!(a.total_length(), None);
    }

    #[test]
    fn errors() {
        let e = error_of("WARNING: x\nERROR: [youtube] abc: Private video. Sign in\n");
        assert_eq!(
            e,
            DownloadError::Other("[youtube] abc: Private video. Sign in".into())
        );
        assert!(matches!(
            error_of("ERROR: Unable to download: Read timed out."),
            DownloadError::Io(_)
        ));
        let refused = "ERROR: unable to download video data: HTTP Error 403: Forbidden";
        assert!(matches!(error_of(refused), DownloadError::Io(_)));
        let page = "ERROR: [generic] Unable to download webpage: HTTP Error 403: Forbidden";
        assert!(matches!(error_of(page), DownloadError::Other(_)));
    }
}
