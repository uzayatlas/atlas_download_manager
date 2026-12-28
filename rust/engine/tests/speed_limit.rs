//! Speed limits through real downloads (`SpeedLimiter`): the global one, the download's own,
//! and the download's limit kept in the database.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use atlas_e2e::server;
use atlas_engine::{Credentials, Engine, ItemStatus, Kind, NewDownload, Settings};

const LEN: i64 = 1_572_864; // 1.5 MiB
const LIMIT: i64 = 512 * 1024;

async fn timed_download(
    engine: &Engine,
    base: &str,
    out: &std::path::Path,
    name: &str,
    own_limit: i64,
) -> Duration {
    let id = engine
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new(format!("{base}/s/range/{LEN}")),
            folder: out.to_path_buf(),
            name: Some(name.into()),
        })
        .unwrap();
    if own_limit > 0 {
        assert!(engine.set_speed_limit(id, own_limit));
    }
    let started = Instant::now();
    engine.start(id);
    let done = engine.wait(id, Duration::from_secs(60)).await.unwrap();
    assert_eq!(done.status, ItemStatus::Completed, "{:?}", done.job_status);
    assert_eq!(
        std::fs::metadata(done.output_file()).unwrap().len(),
        LEN as u64
    );
    started.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn limits_hold_the_rate() {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/speed-work");
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    let out = work.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, server::router()).await });

    let mut settings = Settings::new(work.join("data"));
    settings.db_dir = Some(work.join("db"));
    let engine = Engine::new(settings.clone());

    // No limit: well under a second.
    let free = timed_download(&engine, &base, &out, "free.bin", 0).await;
    assert!(free < Duration::from_millis(800), "{free:?}");

    // 256 KiB burst, then 1.25 MiB at 512 KiB/s: about 2.5 s, whatever the part count.
    engine.set_global_speed_limit(LIMIT);
    let global = timed_download(&engine, &base, &out, "global.bin", 0).await;
    assert!(global >= Duration::from_millis(2_200), "{global:?}");
    assert!(global < Duration::from_secs(5), "{global:?}");
    engine.set_global_speed_limit(0);

    // The download's own limit, with no global one.
    let own = timed_download(&engine, &base, &out, "own.bin", LIMIT).await;
    assert!(own >= Duration::from_millis(2_200), "{own:?}");
    assert!(own < Duration::from_secs(5), "{own:?}");

    // The download's limit is saved as `speedLimit` and comes back with it.
    drop(engine);
    let item = std::fs::read_to_string(work.join("db/downloadlist/2.json")).unwrap();
    assert!(item.contains(&format!("\"speedLimit\": {LIMIT}")), "{item}");
    let again = Engine::new(settings);
    assert_eq!(again.snapshot(2).unwrap().speed_limit, LIMIT);
    assert_eq!(again.snapshot(1).unwrap().speed_limit, 0);
}
