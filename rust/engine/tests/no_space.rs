//! `NoSpaceInStorageException`: a file larger than the free space of its drive stops the
//! download at once (critical), before any byte is written.

use std::path::PathBuf;
use std::time::Duration;

use atlas_engine::{Credentials, DownloadError, Engine, ItemStatus, Kind, NewDownload, Settings};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;

/// 1 PB: more than any test machine has free.
const HUGE: u64 = 1_000_000_000_000_000;

async fn huge(headers: HeaderMap) -> axum::response::Response {
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let (from, to) = range
        .strip_prefix("bytes=")
        .and_then(|r| r.split_once('-'))
        .and_then(|(a, b)| Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?)))
        .unwrap_or((0, 255));
    let len = (to - from + 1) as usize;
    (
        StatusCode::PARTIAL_CONTENT,
        [
            (header::ACCEPT_RANGES, "bytes".to_string()),
            (header::CONTENT_RANGE, format!("bytes {from}-{to}/{HUGE}")),
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
        ],
        vec![0u8; len],
    )
        .into_response()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_larger_than_the_free_space_stops_the_download() {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/no-space-work");
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    let out = work.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let router = axum::Router::new().route("/huge.bin", axum::routing::get(huge));
    tokio::spawn(async move { axum::serve(listener, router).await });

    let engine = Engine::new(Settings::new(work.join("data")));
    let id = engine
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new(format!("{base}/huge.bin")),
            folder: out.clone(),
            name: None,
        })
        .unwrap();
    engine.start(id);
    let done = engine.wait(id, Duration::from_secs(30)).await.unwrap();
    assert_eq!(done.status, ItemStatus::Error);
    match done.error {
        Some(DownloadError::PrepareDestinationFailed(m)) => {
            assert!(
                m.starts_with(&format!("No space available required={HUGE} , available=")),
                "{m}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(!out.join("huge.bin").exists(), "a file was made");
}
