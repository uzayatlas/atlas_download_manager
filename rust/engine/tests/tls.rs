//! HTTPS: a TLS front with a self-signed certificate (`tests/tls/`, for 127.0.0.1) before the
//! e2e test server. Not trusted by default, accepted with `ignore_ssl_certificates` (Kotlin's
//! "ignore SSL certificates" setting).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use atlas_e2e::server;
use atlas_engine::{Credentials, DownloadError, Engine, ItemStatus, Kind, NewDownload, Settings};
use sha2::{Digest, Sha256};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// Serves the e2e scenarios over HTTPS; returns the base URL.
async fn https_server() -> String {
    let plain = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let plain_addr = plain.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(plain, server::router()).await });

    let cert = CertificateDer::from(include_bytes!("tls/cert.der").to_vec());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(include_bytes!("tls/key.der").to_vec()));
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else { continue };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else { return };
                let Ok(mut backend) = tokio::net::TcpStream::connect(plain_addr).await else {
                    return;
                };
                let _ = tokio::io::copy_bidirectional(&mut tls, &mut backend).await;
            });
        }
    });
    format!("https://127.0.0.1:{port}")
}

fn engine(work: &Path, ignore: bool) -> Engine {
    let mut settings = Settings::new(work.join("data"));
    settings.part_retry_delay = Duration::from_millis(20);
    settings.job_retry_delay = Duration::from_millis(50);
    settings.ignore_ssl_certificates = ignore;
    Engine::new(settings)
}

async fn download(engine: &Engine, link: String, folder: PathBuf) -> atlas_engine::Snapshot {
    std::fs::create_dir_all(&folder).unwrap();
    let id = engine
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new(link),
            folder,
            name: None,
        })
        .unwrap();
    engine.start(id);
    engine.wait(id, Duration::from_secs(60)).await.unwrap()
}

fn work_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/tls-work").join(name);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
    }
    dir
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn downloads_over_https_when_certificates_are_ignored() {
    let base = https_server().await;
    let work = work_dir("ignored");
    let snap = download(&engine(&work, true), format!("{base}/s/range/1048576"), work.join("out")).await;
    assert_eq!(snap.status, ItemStatus::Completed, "{snap:?}");
    let bytes = std::fs::read(snap.output_file()).unwrap();
    assert_eq!(
        Sha256::digest(&bytes).as_slice(),
        Sha256::digest(server::content(1, 1_048_576)).as_slice()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refuses_an_untrusted_certificate_after_the_retries() {
    let base = https_server().await;
    let work = work_dir("refused");
    let snap = download(&engine(&work, false), format!("{base}/s/range/1048576"), work.join("out")).await;
    assert_eq!(snap.status, ItemStatus::Error, "{snap:?}");
    // An IOException in Kotlin: retried three times, then TooManyErrorException.
    match &snap.error {
        Some(DownloadError::TooManyErrors(e)) => {
            assert!(matches!(**e, DownloadError::Io(_)), "{e:?}")
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(!snap.output_file().exists());
}

/// `verified_text` (the update check) refuses the certificate even when downloads ignore it.
#[tokio::test(flavor = "multi_thread")]
async fn verified_text_never_ignores_certificates() {
    let base = https_server().await;
    let engine = engine(&work_dir("verified"), true);
    assert!(engine.test_link(&Credentials::new(base.clone())).await.is_ok());
    assert!(matches!(
        engine.verified_text(&base).await,
        Err(DownloadError::Network(_) | DownloadError::Io(_))
    ));
}
