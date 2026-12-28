//! Single instance and the local service the CLI talks to (`SingleInstanceManager`,
//! `SingleInstanceServer`, `DefaultAppIPCServiceImpl`).
//!
//! Like the Kotlin app: `config/app.lock` is held by the running app, and the app serves its
//! service on a random port of 127.0.0.1 written to `config/app.port`. Kotlin speaks kRPC over a
//! web socket; the Rust app has its own data folder (ADR-009), so it speaks plain JSON over HTTP.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use std::sync::Arc;

use atlas_engine::queue::{QueueError, QueueManager};

use atlas_engine::manual::ManualQueue;

use crate::categories::CategoryManager;
use atlas_engine::{AddError, Credentials, Engine, ItemStatus, Kind, NewDownload};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};

/// `NewDownloadTask`.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct AddRequest {
    pub kind: String,
    pub link: String,
    pub headers: Vec<(String, String)>,
    pub folder: Option<String>,
    pub name: Option<String>,
    pub start: bool,
    /// `downloadPage` of the integration; the CLI has none.
    #[serde(default)]
    pub download_page: Option<String>,
    /// `queueId`: the download goes into this queue.
    #[serde(default)]
    pub queue: Option<i64>,
    /// `startQueue`: with a queue, start the queue instead of the download.
    #[serde(default)]
    pub start_queue: bool,
    /// `categoryId`: the download goes into this category (none when it is unknown).
    #[serde(default)]
    pub category: Option<i64>,
    /// The length the add window's link check found (`contentLength` of the new item).
    #[serde(default)]
    pub length: Option<i64>,
    /// The duration an HLS link check found (`duration` of the new item), seconds.
    #[serde(default)]
    pub duration: Option<f64>,
    /// The extra settings of the add window: `preferredConnectionCount`, `fileChecksum`,
    /// `speedLimit` (bytes per second, 0 none) and the credentials.
    #[serde(default)]
    pub connections: Option<i32>,
    #[serde(default)]
    pub checksum: Option<String>,
    #[serde(default)]
    pub speed_limit: i64,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AddResponse {
    pub id: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct IdsRequest {
    pub ids: Vec<i64>,
    #[serde(default)]
    pub remove_file: bool,
}

/// `ShowDownloadIPC`.
#[derive(Debug, Serialize, Deserialize)]
pub struct ShownDownload {
    pub id: u64,
    pub name: String,
    pub folder: String,
    pub status: String,
}

#[derive(Clone)]
struct Service {
    engine: Engine,
    queues: Arc<QueueManager>,
    categories: Arc<CategoryManager>,
    manual: Arc<ManualQueue>,
    default_folder: PathBuf,
}

/// The running app's side: the lock, the port file and the server.
pub struct Instance {
    port_file: PathBuf,
    _lock: File,
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.port_file);
    }
}

pub enum StartError {
    /// `AnotherInstanceIsRunning`.
    AnotherInstance,
    Io(std::io::Error),
}

pub async fn start(
    engine: Engine,
    queues: Arc<QueueManager>,
    categories: Arc<CategoryManager>,
    manual: Arc<ManualQueue>,
    config: &Path,
    default_folder: PathBuf,
) -> Result<Instance, StartError> {
    std::fs::create_dir_all(config).map_err(StartError::Io)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(config.join("app.lock"))
        .map_err(StartError::Io)?;
    if lock.try_lock().is_err() {
        return Err(StartError::AnotherInstance);
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(StartError::Io)?;
    let port = listener.local_addr().map_err(StartError::Io)?.port();
    let service = Service {
        engine,
        queues,
        categories,
        manual,
        default_folder,
    };
    let router = axum::Router::new()
        .route("/ready", get(|| async { "ok" }))
        // `showUserThatAppIsRunning`: the app was started once more.
        .route(
            "/open",
            post(|| async { Json(crate::ui::open_home_from_any_thread()) }),
        )
        .route(
            "/integration-port",
            post(|| async { Json(crate::api_server::integration_port()) }),
        )
        // `exit`: as the menu line. The engine then has its time to save.
        .route(
            "/exit",
            post(|| async { Json(slint::quit_event_loop().is_ok()) }),
        )
        .route("/add", post(add))
        .route(
            "/add-by-gui",
            // A message of the browser may be 4 MB, over the limit of axum.
            post(add_by_gui).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/show", post(show))
        .route("/pause", post(pause))
        .route("/resume", post(resume))
        .route("/remove", post(remove))
        .with_state(service);
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let port_file = config.join("app.port");
    std::fs::write(&port_file, port.to_string()).map_err(StartError::Io)?;
    Ok(Instance {
        port_file,
        _lock: lock,
    })
}

/// Why an add failed: the download was refused, or (after it was added) its queue is unknown.
#[derive(Debug)]
pub enum AddFailure {
    Add(AddError),
    Queue(QueueError),
}

impl std::fmt::Display for AddFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AddFailure::Add(e) => e.fmt(f),
            AddFailure::Queue(e) => e.fmt(f),
        }
    }
}

/// `IntegrationHandlerImp.addDownload`, shared by the CLI and `/start-headless-download`:
/// `DownloadSystem.addDownload` (the download, then `addToQueue`), then the queue started when
/// asked and there is one, else the download when asked. An unknown queue fails after the
/// download was added, as in Kotlin.
pub fn add_download(
    engine: &Engine,
    queues: &QueueManager,
    categories: &CategoryManager,
    manual: &Arc<ManualQueue>,
    default_folder: &Path,
    req: AddRequest,
) -> Result<u64, AddFailure> {
    let mut credentials = Credentials::new(req.link);
    credentials.headers = req.headers.into_iter().collect();
    credentials.download_page = req.download_page;
    credentials.username = req.username;
    credentials.password = req.password;
    credentials.user_agent = req.user_agent;
    let new = NewDownload {
        kind: if req.kind == "hls" {
            Kind::Hls
        } else {
            Kind::Http
        },
        credentials,
        folder: req
            .folder
            .map(PathBuf::from)
            .unwrap_or_else(|| default_folder.to_path_buf()),
        name: req.name,
    };
    let id = engine.add(new).map_err(AddFailure::Add)?;
    if let Some(length) = req.length {
        engine.set_known_length(id, length);
    }
    if let Some(duration) = req.duration {
        engine.set_known_duration(id, duration);
    }
    if req.connections.is_some() || req.checksum.is_some() {
        engine.set_item_options(id, req.connections, req.checksum);
    }
    if req.speed_limit > 0 {
        engine.set_speed_limit(id, req.speed_limit);
    }
    if let Some(queue) = req.queue {
        queues.add_to_queue(queue, id).map_err(AddFailure::Queue)?;
    }
    if let Some(category) = req.category {
        categories.add_items(category, &[id as i64]);
    }
    match req.queue {
        Some(queue) if req.start_queue => {
            queues.get(queue).map_err(AddFailure::Queue)?.start(engine);
        }
        // `userManualResume`: through `ManualDownloadQueue`.
        _ if req.start => manual.resume(id),
        _ => {}
    }
    Ok(id)
}

async fn add(
    State(s): State<Service>,
    Json(req): Json<AddRequest>,
) -> (StatusCode, Json<AddResponse>) {
    match add_download(
        &s.engine,
        &s.queues,
        &s.categories,
        &s.manual,
        &crate::integration::save_location(&s.default_folder),
        req,
    ) {
        Ok(id) => (
            StatusCode::OK,
            Json(AddResponse {
                id: Some(id),
                error: None,
            }),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(AddResponse {
                id: None,
                error: Some(e.to_string()),
            }),
        ),
    }
}

/// `addDownloadByGui` for the native messaging host: its payload; the answer is why it failed.
async fn add_by_gui(Json(payload): Json<String>) -> Json<Option<String>> {
    use crate::add::Taken;
    Json(match crate::integration::add_request(&payload) {
        Err(message) => Some(message),
        Ok((items, options)) => match crate::units::atlas_engine::add_by_gui(&items, &options) {
            Taken::Yes => None,
            Taken::Closing => Some("the app is closing".to_string()),
            Taken::NotOurs => Some("the Kotlin app is the window".to_string()),
        },
    })
}

/// `ShowDownloadIPC.DownloadStatus.fromDownloadStatus(DownloadItemStatus)`.
fn status_name(status: ItemStatus) -> &'static str {
    match status {
        ItemStatus::Paused | ItemStatus::Added => "Paused",
        ItemStatus::Error => "Error",
        ItemStatus::Downloading => "Downloading",
        ItemStatus::Completed => "Finished",
    }
}

/// `showDownload`: the downloads of the given ids, in that order; unknown ids are skipped.
async fn show(State(s): State<Service>, Json(req): Json<IdsRequest>) -> Json<Vec<ShownDownload>> {
    Json(
        req.ids
            .iter()
            .filter_map(|&id| u64::try_from(id).ok().and_then(|id| s.engine.snapshot(id)))
            .map(|snap| ShownDownload {
                id: snap.id,
                name: snap.name,
                folder: snap.folder.to_string_lossy().into_owned(),
                status: status_name(snap.status).to_string(),
            })
            .collect(),
    )
}

async fn pause(State(s): State<Service>, Json(req): Json<IdsRequest>) -> StatusCode {
    for id in req.ids.iter().filter_map(|&i| u64::try_from(i).ok()) {
        // `manualPause`.
        s.manual.pause(id).await;
    }
    StatusCode::OK
}

async fn resume(State(s): State<Service>, Json(req): Json<IdsRequest>) -> StatusCode {
    for id in req.ids.iter().filter_map(|&i| u64::try_from(i).ok()) {
        // `userManualResume`.
        s.manual.resume(id);
    }
    StatusCode::OK
}

async fn remove(State(s): State<Service>, Json(req): Json<IdsRequest>) -> StatusCode {
    for id in req.ids.iter().filter_map(|&i| u64::try_from(i).ok()) {
        s.engine.remove(id, req.remove_file).await;
        // `DownloadSystem.removeDownload`: out of its category too.
        s.categories.remove_items(&[id as i64]);
    }
    StatusCode::OK
}

/// Starts `app` so that it outlives this process: not on this terminal, whose end would close it,
/// and out of the job of a browser. Firefox ends every process in the job of a native messaging
/// host as soon as the host is done, so the app it started died with its new download.
fn spawn_alone(app: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, DETACHED_PROCESS};
        app.creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB);
        if let Ok(child) = app.spawn() {
            return Ok(child);
        }
        // A job may forbid to leave it.
        app.creation_flags(DETACHED_PROCESS);
    }
    app.spawn()
}

/// The CLI's side: finds the running app, starting it first if needed
/// (`IPCServiceProviderAwakerSupport`, `EnsureAppIsAwake`, 10 s).
pub struct Client {
    http: reqwest::Client,
    base: String,
}

fn read_port(config: &Path) -> Option<u16> {
    std::fs::read_to_string(config.join("app.port"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// `showUserThatAppIsRunning`: the running app opens its home window. Starts no app.
pub async fn open_running(config: &Path) {
    // The user started this process: only it may let the other one take the front.
    #[cfg(windows)]
    crate::shell::allow_foreground();
    if let Some(client) = Client::running(config).await {
        let _ = client.call::<(), bool>("/open", &()).await;
    }
}

impl Client {
    /// The running app; `None` when there is none.
    pub async fn running(config: &Path) -> Option<Self> {
        let http = reqwest::Client::builder().no_proxy().build().ok()?;
        let base = Self::ready(&http, config).await?;
        Some(Client { http, base })
    }

    async fn ready(http: &reqwest::Client, config: &Path) -> Option<String> {
        let port = read_port(config)?;
        let base = format!("http://127.0.0.1:{port}");
        let ok = http
            .get(format!("{base}/ready"))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        ok.then_some(base)
    }

    pub async fn connect(config: &Path) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|e| e.to_string())?;
        if let Some(base) = Self::ready(&http, config).await {
            return Ok(Client { http, base });
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut app = std::process::Command::new(exe);
        #[cfg(windows)]
        crate::shell::keep_own_output();
        // `StartIfNotStartedCommand`: no home window.
        app.arg("--background")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        spawn_alone(&mut app).map_err(|e| format!("Can't awake the app: {e}"))?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            if let Some(base) = Self::ready(&http, config).await {
                return Ok(Client { http, base });
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Err("Can't awake the app (its not ready)".to_string())
    }

    pub async fn call<T: Serialize, R: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        body: &T,
    ) -> Result<(u16, R), String> {
        let response = self
            .http
            .post(format!("{}{path}", self.base))
            .header("content-type", "application/json")
            .body(serde_json::to_vec(body).map_err(|e| e.to_string())?)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let bytes = response.bytes().await.map_err(|e| e.to_string())?;
        let value = if bytes.is_empty() {
            serde_json::from_slice(b"null")
        } else {
            serde_json::from_slice(&bytes)
        }
        .map_err(|e| e.to_string())?;
        Ok((status, value))
    }
}
