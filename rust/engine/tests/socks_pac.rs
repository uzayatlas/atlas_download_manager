//! Downloads through a SOCKS proxy, and through the proxies a PAC script names (Windows runs the
//! script). The proxies are small servers here that answer for hosts that do not exist.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atlas_e2e::server;
use atlas_engine::proxy::{ManualProxy, ProxyConfig, ProxyType};
use atlas_engine::{Credentials, Engine, ItemStatus, Kind, NewDownload, Settings, Snapshot};
use axum::Router;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

type Seen = Arc<Mutex<Vec<String>>>;

async fn listen() -> (TcpListener, u16) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

async fn serve(router: Router) -> u16 {
    let (listener, port) = listen().await;
    tokio::spawn(async move { axum::serve(listener, router).await });
    port
}

/// SOCKS5 with or without a password (RFC 1928, 1929). Notes `user:password@host:port` of each
/// connection and leads it to `target`, whatever its host is.
async fn socks(auth: bool, target: u16) -> (u16, Seen) {
    let (listener, port) = listen().await;
    let seen = Seen::default();
    let noted = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = listener.accept().await {
            let noted = noted.clone();
            tokio::spawn(async move {
                assert_eq!(c.read_u8().await?, 5);
                let count = c.read_u8().await?;
                let methods = read(&mut c, count).await?;
                let mut who = String::new();
                if auth {
                    assert!(methods.contains(&2), "{methods:?}");
                    c.write_all(&[5, 2]).await?;
                    c.read_u8().await?;
                    let n = c.read_u8().await?;
                    let user = read(&mut c, n).await?;
                    let n = c.read_u8().await?;
                    let password = read(&mut c, n).await?;
                    c.write_all(&[1, 0]).await?;
                    who = format!(
                        "{}:{}@",
                        String::from_utf8_lossy(&user),
                        String::from_utf8_lossy(&password)
                    );
                } else {
                    assert!(methods.contains(&0), "{methods:?}");
                    c.write_all(&[5, 0]).await?;
                }
                // Connect, reserved, a host name (3): the proxy resolves it.
                assert_eq!(read(&mut c, 4).await?, [5, 1, 0, 3]);
                let n = c.read_u8().await?;
                let host = read(&mut c, n).await?;
                let to = c.read_u16().await?;
                noted
                    .lock()
                    .unwrap()
                    .push(format!("{who}{}:{to}", String::from_utf8_lossy(&host)));
                c.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await?;
                let mut s = TcpStream::connect(("127.0.0.1", target)).await?;
                tokio::io::copy_bidirectional(&mut c, &mut s).await
            });
        }
    });
    (port, seen)
}

async fn read(c: &mut TcpStream, n: u8) -> std::io::Result<Vec<u8>> {
    let mut bytes = vec![0; usize::from(n)];
    c.read_exact(&mut bytes).await?;
    Ok(bytes)
}

struct Work {
    engine: Engine,
    out: PathBuf,
}

impl Work {
    fn new(name: &str, proxy: ProxyConfig) -> Work {
        let work = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(name);
        if work.exists() {
            std::fs::remove_dir_all(&work).unwrap();
        }
        let out = work.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let mut settings = Settings::new(work.join("data"));
        settings.job_retry_delay = Duration::from_millis(50);
        settings.part_retry_delay = Duration::from_millis(20);
        settings.proxy = proxy;
        Work {
            engine: Engine::new(settings),
            out,
        }
    }

    async fn run(&self, name: &str, credentials: Credentials) -> Snapshot {
        let id = self
            .engine
            .add(NewDownload {
                kind: Kind::Http,
                credentials,
                folder: self.out.clone(),
                name: Some(name.into()),
            })
            .unwrap();
        self.engine.start(id);
        self.engine.wait(id, Duration::from_secs(60)).await.unwrap()
    }
}

fn check(s: &Snapshot, size: usize) {
    assert_eq!(s.status, ItemStatus::Completed, "{:?}", s.job_status);
    let bytes = std::fs::read(s.output_file()).unwrap();
    assert_eq!(bytes, server::content(1, size));
}

fn manual_socks(port: u16, user: Option<&str>, password: Option<&str>) -> ProxyConfig {
    ProxyConfig::Manual(ManualProxy {
        kind: ProxyType::Socks,
        host: "127.0.0.1".into(),
        port,
        username: user.map(str::to_string),
        password: password.map(str::to_string),
        exclude_url_patterns: Vec::new(),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_go_through_a_socks_proxy() {
    let target = serve(server::router()).await;
    let (open, seen) = socks(false, target).await;
    let work = Work::new("socks-work", manual_socks(open, None, None));
    let link = || Credentials::new("http://download.invalid/s/range/100000");
    check(&work.run("open.bin", link()).await, 100_000);
    {
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty());
        assert!(seen.iter().all(|s| s == "download.invalid:80"), "{seen:?}");
    }

    let (closed, seen) = socks(true, target).await;
    work.engine
        .set_proxy(manual_socks(closed, Some("us er"), Some("p@:/ş")));
    check(&work.run("closed.bin", link()).await, 100_000);
    {
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty());
        assert!(
            seen.iter().all(|s| s == "us er:p@:/ş@download.invalid:80"),
            "{seen:?}"
        );
    }

    // A proxy that is not there: an error, not a direct connection.
    let (gone, port) = listen().await;
    drop(gone);
    work.engine.set_proxy(manual_socks(port, None, None));
    let link = Credentials::new(format!("http://127.0.0.1:{target}/s/range/100"));
    let failed = work.run("gone.bin", link).await;
    assert_eq!(failed.status, ItemStatus::Error, "{:?}", failed.job_status);
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_go_where_the_script_says() {
    use atlas_engine::DownloadError;
    use axum::extract::Request;
    use axum::middleware::{self, Next};
    use axum::response::{IntoResponse, Response};

    // An HTTP proxy that notes the host and whether the request had a password.
    let seen = Seen::default();
    let noted = seen.clone();
    let note = move |req: Request, next: Next| {
        let noted = noted.clone();
        async move {
            let host = req.uri().host().unwrap_or("").to_string();
            let secret = req.headers().contains_key("authorization");
            noted.lock().unwrap().push(format!("{host} {secret}"));
            if host == "moved.invalid" {
                let to = [("location", "http://socks.invalid/s/range/5000")];
                return (axum::http::StatusCode::FOUND, to).into_response();
            }
            let answer: Response = next.run(req).await;
            answer
        }
    };
    let http = serve(server::router().layer(middleware::from_fn(note))).await;
    let leaked = Seen::default();
    let noted = leaked.clone();
    let watch = move |req: Request, next: Next| {
        if req.headers().contains_key("authorization") {
            noted.lock().unwrap().push(req.uri().to_string());
        }
        next.run(req)
    };
    let target = serve(server::router().layer(middleware::from_fn(watch))).await;
    let (socks, through_socks) = socks(false, target).await;
    let (gone, dead) = listen().await;
    drop(gone);

    let script = format!(
        r#"function FindProxyForURL(url, host) {{
            if (host == "socks.invalid") return "SOCKS 127.0.0.1:{socks}";
            if (host == "second.invalid") return "PROXY 127.0.0.1:{dead}; PROXY 127.0.0.1:{http}";
            if (dnsDomainIs(host, ".invalid")) return "PROXY 127.0.0.1:{http}";
            return "DIRECT";
        }}"#
    );
    let scripts = serve(
        Router::new()
            .route(
                "/proxy.pac",
                axum::routing::get(move || async move {
                    (
                        [("content-type", "application/x-ns-proxy-autoconfig")],
                        script,
                    )
                }),
            )
            .route("/broken.pac", axum::routing::get(|| async { "function (" })),
    )
    .await;
    let pac = |name: &str| ProxyConfig::Pac(format!("http://127.0.0.1:{scripts}/{name}"));
    let work = Work::new("pac-work", pac("proxy.pac"));
    // What a proxy saw for a host, the same line once. A last request of the download before may
    // still come in, so the other hosts are left out.
    let of = |seen: &Seen, host: &str| {
        let mut lines = seen.lock().unwrap().clone();
        lines.retain(|l| l.starts_with(host));
        lines.dedup();
        lines
    };

    let link = Credentials::new("http://download.invalid/s/range/100000");
    check(&work.run("via.bin", link).await, 100_000);
    assert_eq!(of(&seen, "download.invalid"), ["download.invalid false"]);

    // The first proxy of the list does not answer.
    let link = Credentials::new("http://second.invalid/s/range/5000");
    check(&work.run("second.bin", link).await, 5_000);
    assert_eq!(of(&seen, "second.invalid"), ["second.invalid false"]);

    // The script is asked again for the target of a redirect.
    let mut link = Credentials::new("http://moved.invalid/a");
    link.username = Some("u".into());
    link.password = Some("p".into());
    check(&work.run("moved.bin", link).await, 5_000);
    assert_eq!(of(&seen, "moved.invalid"), ["moved.invalid true"]);
    assert_eq!(
        *through_socks.lock().unwrap().first().unwrap(),
        "socks.invalid:80"
    );
    assert!(of(&seen, "socks.invalid").is_empty());
    assert!(leaked.lock().unwrap().is_empty(), "the password went on");

    // `DIRECT`.
    let direct = || Credentials::new(format!("http://127.0.0.1:{target}/s/range/100"));
    check(&work.run("direct.bin", direct()).await, 100);
    assert!(of(&seen, "127.0.0.1").is_empty());

    // A script that is not there or does not run: no way past it.
    for name in ["missing.pac", "broken.pac"] {
        work.engine.set_proxy(pac(name));
        let failed = work.engine.test_link(&direct()).await;
        assert!(
            matches!(failed, Err(DownloadError::ProxyScript(_))),
            "{name}: {failed:?}"
        );
    }
}
