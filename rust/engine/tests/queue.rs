//! Download queues (`QueueManager`, `DownloadQueue`): the main queue file, two downloads at a
//! time, finished ones taken out, a paused one left alone while the queue runs.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use atlas_engine::queue::{MAIN_QUEUE_ID, QueueError, QueueManager};
use atlas_engine::{Credentials, Engine, ItemStatus, JobStatus, Kind, NewDownload, PartStatus, Settings};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("atlas-queue-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn serve() -> String {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, atlas_e2e::server::router()).await });
    base
}

fn engine(dir: &std::path::Path) -> Engine {
    let mut settings = Settings::new(dir.join("data"));
    settings.db_dir = Some(dir.join("db"));
    Engine::new(settings)
}

fn add(engine: &Engine, base: &str, folder: &std::path::Path, name: &str) -> u64 {
    engine
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new(format!("{base}/s/slow/1500000/{name}")),
            folder: folder.to_path_buf(),
            name: None,
        })
        .unwrap()
}

fn running(engine: &Engine, id: u64) -> bool {
    let s = engine.snapshot(id).unwrap();
    matches!(
        s.job_status,
        JobStatus::Resuming
            | JobStatus::Downloading
            | JobStatus::Retrying
            | JobStatus::PreparingFile
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_two_at_a_time_and_empties() {
    let dir = temp("two");
    let base = serve().await;
    let engine = engine(&dir);
    let queues = QueueManager::boot(engine.clone(), &dir.join("db"));
    let main_file = dir.join("db/queues/0.json");
    assert!(main_file.is_file(), "the main queue is written at boot");

    let ids: Vec<u64> = ["a.bin", "b.bin", "c.bin"]
        .iter()
        .map(|n| add(&engine, &base, &dir.join("out"), n))
        .collect();
    for &id in &ids {
        queues.add_to_queue(MAIN_QUEUE_ID, id).unwrap();
    }
    let items = queues.get(MAIN_QUEUE_ID).unwrap().model().queue_items;
    assert_eq!(items, vec![0, 1, 2]);
    assert!(
        std::fs::read_to_string(&main_file)
            .unwrap()
            .contains("\"queueItems\": [\n        0,")
    );

    queues.start_queue(MAIN_QUEUE_ID).unwrap();
    let started = Instant::now();
    let mut max_active = 0;
    while !ids
        .iter()
        .all(|&id| engine.snapshot(id).unwrap().status == ItemStatus::Completed)
    {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the queue did not finish"
        );
        max_active = max_active.max(ids.iter().filter(|&&id| running(&engine, id)).count());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(max_active, 2);
    tokio::time::sleep(Duration::from_millis(700)).await;
    let main = queues.get(MAIN_QUEUE_ID).unwrap();
    assert!(main.model().queue_items.is_empty());
    assert!(
        main.is_active(),
        "stopQueueOnEmpty is off: the queue stays active"
    );
    assert!(
        std::fs::read_to_string(&main_file)
            .unwrap()
            .contains("\"queueItems\": [],")
    );
    assert_eq!(
        queues.add_to_queue(99, ids[0]),
        Err(QueueError::NoSuchQueue(99))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_item_stays_paused_while_the_queue_runs() {
    let dir = temp("paused");
    let base = serve().await;
    let engine = engine(&dir);
    let queues = QueueManager::boot(engine.clone(), &dir.join("db"));
    let a = add(&engine, &base, &dir.join("out"), "a.bin");
    let b = add(&engine, &base, &dir.join("out"), "b.bin");
    queues.add_to_queue(MAIN_QUEUE_ID, a).unwrap();
    queues.add_to_queue(MAIN_QUEUE_ID, b).unwrap();
    queues.start_queue(MAIN_QUEUE_ID).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    engine.pause(a).await;
    let paused = engine.snapshot(a).unwrap();
    assert!(!paused.parts.is_empty());
    assert!(
        paused.parts.iter().all(|p| p.status == PartStatus::Idle),
        "no part of a paused download runs: {:?}",
        paused.parts
    );
    engine.wait(b, Duration::from_secs(60)).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(engine.snapshot(a).unwrap().status, ItemStatus::Paused);
    assert_eq!(engine.snapshot(b).unwrap().status, ItemStatus::Completed);
    assert_eq!(
        queues.get(MAIN_QUEUE_ID).unwrap().model().queue_items,
        vec![a as i64]
    );

    // A new manager reads the queue back.
    drop(queues);
    let again = QueueManager::boot(engine.clone(), &dir.join("db"));
    assert_eq!(
        again.get(MAIN_QUEUE_ID).unwrap().model().queue_items,
        vec![a as i64]
    );
    assert_eq!(again.add_queue("second"), 11);
    assert!(dir.join("db/queues/11.json").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn user_downloads_run_three_at_a_time() {
    use atlas_engine::manual::ManualQueue;
    let dir = temp("manual");
    let base = serve().await;
    let engine = engine(&dir);
    let manual = ManualQueue::boot(engine.clone(), 3);
    let ids: Vec<u64> = (1..=5)
        .map(|n| add(&engine, &base, &dir.join("out"), &format!("m{n}.bin")))
        .collect();
    for &id in &ids {
        manual.resume(id);
    }
    // A paused one leaves the line, and the next waiting one takes its place.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(ids.iter().filter(|&&id| running(&engine, id)).count(), 3);
    // One paused while it waits does not start later.
    assert!(!manual.is_waiting(ids[0]));
    assert!(manual.is_waiting(ids[3]) && manual.is_waiting(ids[4]));
    manual.pause(ids[4]).await;
    assert!(!manual.is_waiting(ids[4]));
    manual.pause(ids[0]).await;
    let started = Instant::now();
    let mut max_active = 0;
    while !ids[1..4]
        .iter()
        .all(|&id| engine.snapshot(id).unwrap().status == ItemStatus::Completed)
    {
        assert!(started.elapsed() < Duration::from_secs(60), "not finished");
        max_active = max_active.max(ids.iter().filter(|&&id| running(&engine, id)).count());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(max_active, 3);
    assert_eq!(engine.snapshot(ids[0]).unwrap().status, ItemStatus::Paused);
    assert_eq!(engine.snapshot(ids[4]).unwrap().status, ItemStatus::Added);
}
