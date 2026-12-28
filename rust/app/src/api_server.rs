//! `Integration` with the settings flow of `AppRepository`: the browser integration server follows
//! `apiEnabled` and `apiPort` while the app runs (500 ms after the last change). A port that
//! cannot be opened turns `apiEnabled` off and says why in a dialog
//! (`cant_run_browser_integration`). The key and its switch are read by each request.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::serve::ListenerExt;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;

use crate::integration::Settings;

/// `debounce(500.milliseconds)`.
const QUIET: Duration = Duration::from_millis(500);
/// How long the requests of a stopping server may take.
const STOP_WITHIN: Duration = Duration::from_secs(2);

/// The port to serve; `None` while the integration is off.
static WANTED: OnceLock<watch::Sender<Option<u16>>> = OnceLock::new();
/// Failures the UI has not shown yet: the first can come before the UI runs.
static FAILURES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The saved port unless `PORT` overrides it (ADR-011), `None` when turned off.
pub fn port(settings: &Settings, over: Option<u16>) -> Option<u16> {
    settings
        .api_enabled
        .then(|| over.unwrap_or(settings.api_port))
}

/// `PORT`.
pub fn port_override() -> Option<u16> {
    std::env::var("PORT").ok().and_then(|p| p.parse().ok())
}

/// `Integration.boot`: serves `app` until the returned task is aborted.
pub fn boot(app: Router, settings: &Settings) -> JoinHandle<()> {
    let (sender, wanted) = watch::channel(port(settings, port_override()));
    // INFALLIBLE: `main` boots the server once.
    assert!(WANTED.set(sender).is_ok(), "the API server booted twice");
    tokio::spawn(run(app, wanted, QUIET, |reason| {
        if let Ok(mut f) = FAILURES.lock() {
            f.push(reason);
        }
        // Before the UI runs there is no event loop: `ui::run` shows what waits.
        let _ = slint::invoke_from_event_loop(show_failures);
    }))
}

/// `IntegrationPortBroadcaster`: the port of the server, -1 while it is off, -2 before it boots.
pub fn integration_port() -> i32 {
    match WANTED.get() {
        Some(sender) => sender.borrow().map_or(-1, i32::from),
        None => UNKNOWN_PORT,
    }
}

/// `INTEGRATION_UNKNOWN`: also what the CLI says when no app runs.
pub const UNKNOWN_PORT: i32 = -2;

/// `apiEnabled` or `apiPort` changed.
pub fn settings_changed(config: &Path) {
    if let Some(sender) = WANTED.get() {
        let new = port(&Settings::load(config), port_override());
        sender.send_if_modified(|p| std::mem::replace(p, new) != new);
    }
}

/// `IntegrationResult.Fail`: the setting goes off and the dialog tells the reason. UI thread.
pub fn show_failures() {
    let failures = match FAILURES.lock() {
        Ok(mut f) => std::mem::take(&mut *f),
        Err(_) => return,
    };
    for reason in failures {
        crate::settings::change("apiEnabled", false.into());
        crate::message_dialog::show_error(crate::tr::t("cant_run_browser_integration"), &reason);
    }
}

struct Server {
    port: u16,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl Server {
    /// Loopback only: the API can add downloads without a key.
    async fn start(app: Router, port: u16) -> std::io::Result<Self> {
        let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)))
            .await?
            .tap_io(|tcp| {
                let _ = tcp.set_nodelay(true);
            });
        let (stop, stopped) = oneshot::channel::<()>();
        let serving = axum::serve(listener, app).with_graceful_shutdown(async {
            let _ = stopped.await;
        });
        let task = tokio::spawn(async move {
            let _ = serving.await;
        });
        Ok(Server {
            port,
            stop: Some(stop),
            task,
        })
    }

    async fn stop(mut self) {
        drop(self.stop.take());
        let _ = tokio::time::timeout(STOP_WITHIN, &mut self.task).await;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run(
    app: Router,
    mut wanted: watch::Receiver<Option<u16>>,
    quiet: Duration,
    failed: impl Fn(String),
) {
    let mut server: Option<Server> = None;
    loop {
        let port = *wanted.borrow_and_update();
        if server.as_ref().map(|s| s.port) != port {
            if let Some(old) = server.take() {
                old.stop().await;
            }
            if let Some(port) = port {
                match Server::start(app.clone(), port).await {
                    Ok(s) => server = Some(s),
                    Err(e) => failed(e.to_string()),
                }
            }
        }
        if wanted.changed().await.is_err() {
            return;
        }
        // Until no change came for `quiet`: a port is typed digit by digit.
        while let Ok(changed) = tokio::time::timeout(quiet, wanted.changed()).await {
            if changed.is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(json: &str) -> Settings {
        let dir = std::env::temp_dir().join(format!(
            "atlas-api-server-{}-{}",
            std::process::id(),
            json.len()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("appSettings.json"), json).unwrap();
        let s = Settings::load(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        s
    }

    #[test]
    fn port_of_the_settings() {
        let on = settings(r#"{"apiPort":8080}"#);
        assert_eq!(port(&on, None), Some(8080));
        assert_eq!(port(&on, Some(9)), Some(9));
        let off = settings(r#"{"apiPort":8080,"apiEnabled":false}"#);
        assert_eq!(port(&off, None), None);
        assert_eq!(port(&off, Some(9)), None);
    }

    async fn answers(port: u16) -> bool {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let Ok(mut tcp) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await else {
            return false;
        };
        let request = b"GET /ping HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
        let mut text = String::new();
        tcp.write_all(request).await.is_ok()
            && tcp.read_to_string(&mut text).await.is_ok()
            && text.ends_with("pong")
    }

    /// Waits up to 10 s for `port` to answer (`up`) or to be free.
    async fn becomes(port: u16, up: bool) -> bool {
        for _ in 0..200 {
            // A refused connection takes Windows 2 s: a closed port is one that can be bound.
            let now = if up {
                answers(port).await
            } else {
                std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
            };
            if now {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        l.local_addr().unwrap().port()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn follows_the_port_and_reports_a_taken_one() {
        let app = Router::new().route("/ping", axum::routing::get(|| async { "pong" }));
        let (first, second) = (free_port(), free_port());
        let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let taken_port = taken.local_addr().unwrap().port();
        let (sender, wanted) = watch::channel(Some(first));
        let (failed, mut failures) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(run(app, wanted, Duration::from_millis(50), move |r| {
            let _ = failed.send(r);
        }));
        assert!(becomes(first, true).await);
        // Another port, without a restart; a passing value is not tried.
        sender.send_replace(Some(taken_port));
        sender.send_replace(Some(second));
        assert!(becomes(second, true).await);
        assert!(becomes(first, false).await);
        assert!(failures.try_recv().is_err());
        // A taken port: the old server stops and the reason comes once.
        sender.send_replace(Some(taken_port));
        let reason = tokio::time::timeout(Duration::from_secs(10), failures.recv()).await;
        assert!(reason.unwrap().is_some_and(|r| !r.is_empty()));
        assert!(becomes(second, false).await);
        assert!(failures.try_recv().is_err());
        // Off, then on again with the free port.
        sender.send_replace(None);
        sender.send_replace(Some(first));
        assert!(becomes(first, true).await);
        sender.send_replace(None);
        assert!(becomes(first, false).await);
        sender.send_replace(Some(first));
        assert!(becomes(first, true).await);
        // The end of the task ends the server.
        task.abort();
        assert!(becomes(first, false).await);
    }
}
