//! The edit window (`DownloadSystem.editDownload`, `HttpDownloadJob.changeConfig`): a running
//! download is paused, its `.part` file and output file move to the new folder and name, the
//! new link and options are taken and saved, and it runs on from where it was.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use atlas_e2e::server::content;
use atlas_engine::{Credentials, Edit, EditError, Engine, ItemStatus, Kind, NewDownload, Settings};
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;

const LEN: usize = 2_000_000;

/// A slow server with ranges; it notes the lowest range start it served after a reset.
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
            let to: usize = if b.is_empty() {
                LEN - 1
            } else {
                b.parse().ok()?
            };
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
    let chunks: Vec<Vec<u8>> = s.data[from..=to]
        .chunks(16 * 1024)
        .map(<[u8]>::to_vec)
        .collect();
    let stream = futures_util::stream::unfold(chunks.into_iter(), |mut it| async move {
        let next = it.next()?;
        tokio::time::sleep(Duration::from_millis(20)).await;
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
    s.append_extension_to_incomplete_downloads = true;
    s.part_retry_delay = Duration::from_millis(20);
    s.job_retry_delay = Duration::from_millis(50);
    s
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn editing_a_running_download_moves_it_and_runs_on() {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/edit-work");
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    let out = work.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let slow = Slow {
        data: Arc::new(content(11, LEN)),
        lowest_start: Arc::new(AtomicI64::new(i64::MAX)),
    };
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let router = axum::Router::new()
        .route("/f.bin", axum::routing::get(serve))
        .route("/mirror/f.bin", axum::routing::get(serve))
        .with_state(slow.clone());
    tokio::spawn(async move { axum::serve(listener, router).await });

    let engine = Engine::new(settings(&work));
    let id = engine
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new(format!("{base}/f.bin")),
            folder: out.clone(),
            name: None,
        })
        .unwrap();

    // Nothing to edit, or a bad edit: refused, nothing changes.
    assert_eq!(
        engine.edit(id + 7, engine.edit_of(id).unwrap()).await,
        Err(EditError::NotFound)
    );
    let mut bad = engine.edit_of(id).unwrap();
    bad.credentials.link = "ftp://x/f.bin".into();
    assert!(matches!(
        engine.edit(id, bad).await,
        Err(EditError::InvalidLink(_))
    ));
    let mut bad = engine.edit_of(id).unwrap();
    bad.name = "a/b.bin".into();
    assert!(matches!(
        engine.edit(id, bad).await,
        Err(EditError::InvalidName(_))
    ));
    assert_eq!(engine.snapshot(id).unwrap().name, "f.bin");

    engine.start(id);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while engine.snapshot(id).unwrap().downloaded < 200_000 {
        assert!(tokio::time::Instant::now() < deadline, "no progress");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let old_part = atlas_engine::incomplete_file(&out.join("f.bin"), id);
    assert!(old_part.is_file());

    let moved_to = work.join("moved/deeper");
    let edit = Edit {
        credentials: Credentials {
            user_agent: Some("EditAgent/1".into()),
            download_page: Some("https://example.com/page".into()),
            username: Some("u".into()),
            password: Some("p".into()),
            ..Credentials::new(format!("{base}/mirror/f.bin"))
        },
        folder: moved_to.clone(),
        name: "g.bin".into(),
        speed_limit: 0,
        connections: Some(3),
        checksum: Some("sha256:00".into()),
    };
    slow.lowest_start.store(i64::MAX, Ordering::SeqCst);
    engine.edit(id, edit.clone()).await.unwrap();
    assert!(!old_part.exists(), "the .part file stayed behind");
    assert_eq!(engine.edit_of(id).unwrap(), edit);

    let done = engine.wait(id, Duration::from_secs(60)).await.unwrap();
    assert_eq!(done.status, ItemStatus::Completed, "{:?}", done.job_status);
    assert_eq!(done.output_file(), moved_to.join("g.bin"));
    assert_eq!(std::fs::read(done.output_file()).unwrap(), *slow.data);
    assert!(
        slow.lowest_start.load(Ordering::SeqCst) > 0,
        "the edit started the download again"
    );
    assert!(!out.join("f.bin").exists());

    // A finished download moves its file; the saved item has the new values.
    let mut rename = engine.edit_of(id).unwrap();
    rename.name = "h.bin".into();
    engine.edit(id, rename).await.unwrap();
    assert!(!moved_to.join("g.bin").exists());
    assert_eq!(std::fs::read(moved_to.join("h.bin")).unwrap(), *slow.data);
    drop(engine);
    let item = std::fs::read_to_string(work.join(format!("db/downloadlist/{id}.json"))).unwrap();
    for text in [
        "/mirror/f.bin",
        "\"h.bin\"",
        "EditAgent/1",
        "example.com/page",
        "sha256:00",
    ] {
        assert!(item.contains(text), "{text} missing in {item}");
    }
    let again = Engine::new(settings(&work));
    let loaded = again.edit_of(id).unwrap();
    assert_eq!(loaded.name, "h.bin");
    assert_eq!(loaded.connections, Some(3));
    assert_eq!(again.snapshot(id).unwrap().status, ItemStatus::Completed);
}

/// Kotlin leaves the moved `.part` file in the new place when the output file then fails to
/// move; the port moves it back, so the download still finds its parts.
#[tokio::test]
async fn a_failed_move_puts_the_part_file_back() {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/edit-fail-work");
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    let out = work.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let engine = Engine::new(settings(&work));
    let id = engine
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new("http://127.0.0.1:9/f.bin"),
            folder: out.clone(),
            name: None,
        })
        .unwrap();
    let part = atlas_engine::incomplete_file(&out.join("f.bin"), id);
    std::fs::write(&part, b"part").unwrap();
    std::fs::write(out.join("f.bin"), b"out").unwrap();
    // The output file cannot go where a folder of the same name is.
    let blocked = work.join("blocked");
    std::fs::create_dir_all(blocked.join("g.bin").join("inner")).unwrap();
    let mut edit = engine.edit_of(id).unwrap();
    edit.folder = blocked.clone();
    edit.name = "g.bin".into();
    assert!(matches!(engine.edit(id, edit).await, Err(EditError::Move(_))));
    assert_eq!(std::fs::read(&part).unwrap(), b"part");
    assert!(!atlas_engine::incomplete_file(&blocked.join("g.bin"), id).exists());
    assert_eq!(engine.snapshot(id).unwrap().name, "f.bin");
}

/// Kotlin drops the merged segment list, so a download with a new playlist link went on asking
/// for the segments of the old one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_playlist_gives_an_hls_download_its_new_segments() {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/edit-hls-work");
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    let out = work.join("out");
    std::fs::create_dir_all(&out).unwrap();
    // The first segment of the old list works, the others are gone; the paths asked for.
    let asked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let serve = {
        let asked = asked.clone();
        move |uri: axum::http::Uri| {
            let asked = asked.clone();
            async move {
                let path = uri.path().to_string();
                asked.lock().unwrap().push(path.clone());
                let list = |dir: &str| {
                    let lines: String = (0..3)
                        .map(|i| format!("#EXTINF:2.0,\n{dir}/{i}.ts\n"))
                        .collect();
                    format!("#EXTM3U\n{lines}#EXT-X-ENDLIST\n")
                };
                let (status, body) = match path.as_str() {
                    "/old.m3u8" => (StatusCode::OK, list("old")),
                    "/new.m3u8" => (StatusCode::OK, list("new")),
                    "/old/0.ts" => (StatusCode::OK, "zero-".to_string()),
                    "/new/1.ts" => (StatusCode::OK, "one-".to_string()),
                    "/new/2.ts" => (StatusCode::OK, "two".to_string()),
                    _ => (StatusCode::GONE, String::new()),
                };
                Response::builder()
                    .status(status)
                    .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
                    .body(Body::from(body))
                    .unwrap()
            }
        }
    };
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, axum::Router::new().fallback(serve))
            .await
            .unwrap();
    });

    let engine = Engine::new(settings(&work));
    let id = engine
        .add(NewDownload {
            kind: Kind::Hls,
            credentials: Credentials::new(format!("{base}/old.m3u8")),
            folder: out.clone(),
            name: Some("v.ts".into()),
        })
        .unwrap();
    engine.start(id);
    let first_done = async {
        while engine.snapshot(id).unwrap().percent() != Some(33) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), first_done)
        .await
        .unwrap();

    let mut edit = engine.edit_of(id).unwrap();
    edit.credentials.link = format!("{base}/new.m3u8");
    let info = engine.test_hls(&edit.credentials).await.unwrap();
    engine
        .edit_with_playlist(id, edit, Some(info.playlist))
        .await
        .unwrap();
    engine.start(id);
    let end = engine.wait(id, Duration::from_secs(10)).await.unwrap();
    assert_eq!(end.status, ItemStatus::Completed, "{end:?}");
    assert_eq!(std::fs::read(out.join("v.ts")).unwrap(), b"zero-one-two");
    assert!(!asked.lock().unwrap().iter().any(|p| p == "/new/0.ts"));
}
