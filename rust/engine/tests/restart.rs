//! A download stopped in one engine resumes from its saved parts in the next (ADR-015):
//! `createJobForPendingDownloads`, `loadPartState`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use atlas_e2e::server::content;
use atlas_engine::{Credentials, Engine, ItemStatus, Kind, NewDownload, Settings};
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;

const LEN: usize = 3_000_000;

/// A slow server with ranges, which notes the lowest range start it served after `mark`.
#[derive(Clone)]
struct Slow {
    data: Arc<Vec<u8>>,
    lowest_start: Arc<AtomicI64>,
}

async fn serve(State(s): State<Slow>, headers: HeaderMap) -> Response {
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.split_once('-'))
        .and_then(|(a, b)| {
            let from: usize = a.parse().ok()?;
            let to: usize = if b.is_empty() { LEN - 1 } else { b.parse().ok()? };
            Some((from, to.min(LEN - 1)))
        });
    let (status, from, to) = match range {
        Some((from, to)) => (StatusCode::PARTIAL_CONTENT, from, to),
        None => (StatusCode::OK, 0, LEN - 1),
    };
    if to - from > 255 {
        s.lowest_start
            .fetch_min(i64::try_from(from).unwrap(), Ordering::SeqCst);
    }
    let chunks: Vec<Vec<u8>> = s.data[from..=to].chunks(16 * 1024).map(<[u8]>::to_vec).collect();
    let stream = futures_util::stream::unfold(chunks.into_iter(), |mut it| async move {
        let next = it.next()?;
        tokio::time::sleep(Duration::from_millis(30)).await;
        Some((Ok::<_, std::io::Error>(bytes::Bytes::from(next)), it))
    });
    let mut response = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, to - from + 1)
        .header(header::CONTENT_TYPE, "application/octet-stream");
    if status == StatusCode::PARTIAL_CONTENT {
        response = response.header(header::CONTENT_RANGE, format!("bytes {from}-{to}/{LEN}"));
    }
    response.body(Body::from_stream(stream)).unwrap()
}

fn settings(work: &std::path::Path) -> Settings {
    let mut s = Settings::new(work.join("data"));
    s.db_dir = Some(work.join("db"));
    s.part_retry_delay = Duration::from_millis(20);
    s.job_retry_delay = Duration::from_millis(50);
    s
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paused_download_resumes_after_a_restart() {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/restart-work");
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    let out = work.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let slow = Slow {
        data: Arc::new(content(9, LEN)),
        lowest_start: Arc::new(AtomicI64::new(i64::MAX)),
    };
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let router = axum::Router::new()
        .route("/f.bin", axum::routing::get(serve))
        .with_state(slow.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });

    // First run: start, let some bytes in, pause, drop the engine.
    let first = Engine::new(settings(&work));
    let id = first
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new(format!("{base}/f.bin")),
            folder: out.clone(),
            name: None,
        })
        .unwrap();
    first.start(id);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while first.snapshot(id).unwrap().downloaded < 300_000 {
        assert!(tokio::time::Instant::now() < deadline, "no progress");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    first.shutdown().await;
    let stopped = first.snapshot(id).unwrap();
    assert_eq!(stopped.status, ItemStatus::Paused);
    assert!(stopped.downloaded < LEN as i64, "finished before the pause");
    drop(first);
    let item = std::fs::read_to_string(work.join(format!("db/downloadlist/{id}.json"))).unwrap();
    assert!(item.contains("\"status\": \"Paused\""), "{item}");
    assert!(work.join(format!("db/parts/{id}.json")).is_file());
    assert_eq!(
        std::fs::read_to_string(work.join("db/downloadlist/last_id.txt")).unwrap(),
        id.to_string()
    );

    // Second run: the download is there with its progress, and resumes from it.
    let second = Engine::new(settings(&work));
    let loaded = second.snapshot(id).expect("loaded from the database");
    assert_eq!(loaded.status, ItemStatus::Paused);
    assert_eq!(loaded.downloaded, stopped.downloaded);
    slow.lowest_start.store(i64::MAX, Ordering::SeqCst);
    second.start(id);
    let done = second.wait(id, Duration::from_secs(60)).await.unwrap();
    assert_eq!(done.status, ItemStatus::Completed, "{:?}", done.job_status);
    assert!(
        slow.lowest_start.load(Ordering::SeqCst) > 0,
        "the second run downloaded from the start again"
    );
    assert_eq!(std::fs::read(done.output_file()).unwrap(), *slow.data);
    let item = std::fs::read_to_string(work.join(format!("db/downloadlist/{id}.json"))).unwrap();
    assert!(item.contains("\"status\": \"Completed\""), "{item}");
    assert!(!item.contains("\"completeTime\": null"), "{item}");

    // A new download after the restart takes the next id.
    let next = second
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new(format!("{base}/f.bin")),
            folder: out.clone(),
            name: Some("g.bin".into()),
        })
        .unwrap();
    assert_eq!(next, id + 1);
    assert!(second.remove(next, false).await);
    assert!(!work.join(format!("db/downloadlist/{next}.json")).exists());
}
