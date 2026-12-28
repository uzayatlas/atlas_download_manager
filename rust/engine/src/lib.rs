//! Download engine of Atlas Download Manager (ADR-013).
//!
//! Written anew from `downloader/core` with the same decisions: the 0-255 test request, parts
//! split by `splitToRange` and split again while downloading, the safe zone, per-part retries,
//! job retries, and the Kotlin bugs that a user can see.
//! The scenarios in `rust/e2e/expected/` are its contract (`tests/scenarios.rs`).

mod db;
mod disk;
pub use disk::free_space;
mod file_alloc;
mod http_date;
pub mod error;
mod hls;
pub mod http;
mod http_job;
pub mod manual;
pub mod names;
pub mod parts;
mod auto_proxy;
pub mod proxy;
pub mod queue;
pub mod speed;
pub mod video;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;

pub use error::{AddError, DownloadError, EditError};
pub use hls::Playlist;
pub use http::Credentials;
pub use http_job::incomplete_file;
use http::Client;
use parts::RangedPart;

/// `DownloadSettings` with the defaults of `DefaultAppSettings`, plus the retry delays, which
/// Kotlin hard-codes (`RetryDelay`, `delayForEachRetry`, `PART_MAX_TRIES`).
#[derive(Debug, Clone)]
pub struct Settings {
    pub thread_count: usize,
    pub min_part_size: i64,
    pub max_download_retry_count: u32,
    pub dynamic_part_creation: bool,
    pub append_extension_to_incomplete_downloads: bool,
    /// `DownloadManager.downloadDataFolder`: HLS keeps its segments in `<data_dir>/<id>`.
    pub data_dir: PathBuf,
    pub part_retry_delay: Duration,
    pub job_retry_delay: Duration,
    pub part_max_tries: u32,
    pub user_agent: String,
    /// `ignoreSSLCertificates`: accept any certificate and any host name (default off).
    pub ignore_ssl_certificates: bool,
    /// `DefinedPaths.downloadDbDir` (`config/download_db`): where the downloads and their
    /// parts are kept (ADR-015). `None` keeps them in memory only.
    pub db_dir: Option<PathBuf>,
    /// The global speed limit in bytes per second at start (`globalSpeedLimit`); 0 is none.
    pub global_speed_limit: i64,
    /// `ProxyData` at start.
    pub proxy: proxy::ProxyConfig,
    /// `useServerLastModifiedTime`: the finished (or paused) file takes the server's
    /// `Last-Modified` time (default off).
    pub use_server_last_modified_time: bool,
    /// `useSparseFileAllocation`: a new file of a known length is made sparse where the file
    /// system allows it, else filled with zeros (default on).
    pub use_sparse_file_allocation: bool,
    /// Where `yt-dlp` and the `ffmpeg` folder are (`video`); `None` when the app has none.
    pub tools_dir: Option<PathBuf>,
    /// `yt-dlp` updates itself every few days, before a download.
    pub update_tools: bool,
}

impl Settings {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Settings {
            thread_count: 8,
            min_part_size: 512 * 1024,
            max_download_retry_count: 3,
            dynamic_part_creation: true,
            append_extension_to_incomplete_downloads: false,
            data_dir: data_dir.into(),
            part_retry_delay: Duration::from_millis(1_000),
            job_retry_delay: Duration::from_millis(3_000),
            part_max_tries: 10,
            user_agent: http::DEFAULT_USER_AGENT.to_string(),
            ignore_ssl_certificates: false,
            db_dir: None,
            global_speed_limit: 0,
            proxy: proxy::ProxyConfig::Direct,
            use_server_last_modified_time: false,
            use_sparse_file_allocation: true,
            tools_dir: None,
            update_tools: false,
        }
    }
}

/// `System.currentTimeMillis()`.
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The `DownloadManagerEvents` a queue listens to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// `OnJobCompleted`.
    Completed(u64),
    /// `OnJobCanceled`: paused, or stopped by an error.
    Canceled(u64),
    /// `OnJobRemoved`.
    Removed(u64),
    /// `OnJobStarting`, with its `ResumedBy`.
    Starting(u64, Starter),
}

/// `ResumedBy(...)` of a start: who asked for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Starter {
    /// `User`: through `ManualDownloadQueue`.
    User,
    /// `Queue(id)`: a download queue.
    Queue(i64),
    /// Anything else (`EmptyContext`).
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Http,
    Hls,
}

/// `DownloadStatus` of a download item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemStatus {
    Added,
    Paused,
    Downloading,
    Error,
    Completed,
}

/// `DownloadJobStatus`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobStatus {
    Idle,
    Resuming,
    Downloading,
    Retrying,
    PreparingFile,
    Finished,
    Canceled(DownloadError),
}

/// A download to add. `name: None` takes the last part of the link (`substringAfterLast("/")`).
#[derive(Debug, Clone)]
pub struct NewDownload {
    pub kind: Kind,
    pub credentials: Credentials,
    pub folder: PathBuf,
    pub name: Option<String>,
}

/// What the edit window changes of a download (`applyOurChanges`): the credentials (link,
/// headers, user name, password, download page, user agent), the folder and name, the speed
/// limit, the connection count and the checksum.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub credentials: Credentials,
    pub folder: PathBuf,
    pub name: String,
    /// Bytes per second; 0 is none.
    pub speed_limit: i64,
    /// `None` takes the setting.
    pub connections: Option<i32>,
    /// `algorithm:value`.
    pub checksum: Option<String>,
}

/// `HLSResponseInfo`: the playlist's answer and the sum of its segment durations.
#[derive(Debug, Clone)]
pub struct HlsInfo {
    pub response: http::ResponseInfo,
    /// Seconds; `None` when the sum is 0.
    pub duration: Option<f64>,
    /// `hlsManifest`, for `Engine::edit_with_playlist`.
    pub playlist: Playlist,
}

/// What a caller can see of a download.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub id: u64,
    pub kind: Kind,
    pub link: String,
    pub folder: PathBuf,
    pub name: String,
    pub status: ItemStatus,
    pub job_status: JobStatus,
    /// -1 when unknown.
    pub content_length: i64,
    pub downloaded: i64,
    pub error: Option<DownloadError>,
    /// The download's own speed limit, bytes per second; 0 is none.
    pub speed_limit: i64,
    /// `dateAdded`, milliseconds since 1970.
    pub date_added: i64,
    /// `startTime` and `completeTime`; `None` until it started or finished.
    pub start_time: Option<i64>,
    pub complete_time: Option<i64>,
    /// `supportResume`: `None` until the server answered.
    pub supports_resume: Option<bool>,
    /// `preferredConnectionCount`; `None` takes the setting.
    pub connections: Option<i32>,
    /// The parts (HTTP) or segments (HLS) as the progress window shows them (`UiPart`).
    pub parts: Vec<PartView>,
    /// `HLSDownloadItem.duration`, seconds.
    pub duration: Option<f64>,
    /// `DownloadJobStatus.PreparingFile.percent`; `None` when unknown or not preparing.
    pub prepare_percent: Option<i32>,
}

/// `UiPart`: one range or segment of a download.
#[derive(Debug, Clone, PartialEq)]
pub struct PartView {
    pub id: i64,
    /// `howMuchProceed`.
    pub downloaded: i64,
    /// `null` for a part of unknown length.
    pub length: Option<i64>,
    pub status: PartStatus,
}

/// `PartDownloadStatus`. The engine has no connecting state of its own: an active part that
/// has read nothing yet counts as connecting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartStatus {
    Idle,
    Connecting,
    Receiving,
    Completed,
    Disconnected,
}

impl PartView {
    /// `UiPart.percent`.
    pub fn percent(&self) -> Option<i64> {
        self.length.filter(|l| *l > 0).map(|l| self.downloaded * 100 / l)
    }
}

impl Snapshot {
    /// `percent`: `calcPercent` of a known length; for HLS the finished segments and the share of
    /// the running ones; 100 when completed.
    pub fn percent(&self) -> Option<i32> {
        if self.status == ItemStatus::Completed {
            return Some(100);
        }
        match self.kind {
            Kind::Http => (self.content_length != -1).then(|| calc_percent(self.downloaded, self.content_length)),
            Kind::Hls => Some((self.segments_done() * 100.0) as i32),
        }
    }

    /// `remainingTime`, seconds: `None` without a length or a speed. An HLS download without a
    /// length has the one its finished share points to (`optimisticLength`).
    pub fn remaining(&self, speed: i64) -> Option<i64> {
        let length = match self.kind {
            Kind::Hls if self.content_length <= 0 => (self.downloaded as f64 / self.segments_done()) as i64,
            _ => self.content_length,
        };
        (self.status != ItemStatus::Completed && length > 0 && speed > 0)
            .then(|| (length - self.downloaded).max(0) / speed)
    }

    /// `getPercentFraction` of `UiProcessingItemForHSLFactory`; NaN without segments.
    fn segments_done(&self) -> f64 {
        let done = self.parts.iter().filter(|p| p.status == PartStatus::Completed).count();
        let running = self
            .parts
            .iter()
            .filter(|p| matches!(p.status, PartStatus::Connecting | PartStatus::Receiving))
            .filter_map(|p| Some((p.downloaded, p.length?)));
        let (count, downloaded, length) =
            running.fold((0, 0, 0), |(n, d, l), (downloaded, length)| (n + 1, d + downloaded, l + length));
        let share = if length == 0 { 0.0 } else { downloaded as f64 / length as f64 * f64::from(count) };
        (done as f64 + share) / self.parts.len() as f64
    }

    pub fn output_file(&self) -> PathBuf {
        self.folder.join(&self.name)
    }

    pub fn is_done(&self) -> bool {
        matches!(self.status, ItemStatus::Completed | ItemStatus::Error)
    }
}

/// `calcPercent`: truncated, 0 for nothing of nothing.
pub(crate) fn calc_percent(done: i64, length: i64) -> i32 {
    (done as f64 / length as f64 * 100.0) as i32
}

/// `MediaSegment`.
#[derive(Debug, Clone)]
pub(crate) struct MediaSegment {
    pub index: i64,
    pub link: String,
    pub duration: f64,
    pub completed: bool,
    pub length: Option<i64>,
    pub current: i64,
    pub active: bool,
    pub injured: bool,
}

/// The mutable state of one download: item fields and job fields.
#[derive(Debug)]
pub(crate) struct State {
    pub status: ItemStatus,
    pub job_status: JobStatus,
    pub content_length: i64,
    pub etag: Option<String>,
    pub error: Option<DownloadError>,
    pub booted: bool,
    pub active: bool,
    // HTTP
    pub supports_concurrent: Option<bool>,
    pub strict: bool,
    pub parts: Vec<RangedPart>,
    // HLS
    pub segments: Vec<MediaSegment>,
    pub duration: Option<f64>,
    // Item times, in milliseconds since 1970.
    pub date_added: i64,
    pub start_time: Option<i64>,
    pub complete_time: Option<i64>,
    /// `speedLimit` of the item, bytes per second; 0 is none.
    pub speed_limit: i64,
    /// `preferredConnectionCount`: the thread count of this download; `None` takes the setting.
    pub preferred_connection_count: Option<i32>,
    /// `fileChecksum`, `algorithm:value`; kept with the download.
    pub file_checksum: Option<String>,
    /// `HttpDownloadJob.serverLastModified`: the `Last-Modified` of the last request, in
    /// milliseconds; not saved.
    pub server_last_modified: Option<i64>,
    /// `DownloadDestination.requestedToChangeLastModified`: set once the file is prepared,
    /// when the setting is on.
    pub requested_last_modified: Option<i64>,
    /// `PreparingFile.percent`.
    pub prepare_percent: Option<i32>,
}

/// Where a download comes from and goes to; the edit window changes it (`changeConfig`).
#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub credentials: Credentials,
    pub folder: PathBuf,
    pub name: String,
}

pub(crate) struct Job {
    pub id: u64,
    pub kind: Kind,
    pub target: Mutex<Target>,
    pub state: Mutex<State>,
    pub run: Mutex<Option<JoinHandle<()>>>,
    pub changed: watch::Sender<u64>,
    /// `DownloadManager.listOfJobsEvents`, shared by every job.
    pub events: broadcast::Sender<Event>,
    pub store: Option<db::Store>,
    /// `lastSavedParts`: the parts are written only when they changed since.
    pub saved_parts: Mutex<Option<db::Parts>>,
    /// The download's own `SpeedLimiter`.
    pub throttler: speed::Throttler,
}

impl Job {
    pub fn output_file(&self) -> PathBuf {
        let t = self.target.lock().expect("target lock");
        t.folder.join(&t.name)
    }

    pub fn credentials(&self) -> Credentials {
        self.target.lock().expect("target lock").credentials.clone()
    }

    pub fn name(&self) -> String {
        self.target.lock().expect("target lock").name.clone()
    }

    pub fn update(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().expect("state lock"));
        self.changed.send_modify(|v| *v += 1);
    }

    /// `onProgressUpdate` while the file is prepared or its segments are joined; nothing once a
    /// pause has set another status.
    pub fn prepared(&self, percent: Option<i32>) {
        let mut st = self.state.lock().expect("state lock");
        if st.job_status == JobStatus::PreparingFile && st.prepare_percent != percent {
            st.prepare_percent = percent;
            drop(st);
            self.changed.send_modify(|v| *v += 1);
        }
    }

    pub fn downloaded(&self) -> i64 {
        let st = self.state.lock().expect("state lock");
        match self.kind {
            Kind::Http => st.parts.iter().map(RangedPart::how_much_proceed).sum(),
            Kind::Hls => st.segments.iter().map(|s| s.current).sum(),
        }
    }

    /// `onDownloadCanceled`: Paused for a normal stop, Error otherwise, then `saveState`.
    pub fn canceled(&self, e: DownloadError) {
        self.update(|st| {
            st.status = if e.is_cancelled() {
                ItemStatus::Paused
            } else {
                ItemStatus::Error
            };
            st.error = (!e.is_cancelled()).then(|| e.clone());
            st.job_status = JobStatus::Canceled(e);
            st.active = false;
            // `PartDownloader.start` ends in `IDLE`; the tasks a pause aborts say nothing.
            for p in &mut st.parts {
                (p.active, p.injured) = (false, false);
            }
            for s in &mut st.segments {
                (s.active, s.injured) = (false, false);
            }
        });
        self.save();
        let _ = self.events.send(Event::Canceled(self.id));
    }

    /// The job's `downloadItem`.
    fn item(&self) -> db::Item {
        let Target { credentials: c, folder, name } = self.target.lock().expect("target lock").clone();
        let st = self.state.lock().expect("state lock");
        let id = i64::try_from(self.id).unwrap_or(i64::MAX);
        let folder = folder.to_string_lossy().into_owned();
        match self.kind {
            Kind::Http => db::Item::Http(db::HttpItem {
                link: c.link.clone(),
                headers: c.headers.clone(),
                username: c.username.clone(),
                password: c.password.clone(),
                download_page: c.download_page.clone(),
                user_agent: c.user_agent.clone(),
                server_etag: st.etag.clone(),
                id,
                folder,
                name,
                content_length: st.content_length,
                date_added: st.date_added,
                start_time: st.start_time,
                complete_time: st.complete_time,
                status: st.status.into(),
                preferred_connection_count: st.preferred_connection_count,
                speed_limit: st.speed_limit,
                file_checksum: st.file_checksum.clone(),
            }),
            Kind::Hls => db::Item::Hls(db::HlsItem {
                id,
                folder,
                name,
                link: c.link.clone(),
                content_length: st.content_length,
                download_page: c.download_page.clone(),
                date_added: st.date_added,
                start_time: st.start_time,
                complete_time: st.complete_time,
                status: st.status.into(),
                preferred_connection_count: st.preferred_connection_count,
                speed_limit: st.speed_limit,
                file_checksum: st.file_checksum.clone(),
                headers: c.headers.clone(),
                username: c.username.clone(),
                password: c.password.clone(),
                user_agent: c.user_agent.clone(),
                duration: st.duration,
            }),
        }
    }

    /// `saveState`: the item, and the parts when they changed since the last save. A failed
    /// write is dropped: Kotlin pauses the download (`DownloadIsInUnstableStateException`),
    /// which the port does not do yet.
    pub fn save(&self) {
        let Some(store) = &self.store else {
            return;
        };
        let _ = store.write_item(&self.item());
        let parts = {
            let st = self.state.lock().expect("state lock");
            match self.kind {
                Kind::Http => db::Parts::of_ranges(&st.parts),
                Kind::Hls => db::Parts::of_segments(&st.segments),
            }
        };
        let mut saved = self.saved_parts.lock().expect("saved parts lock");
        let empty = match &parts {
            db::Parts::Ranges(l) => l.is_empty(),
            db::Parts::Segments(l) => l.is_empty(),
        };
        let unchanged = saved.as_ref().map_or(empty, |s| *s == parts);
        if !unchanged && store.write_parts(self.id, &parts).is_ok() {
            *saved = Some(parts);
        }
    }

    /// The download started: `status = Downloading`, the first `startTime`, `saveState`.
    pub fn started(&self) {
        self.update(|st| {
            st.status = ItemStatus::Downloading;
            st.job_status = JobStatus::Downloading;
            st.start_time.get_or_insert_with(now_ms);
        });
        self.save();
    }
}

pub(crate) struct Inner {
    /// The settings; `Engine::update_settings` changes them for the next connection.
    settings: std::sync::RwLock<Settings>,
    client: std::sync::RwLock<Client>,
    pub jobs: Mutex<BTreeMap<u64, Arc<Job>>>,
    /// `last_id.txt`: the highest id ever given, -1 at first; ids of removed downloads are
    /// not given again.
    pub last_id: Mutex<i64>,
    /// `DownloadManager.speedLimiter`: shared by every download.
    pub global_speed: speed::Throttler,
    pub proxy: proxy::Shared,
    pub events: broadcast::Sender<Event>,
}

impl Inner {
    pub fn settings(&self) -> Settings {
        self.settings.read().expect("settings lock").clone()
    }

    pub fn client(&self) -> Client {
        self.client.read().expect("client lock").clone()
    }
}

/// The download manager: holds the downloads and runs them.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
}

impl Engine {
    /// The engine, with the downloads of `settings.db_dir` loaded (`createJobForPendingDownloads`
    /// for the unfinished ones; the list holds every download).
    pub fn new(settings: Settings) -> Self {
        let global_speed = speed::Throttler::new();
        global_speed.set_bytes_per_second(settings.global_speed_limit);
        let proxy = Arc::new(std::sync::RwLock::new(settings.proxy.clone()));
        let client = Client::new(&settings.user_agent, settings.ignore_ssl_certificates, proxy.clone());
        let store = settings.db_dir.clone().map(db::Store::new);
        let (events, _) = broadcast::channel(256);
        let mut jobs = BTreeMap::new();
        let mut last_id = -1;
        if let Some(store) = &store {
            last_id = store.last_id();
            for loaded in store.load() {
                if let Some(job) = job_from_db(store, loaded, events.clone()) {
                    if job.state.lock().expect("state lock").status != ItemStatus::Completed {
                        http_job::keep_part_file(&job.output_file(), job.id);
                    }
                    last_id = last_id.max(i64::try_from(job.id).unwrap_or(i64::MAX));
                    jobs.insert(job.id, Arc::new(job));
                }
            }
        }
        Engine {
            inner: Arc::new(Inner {
                settings: std::sync::RwLock::new(settings),
                client: std::sync::RwLock::new(client),
                jobs: Mutex::new(jobs),
                last_id: Mutex::new(last_id),
                global_speed,
                proxy,
                events,
            }),
        }
    }

    /// `listOfJobsEvents`: every completion, stop and removal from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    /// `canActivateJob`: the download has a job that is idle or stopped (`CanBeResumed`). A
    /// finished download has none: Kotlin makes jobs at boot for unfinished downloads only.
    pub fn can_activate(&self, id: u64) -> bool {
        self.job(id).is_some_and(|job| {
            let st = job.state.lock().expect("state lock");
            !st.active
                && st.status != ItemStatus::Completed
                && matches!(st.job_status, JobStatus::Idle | JobStatus::Canceled(_))
        })
    }

    /// Pauses every running download, so each is saved Paused (the app is closing).
    pub async fn shutdown(&self) {
        let ids: Vec<u64> = self.inner.jobs.lock().expect("jobs lock").keys().copied().collect();
        for id in ids {
            self.pause(id).await;
        }
    }

    pub fn settings(&self) -> Settings {
        self.inner.settings()
    }

    /// `limitGlobalSpeed` as set last: bytes per second, 0 when there is no limit.
    pub fn global_speed_limit(&self) -> i64 {
        self.inner.global_speed.bytes_per_second()
    }

    /// The settings page: thread count, min part size, retries, dynamic parts, the incomplete
    /// extension, the user agent and the certificate check change for what starts next.
    pub fn update_settings(&self, f: impl FnOnce(&mut Settings)) {
        let (agent, ignore) = {
            let mut settings = self.inner.settings.write().expect("settings lock");
            let before = (settings.user_agent.clone(), settings.ignore_ssl_certificates);
            f(&mut settings);
            if before == (settings.user_agent.clone(), settings.ignore_ssl_certificates) {
                return;
            }
            (settings.user_agent.clone(), settings.ignore_ssl_certificates)
        };
        *self.inner.client.write().expect("client lock") =
            Client::new(&agent, ignore, self.inner.proxy.clone());
    }

    /// `HttpLinkChecker.actualCheck`: `HttpDownloaderClient.test` with the engine's client, so
    /// the user agent, proxy and certificate settings are the ones downloads use.
    pub async fn test_link(
        &self,
        credentials: &http::Credentials,
    ) -> Result<http::ResponseInfo, error::DownloadError> {
        if video::quality(&credentials.link).is_some() {
            return video::check(&self.inner, &credentials.link).await;
        }
        self.inner.client().test(credentials).await
    }

    /// The text at `link`, through the proxy of the settings. The certificate is always
    /// checked, whatever `ignore_ssl_certificates` says: the update check trusts what it reads.
    pub async fn verified_text(&self, link: &str) -> Result<String, error::DownloadError> {
        let client = Client::new(&self.settings().user_agent, false, self.inner.proxy.clone());
        let (response, info) = client
            .connect(&http::Credentials::new(link), None, None)
            .await?;
        info.expect_success()?;
        response.text().await.map_err(error::DownloadError::from_reqwest)
    }

    /// `HLSLinkChecker.actualCheck` with the engine's client.
    pub async fn test_hls(&self, credentials: &http::Credentials) -> Result<HlsInfo, error::DownloadError> {
        hls::check(&self.inner.client(), credentials).await
    }

    /// `DownloadManager.addDownload` with `OnDuplicateStrategy.AddNumbered`.
    pub fn add(&self, new: NewDownload) -> Result<u64, AddError> {
        let link = &new.credentials.link;
        if !url::Url::parse(link).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
            return Err(AddError::InvalidLink(link.clone()));
        }
        let folder_text = new.folder.to_string_lossy().into_owned();
        if folder_text.is_empty() || !new.folder.is_absolute() {
            return Err(AddError::InvalidFolder(folder_text));
        }
        let name = new
            .name
            .clone()
            .or_else(|| video::default_name(link))
            .unwrap_or_else(|| names::name_from_link(link));
        if !names::is_valid_file_name(&name) {
            return Err(AddError::InvalidName(name));
        }
        let mut jobs = self.inner.jobs.lock().expect("jobs lock");
        let taken: Vec<PathBuf> = jobs.values().map(|j| j.output_file()).collect();
        let path = names::numbered_if_exists(&new.folder, &name, |p| !taken.iter().any(|t| t == p));
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or(name);
        // `dlListDb.getLastId() + 1`; the first id is 0, as in the Kotlin app.
        let id = {
            let mut last = self.inner.last_id.lock().expect("last id lock");
            *last += 1;
            *last as u64
        };
        let (changed, _) = watch::channel(0);
        let job = Arc::new(Job {
            id,
            kind: new.kind,
            target: Mutex::new(Target {
                credentials: new.credentials,
                folder: names::java_path(&new.folder),
                name,
            }),
            state: Mutex::new(State {
                status: ItemStatus::Added,
                job_status: JobStatus::Idle,
                content_length: -1,
                etag: None,
                error: None,
                booted: false,
                active: false,
                supports_concurrent: None,
                strict: true,
                parts: Vec::new(),
                segments: Vec::new(),
                duration: None,
                date_added: now_ms(),
                start_time: None,
                complete_time: None,
                speed_limit: 0,
                preferred_connection_count: None,
                file_checksum: None,
                server_last_modified: None,
                requested_last_modified: None,
                prepare_percent: None,
            }),
            run: Mutex::new(None),
            changed,
            events: self.inner.events.clone(),
            store: self.inner.settings().db_dir.clone().map(db::Store::new),
            saved_parts: Mutex::new(None),
            throttler: speed::Throttler::new(),
        });
        // `dlListDb.add`: the item, then `last_id.txt` when the id is higher.
        if let Some(store) = &job.store {
            let _ = store.write_item(&job.item());
            let _ = store.write_last_id(i64::try_from(id).unwrap_or(i64::MAX));
        }
        jobs.insert(id, job);
        Ok(id)
    }

    fn job(&self, id: u64) -> Option<Arc<Job>> {
        self.inner.jobs.lock().expect("jobs lock").get(&id).cloned()
    }

    /// `resume`: start the download unless it runs already.
    pub fn start(&self, id: u64) -> bool {
        self.start_by(id, Starter::Other)
    }

    /// `resume(id, ResumedBy(by))`: start the download unless it runs already, and tell the
    /// listeners who started it (`OnJobStarting`).
    pub fn start_by(&self, id: u64, by: Starter) -> bool {
        let Some(job) = self.job(id) else {
            return false;
        };
        {
            let mut st = job.state.lock().expect("state lock");
            if st.active {
                return true;
            }
            st.active = true;
        }
        let _ = self.inner.events.send(Event::Starting(id, by));
        let inner = self.inner.clone();
        let task_job = job.clone();
        let handle = tokio::spawn(async move {
            let saver_job = task_job.clone();
            let run = async move {
                match task_job.kind {
                    Kind::Http if video::quality(&task_job.credentials().link).is_some() => {
                        video::run(inner, task_job).await
                    }
                    Kind::Http => http_job::run(inner, task_job).await,
                    Kind::Hls => hls::run(inner, task_job).await,
                }
            };
            tokio::pin!(run);
            // `startAutoSaver`: save every second while the download runs.
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    () = &mut run => break,
                    _ = tick.tick() => {
                        let downloading = saver_job.state.lock().expect("state lock").job_status
                            == JobStatus::Downloading;
                        if downloading {
                            saver_job.save();
                        }
                    }
                }
            }
        });
        *job.run.lock().expect("run lock") = Some(handle);
        true
    }

    /// `pause`: stop every connection; the download ends Paused.
    pub async fn pause(&self, id: u64) -> bool {
        let Some(job) = self.job(id) else {
            return false;
        };
        let handle = job.run.lock().expect("run lock").take();
        if let Some(handle) = handle {
            handle.abort();
            let _ = handle.await;
        }
        let was_active = job.state.lock().expect("state lock").active;
        if was_active {
            // `onAllFilePartsRemoved`: the file written so far takes the server's time.
            if job.kind == Kind::Http {
                let file = http_job::output_target(&self.inner, &job);
                http_job::apply_last_modified(&job, &file);
            }
            job.canceled(DownloadError::Cancelled);
        }
        true
    }

    /// `DownloadManager.deleteDownload`: stop it, forget it, remove its temporary files, and
    /// the output file when asked; an unfinished download's file always goes.
    pub async fn remove(&self, id: u64, remove_output_file: bool) -> bool {
        if !self.pause(id).await {
            return false;
        }
        let Some(job) = self.inner.jobs.lock().expect("jobs lock").remove(&id) else {
            return false;
        };
        if let Some(store) = &job.store {
            store.remove(id);
        }
        let _ = self.inner.events.send(Event::Removed(id));
        let out = job.output_file();
        let completed = job.state.lock().expect("state lock").status == ItemStatus::Completed;
        let _ = std::fs::remove_dir_all(self.inner.settings().data_dir.join(id.to_string()));
        if job.kind == Kind::Http && self.inner.settings().append_extension_to_incomplete_downloads {
            let _ = std::fs::remove_file(http_job::incomplete_file(&out, id));
        }
        if remove_output_file || !completed {
            let _ = std::fs::remove_file(&out);
        }
        true
    }

    /// New proxy settings, used from the next connection on.
    pub fn set_proxy(&self, config: proxy::ProxyConfig) {
        *self.inner.proxy.write().expect("proxy lock") = config;
    }

    /// `limitGlobalSpeed`: bytes per second for all downloads together; 0 is no limit.
    pub fn set_global_speed_limit(&self, bytes_per_second: i64) {
        self.inner.global_speed.set_bytes_per_second(bytes_per_second);
    }

    /// The item's `speedLimit` and `applySpeedLimit`, then `saveState`; 0 is no limit.
    pub fn set_speed_limit(&self, id: u64, bytes_per_second: i64) -> bool {
        let Some(job) = self.job(id) else {
            return false;
        };
        job.update(|st| st.speed_limit = bytes_per_second);
        job.throttler.set_bytes_per_second(bytes_per_second);
        job.save();
        true
    }

    /// `updateDownloadItem { preferredConnectionCount }` of the progress window: used from the
    /// next start; 0 or less takes the setting.
    pub fn set_connections(&self, id: u64, connections: Option<i32>) -> bool {
        let Some(job) = self.job(id) else {
            return false;
        };
        job.update(|st| st.preferred_connection_count = connections.filter(|c| *c >= 1));
        job.save();
        true
    }

    /// `DownloadJob.reset` (Cancel with "delete partial file" on): stop it and forget what was
    /// downloaded, so the next start begins again; the download is Added again.
    pub async fn reset(&self, id: u64) -> bool {
        if !self.pause(id).await {
            return false;
        }
        let Some(job) = self.job(id) else {
            return false;
        };
        job.update(|st| {
            st.parts.clear();
            st.segments.clear();
            st.content_length = -1;
            st.etag = None;
            st.status = ItemStatus::Added;
            st.job_status = JobStatus::Idle;
            st.error = None;
            st.start_time = None;
            st.complete_time = None;
            st.strict = true;
            if job.kind == Kind::Hls {
                st.duration = None;
            }
        });
        *job.saved_parts.lock().expect("parts lock") = None;
        job.save();
        let _ = std::fs::remove_dir_all(self.inner.settings().data_dir.join(id.to_string()));
        true
    }

    pub fn snapshot(&self, id: u64) -> Option<Snapshot> {
        self.job(id).map(|j| snapshot_of(&j))
    }

    /// Whether an unfinished download has what it downloaded so far on disk: the `.part`
    /// file of HTTP, the segment folder of HLS.
    pub fn has_partial_data(&self, id: u64) -> bool {
        let Some(job) = self.job(id) else {
            return false;
        };
        match job.kind {
            Kind::Http if video::quality(&job.credentials().link).is_none() => {
                incomplete_file(&job.output_file(), id).exists()
            }
            // HLS, and the video of a page.
            _ => self.inner.settings().data_dir.join(id.to_string()).exists(),
        }
    }

    /// `HttpDownloadItem.contentLength` of the add window: the length its link check found,
    /// written to a download that has not started yet. A later start that finds another length
    /// stops with `LengthChanged`, as in Kotlin.
    pub fn set_known_length(&self, id: u64, length: i64) -> bool {
        let Some(job) = self.job(id) else {
            return false;
        };
        {
            let mut st = job.state.lock().expect("state lock");
            if st.status != ItemStatus::Added || st.content_length != -1 || length < 0 {
                return false;
            }
            st.content_length = length;
        }
        job.save();
        true
    }

    /// `HLSDownloadItem.duration` of the add window: the duration its link check found,
    /// written to a download that has not started yet. The first start takes the playlist's.
    pub fn set_known_duration(&self, id: u64, duration: f64) -> bool {
        let Some(job) = self.job(id) else {
            return false;
        };
        {
            let mut st = job.state.lock().expect("state lock");
            if st.status != ItemStatus::Added || st.duration.is_some() || duration <= 0.0 {
                return false;
            }
            st.duration = Some(duration);
        }
        job.save();
        true
    }

    /// `preferredConnectionCount` and `fileChecksum` of the add window's extra settings.
    pub fn set_item_options(&self, id: u64, connections: Option<i32>, checksum: Option<String>) -> bool {
        let Some(job) = self.job(id) else {
            return false;
        };
        job.update(|st| {
            st.preferred_connection_count = connections.filter(|c| *c >= 1);
            st.file_checksum = checksum;
        });
        job.save();
        true
    }

    /// The values the edit window starts from.
    pub fn edit_of(&self, id: u64) -> Option<Edit> {
        let job = self.job(id)?;
        let target = job.target.lock().expect("target lock").clone();
        let st = job.state.lock().expect("state lock");
        Some(Edit {
            credentials: target.credentials,
            folder: target.folder,
            name: target.name,
            speed_limit: st.speed_limit,
            connections: st.preferred_connection_count,
            checksum: st.file_checksum.clone(),
        })
    }

    /// `DownloadSystem.editDownload` with `changeConfig`: pause a running download, move its
    /// output file (and `.part` file) when the folder or name changed, take the new values,
    /// save, and start it again when it was running. Kotlin moves the files into a folder that
    /// must exist and leaves a moved `.part` file behind when the output file then fails to
    /// move; the port makes the folder and moves the `.part` file back.
    pub async fn edit(&self, id: u64, edit: Edit) -> Result<(), EditError> {
        self.edit_with_playlist(id, edit, None).await
    }

    /// `edit` with `HLSDownloadJobExtraConfig`: the playlist of the new link, whose segments an
    /// unfinished HLS download takes (`extraConfigsReceived`).
    pub async fn edit_with_playlist(
        &self,
        id: u64,
        edit: Edit,
        playlist: Option<Playlist>,
    ) -> Result<(), EditError> {
        let job = self.job(id).ok_or(EditError::NotFound)?;
        if !url::Url::parse(&edit.credentials.link).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
            return Err(EditError::InvalidLink(edit.credentials.link));
        }
        if !names::is_valid_file_name(&edit.name) {
            return Err(EditError::InvalidName(edit.name));
        }
        let was_active = job.state.lock().expect("state lock").active;
        if was_active {
            self.pause(id).await;
        }
        let before = job.output_file();
        let after = edit.folder.join(&edit.name);
        let moved = if before == after {
            Ok(())
        } else {
            let part = (job.kind == Kind::Http && self.inner.settings().append_extension_to_incomplete_downloads)
                .then(|| (http_job::incomplete_file(&before, id), http_job::incomplete_file(&after, id)));
            move_output(&before, &after, part)
        };
        if moved.is_ok() {
            *job.target.lock().expect("target lock") = Target {
                credentials: edit.credentials,
                folder: edit.folder,
                name: edit.name,
            };
            job.update(|st| {
                st.speed_limit = edit.speed_limit;
                st.preferred_connection_count = edit.connections.filter(|c| *c >= 1);
                st.file_checksum = edit.checksum;
                if let Some(playlist) = playlist.filter(|_| job.kind == Kind::Hls && st.status != ItemStatus::Completed) {
                    let segments = playlist.into_segments();
                    st.duration = Some(segments.iter().map(|s| s.duration).sum());
                    st.segments = merge_segments(&st.segments, segments);
                }
            });
            job.throttler.set_bytes_per_second(edit.speed_limit);
            job.save();
        }
        if was_active {
            self.start_by(id, Starter::User);
        }
        moved
    }

    pub fn list(&self) -> Vec<Snapshot> {
        let jobs: Vec<Arc<Job>> = self.inner.jobs.lock().expect("jobs lock").values().cloned().collect();
        jobs.iter().map(|j| snapshot_of(j)).collect()
    }

    /// Waits until the download is Completed or Error, or `timeout` passes.
    pub async fn wait(&self, id: u64, timeout: Duration) -> Option<Snapshot> {
        let job = self.job(id)?;
        let mut rx = job.changed.subscribe();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let snap = snapshot_of(&job);
            if snap.is_done() {
                return Some(snap);
            }
            if tokio::time::timeout_at(deadline, rx.changed()).await.is_err() {
                return Some(snapshot_of(&job));
            }
        }
    }
}

/// A job for a download read from the database, with its saved parts.
fn job_from_db(store: &db::Store, loaded: db::Loaded, events: broadcast::Sender<Event>) -> Option<Job> {
    let kind = db::kind_of(&loaded.item);
    let (id, link, headers, (user_agent, username, password), download_page, folder, name, length, status, etag, times, duration, speed_limit, (connections, checksum)) =
        match loaded.item {
            db::Item::Http(i) => (
                i.id,
                i.link,
                i.headers,
                (i.user_agent, i.username, i.password),
                i.download_page,
                i.folder,
                i.name,
                i.content_length,
                i.status,
                i.server_etag,
                (i.date_added, i.start_time, i.complete_time),
                None,
                i.speed_limit,
                (i.preferred_connection_count, i.file_checksum),
            ),
            db::Item::Hls(i) => (
                i.id,
                i.link,
                i.headers,
                (i.user_agent, i.username, i.password),
                i.download_page,
                i.folder,
                i.name,
                i.content_length,
                i.status,
                None,
                (i.date_added, i.start_time, i.complete_time),
                i.duration,
                i.speed_limit,
                (i.preferred_connection_count, i.file_checksum),
            ),
        };
    let id = u64::try_from(id).ok()?;
    // `applySpeedLimit` at boot.
    let throttler = speed::Throttler::new();
    throttler.set_bytes_per_second(speed_limit);
    let parts = loaded.parts.as_ref().map(db::Parts::ranges).unwrap_or_default();
    let segments = loaded.parts.as_ref().map(db::Parts::segments).unwrap_or_default();
    let (changed, _) = watch::channel(0);
    Some(Job {
        id,
        kind,
        target: Mutex::new(Target {
            credentials: Credentials {
                link,
                headers,
                user_agent,
                download_page,
                username,
                password,
            },
            folder: PathBuf::from(folder),
            name,
        }),
        state: Mutex::new(State {
            status: status.into(),
            job_status: JobStatus::Idle,
            content_length: length,
            etag,
            error: None,
            booted: false,
            active: false,
            supports_concurrent: None,
            strict: true,
            parts,
            segments,
            duration,
            date_added: times.0,
            start_time: times.1,
            complete_time: times.2,
            speed_limit,
            preferred_connection_count: connections,
            file_checksum: checksum,
            server_last_modified: None,
            requested_last_modified: None,
            prepare_percent: None,
        }),
        run: Mutex::new(None),
        changed,
        events,
        store: Some(store.clone()),
        saved_parts: Mutex::new(loaded.parts),
        throttler,
    })
}

fn snapshot_of(job: &Job) -> Snapshot {
    let downloaded = job.downloaded();
    let target = job.target.lock().expect("target lock").clone();
    let st = job.state.lock().expect("state lock");
    Snapshot {
        id: job.id,
        kind: job.kind,
        link: target.credentials.link,
        folder: target.folder,
        name: target.name,
        status: st.status,
        job_status: st.job_status.clone(),
        content_length: st.content_length,
        downloaded,
        error: st.error.clone(),
        speed_limit: st.speed_limit,
        date_added: st.date_added,
        start_time: st.start_time,
        complete_time: st.complete_time,
        supports_resume: st.supports_concurrent,
        connections: st.preferred_connection_count,
        parts: match job.kind {
            Kind::Http => st
                .parts
                .iter()
                .map(|p| {
                    let status = if p.is_completed() {
                        PartStatus::Completed
                    } else if p.active && p.how_much_proceed() == 0 {
                        PartStatus::Connecting
                    } else if p.active {
                        PartStatus::Receiving
                    } else if p.injured {
                        PartStatus::Disconnected
                    } else {
                        PartStatus::Idle
                    };
                    PartView {
                        id: p.from,
                        downloaded: p.how_much_proceed(),
                        length: p.to.map(|to| to - p.from + 1),
                        status,
                    }
                })
                .collect(),
            Kind::Hls => st
                .segments
                .iter()
                .map(|s| PartView {
                    id: s.index,
                    downloaded: s.current,
                    length: s.length,
                    status: if s.completed {
                        PartStatus::Completed
                    } else if s.active && s.current == 0 {
                        PartStatus::Connecting
                    } else if s.active {
                        PartStatus::Receiving
                    } else if s.injured {
                        PartStatus::Disconnected
                    } else {
                        PartStatus::Idle
                    },
                })
                .collect(),
        },
        duration: st.duration,
        prepare_percent: st
            .prepare_percent
            .filter(|_| st.job_status == JobStatus::PreparingFile),
    }
}

/// `updateParts` of a known list: the new segments, those of the same number done as before. A
/// segment of another length means another file: all start over. Kotlin builds the merged list
/// and drops it, so a new link kept the old, often expired, segment links.
fn merge_segments(old: &[MediaSegment], new: Vec<MediaSegment>) -> Vec<MediaSegment> {
    let known: HashMap<i64, &MediaSegment> = old.iter().map(|s| (s.index, s)).collect();
    let same = |s: &MediaSegment| known.get(&s.index).is_none_or(|o| o.duration == s.duration);
    if !new.iter().all(same) {
        return new;
    }
    new.into_iter()
        .map(|s| match known.get(&s.index) {
            Some(o) if o.completed => MediaSegment {
                link: s.link,
                ..(*o).clone()
            },
            _ => s,
        })
        .collect()
}

/// How one resume attempt ended (`resumeWithNewScope` and the part callbacks).
pub(crate) enum AttemptEnd {
    Finished,
    /// `pause(e)`: a normal stop or a critical validation error.
    Stop(DownloadError),
    /// `downloadFailedRetryOrPause(e, isInFirstResume)`.
    Failed(DownloadError, bool),
}

/// `resumeWithNewScope` catch block: stop or go to the retry rules.
pub(crate) fn setup_failed(e: DownloadError, in_first_resume: bool) -> AttemptEnd {
    if e.is_cancelled() || e.is_critical() {
        AttemptEnd::Stop(e)
    } else {
        AttemptEnd::Failed(e, in_first_resume)
    }
}

/// The retry loop shared by HTTP and HLS jobs: `resume`, `downloadFailedRetryOrPause`, `retry`.
pub(crate) async fn run_with_retries<F, Fut, G, GFut>(inner: &Inner, job: &Job, mut attempt: F, mut finish: G)
where
    F: FnMut(bool) -> Fut,
    Fut: std::future::Future<Output = AttemptEnd>,
    G: FnMut() -> GFut,
    GFut: std::future::Future<Output = Result<(), DownloadError>>,
{
    let mut in_first_resume = true;
    let mut failed_tries: u32 = 0;
    let mut size_before = job.downloaded();
    loop {
        match attempt(in_first_resume).await {
            AttemptEnd::Finished => {
                job.update(|st| {
                    st.job_status = JobStatus::PreparingFile;
                    st.prepare_percent = None;
                });
                match finish().await {
                    Ok(()) => {
                        job.update(|st| {
                            st.status = ItemStatus::Completed;
                            st.complete_time = Some(now_ms());
                            st.job_status = JobStatus::Finished;
                            st.active = false;
                            st.error = None;
                        });
                        job.save();
                        let _ = job.events.send(Event::Completed(job.id));
                    }
                    Err(e) => job.canceled(e),
                }
                return;
            }
            AttemptEnd::Stop(e) => {
                job.canceled(e);
                return;
            }
            AttemptEnd::Failed(e, first) => {
                if first && failed_tries == 0 && (e.is_network() || e.is_response()) {
                    job.canceled(e);
                    return;
                }
                if e.is_critical() {
                    job.canceled(e);
                    return;
                }
                let size = job.downloaded();
                if size > size_before {
                    failed_tries = 0;
                } else {
                    failed_tries += 1;
                }
                size_before = size;
                let retried = failed_tries.saturating_sub(1);
                if retried < inner.settings().max_download_retry_count {
                    job.update(|st| st.job_status = JobStatus::Retrying);
                    tokio::time::sleep(inner.settings().job_retry_delay).await;
                    in_first_resume = first;
                } else {
                    job.canceled(DownloadError::TooManyErrors(Box::new(e)));
                    return;
                }
            }
        }
    }
}

/// `tryAtomicMove`: rename, or copy and delete across disks.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    prepare_folder(to)?;
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(to);
    std::fs::copy(from, to)?;
    std::fs::remove_file(from)
}

/// `SimpleDownloadDestination.moveOutput`: the `.part` file first, then the output file, each
/// only when it exists.
fn move_output(before: &Path, after: &Path, part: Option<(PathBuf, PathBuf)>) -> Result<(), EditError> {
    let mut part_moved = None;
    if let Some((from, to)) = part.filter(|(from, _)| from.exists()) {
        move_file(&from, &to).map_err(|e| {
            EditError::Move(format!("Failed to move .part file to the new destination: {e}"))
        })?;
        part_moved = Some((from, to));
    }
    let Err(e) = (if before.exists() { move_file(before, after) } else { Ok(()) }) else {
        return Ok(());
    };
    if let Some((from, to)) = part_moved {
        let _ = move_file(&to, &from);
    }
    Err(EditError::Move(format!(
        "Failed to move output file to the new destination: {e}"
    )))
}

/// `DownloadDestination.prepareDestinationFolder`.
pub(crate) fn prepare_folder(file: &Path) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
        if !parent.is_dir() {
            return Err(std::io::Error::other(format!(
                "{} is not a directory",
                parent.display()
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(index: i64, link: &str, duration: f64, completed: bool) -> MediaSegment {
        MediaSegment {
            index,
            link: link.into(),
            duration,
            completed,
            length: completed.then_some(10),
            current: if completed { 10 } else { 4 },
            active: false,
            injured: false,
        }
    }

    #[test]
    fn a_new_playlist_keeps_the_finished_segments() {
        let old = [segment(5, "a5", 2.0, true), segment(6, "a6", 3.0, false)];
        let new = |last: f64| {
            vec![
                segment(5, "b5", 2.0, false),
                segment(6, "b6", last, false),
                segment(7, "b7", 1.0, false),
            ]
        };
        let state = |list: Vec<MediaSegment>| -> Vec<(String, bool, i64)> {
            list.into_iter().map(|s| (s.link, s.completed, s.current)).collect()
        };
        assert_eq!(
            state(merge_segments(&old, new(3.0))),
            [("b5".into(), true, 10), ("b6".into(), false, 4), ("b7".into(), false, 4)]
        );
        // Another duration is another file.
        assert!(merge_segments(&old, new(3.5)).iter().all(|s| !s.completed));
    }

    #[tokio::test]
    async fn percents_of_the_file_and_of_the_segments() {
        let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/percent-work");
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).unwrap();
        let engine = Engine::new(Settings::new(work.join("data")));
        let add = |kind| {
            engine
                .add(NewDownload {
                    kind,
                    credentials: Credentials::new("http://127.0.0.1:9/f"),
                    folder: work.clone(),
                    name: None,
                })
                .unwrap()
        };
        let file = add(Kind::Http);
        assert_eq!(engine.snapshot(file).unwrap().percent(), None);
        let job = engine.job(file).unwrap();
        // Zeros are written with their percent; a pause ends that.
        job.update(|st| st.job_status = JobStatus::PreparingFile);
        let path = work.join("zeros");
        std::fs::write(&path, b"").unwrap();
        let mut seen = Vec::new();
        for length in [1 << 20, 4 << 20] {
            http_job::fill_zeros(&job, &path, length).await.unwrap();
            assert_eq!(std::fs::metadata(&path).unwrap().len(), length as u64);
            seen.push(engine.snapshot(file).unwrap().prepare_percent);
        }
        assert_eq!(seen, [Some(100), Some(100)]);
        job.prepared(Some(42));
        assert_eq!(engine.snapshot(file).unwrap().prepare_percent, Some(42));
        job.canceled(DownloadError::Cancelled);
        job.prepared(Some(43));
        assert_eq!(engine.snapshot(file).unwrap().prepare_percent, None);

        let hls = add(Kind::Hls);
        assert_eq!(engine.snapshot(hls).unwrap().percent(), Some(0));
        assert_eq!(engine.snapshot(hls).unwrap().remaining(10), None);
        engine.job(hls).unwrap().update(|st| {
            st.segments = (0..4).map(|i| segment(i, "s", 1.0, i == 0)).collect();
            st.segments[1].active = true;
            st.segments[1].length = Some(8);
            st.segments[2].current = 0;
            st.segments[3].current = 0;
        });
        // One of four done and half of another: 14 bytes are 37.5 % of 37.
        let s = engine.snapshot(hls).unwrap();
        assert_eq!(s.percent(), Some(37));
        assert_eq!(s.remaining(10), Some(2));
    }
}
