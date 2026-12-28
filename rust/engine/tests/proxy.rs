//! Proxy settings through real downloads: a manual HTTP proxy with its user name, its exclude
//! patterns, and an address that is refused instead of going direct.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atlas_e2e::server;
use atlas_engine::proxy::{ManualProxy, ProxyConfig, ProxyType};
use atlas_engine::{Credentials, DownloadError, Engine, ItemStatus, Kind, NewDownload, Settings};
use axum::extract::Request;
use axum::middleware::{self, Next};

/// Host and `Proxy-Authorization` of each request the proxy saw.
type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

/// The test server as a forward proxy: it answers absolute-form requests itself and notes
/// their host and `Proxy-Authorization`.
async fn note(seen: Seen, req: Request, next: Next) -> axum::response::Response {
    let host = req.uri().host().unwrap_or("").to_string();
    let auth = req
        .headers()
        .get("proxy-authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    seen.lock().unwrap().push((host, auth));
    next.run(req).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_go_through_the_proxy() {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/proxy-work");
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    let out = work.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let noted = seen.clone();
    let router = server::router().layer(middleware::from_fn(move |req, next| {
        note(noted.clone(), req, next)
    }));
    tokio::spawn(async move { axum::serve(listener, router).await });

    let mut settings = Settings::new(work.join("data"));
    settings.job_retry_delay = Duration::from_millis(50);
    settings.part_retry_delay = Duration::from_millis(20);
    settings.proxy = ProxyConfig::Manual(ManualProxy {
        kind: ProxyType::Http,
        host: "127.0.0.1".into(),
        port,
        username: Some("u".into()),
        password: Some("p".into()),
        exclude_url_patterns: vec!["*skip-proxy*".into()],
    });
    let engine = Engine::new(settings);
    let run = |name: &'static str, link: String| {
        let engine = engine.clone();
        let out = out.clone();
        async move {
            let id = engine
                .add(NewDownload {
                    kind: Kind::Http,
                    credentials: Credentials::new(link),
                    folder: out,
                    name: Some(name.into()),
                })
                .unwrap();
            engine.start(id);
            engine.wait(id, Duration::from_secs(30)).await.unwrap()
        }
    };

    // `.invalid` never resolves: only the proxy can answer it.
    let via = run("via.bin", "http://download.invalid/s/range/100000".into()).await;
    assert_eq!(via.status, ItemStatus::Completed, "{:?}", via.job_status);
    assert_eq!(
        std::fs::read(via.output_file()).unwrap(),
        server::content(1, 100_000)
    );
    {
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty());
        for (host, auth) in seen.iter() {
            assert_eq!(host, "download.invalid");
            assert_eq!(auth.as_deref(), Some("Basic dTpw"), "u:p");
        }
    }

    // An excluded link goes direct, so the unknown host fails and the proxy sees nothing.
    let before = seen.lock().unwrap().len();
    let direct = run(
        "direct.bin",
        "http://download.invalid/skip-proxy/s/range/100".into(),
    )
    .await;
    assert_eq!(direct.status, ItemStatus::Error);
    assert_eq!(seen.lock().unwrap().len(), before);

    // An address that is none is refused, never bypassed.
    engine.set_proxy(ProxyConfig::Manual(ManualProxy {
        kind: ProxyType::Http,
        host: "not a host".into(),
        port,
        username: None,
        password: None,
        exclude_url_patterns: Vec::new(),
    }));
    let refused = run(
        "refused.bin",
        format!("http://127.0.0.1:{port}/s/range/100"),
    )
    .await;
    assert_eq!(refused.status, ItemStatus::Error);
    assert!(
        matches!(refused.error, Some(DownloadError::UnsupportedProxy(_))),
        "{:?}",
        refused.error
    );
    assert!(!out.join("refused.bin").exists());

    // Direct again: the same link downloads without the proxy.
    engine.set_proxy(ProxyConfig::Direct);
    let before = seen.lock().unwrap().len();
    let plain = run("plain.bin", format!("http://127.0.0.1:{port}/s/range/100")).await;
    assert_eq!(plain.status, ItemStatus::Completed);
    let seen = seen.lock().unwrap();
    assert!(
        seen[before..]
            .iter()
            .all(|(host, auth)| host.is_empty() && auth.is_none())
    );
}
