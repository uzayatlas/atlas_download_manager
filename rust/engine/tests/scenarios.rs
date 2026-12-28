//! The engine against the Kotlin contract: every scenario of `rust/e2e` runs through the engine
//! with the test server, and the result must equal `rust/e2e/expected/<scenario>.json`
//! (status, file names, sizes and SHA-256). `AddFailed` compares the kind, not the Java text
//! (ADR-007). The retry delays are shortened; the decisions are Kotlin's.

use std::path::{Path, PathBuf};
use std::time::Duration;

use atlas_e2e::{SCENARIOS, server};
use atlas_engine::{Credentials, DownloadError, Engine, ItemStatus, Kind, NewDownload, Settings};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn files_in(folder: &Path) -> Vec<Value> {
    let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.file_type().unwrap().is_file())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap()))
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
        .into_iter()
        .map(|(name, bytes)| json!({"name": name, "size": bytes.len(), "sha256": hex(&Sha256::digest(&bytes))}))
        .collect()
}

/// The status word as `download show` prints it, or `AddFailed`.
async fn run_scenario(engine: &Engine, base: &str, folder: &Path, kind: &str, path: &str) -> String {
    let new = NewDownload {
        kind: if kind == "hls" { Kind::Hls } else { Kind::Http },
        credentials: Credentials::new(format!("{base}{path}")),
        folder: folder.to_path_buf(),
        name: None,
    };
    let id = match engine.add(new) {
        Ok(id) => id,
        Err(_) => return "AddFailed".to_string(),
    };
    engine.start(id);
    let snap = engine.wait(id, Duration::from_secs(60)).await.unwrap();
    match snap.status {
        ItemStatus::Completed => "Finished".to_string(),
        // The Kotlin exception behind each error, by kind.
        ItemStatus::Error => match snap.error {
            Some(DownloadError::GotAWebPage) => "Error",
            Some(DownloadError::Response { code: 404, .. }) => "Error",
            Some(DownloadError::TooManyErrors(e))
                if matches!(*e, DownloadError::PartTooManyErrors(ref c)
                    if matches!(**c, DownloadError::ServerPartMismatch { .. })) =>
            {
                "Error"
            }
            other => return format!("Error of an unexpected kind: {other:?}"),
        }
        .to_string(),
        other => format!("Timeout ({other:?}, {:?})", snap.job_status),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scenarios_match_the_kotlin_contract() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let expected_dir = manifest.join("../e2e/expected");
    let work = manifest.join("target/scenario-work");
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    std::fs::create_dir_all(&work).unwrap();

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, server::router()).await });

    let mut settings = Settings::new(work.join("data"));
    settings.part_retry_delay = Duration::from_millis(20);
    settings.job_retry_delay = Duration::from_millis(50);
    let engine = Engine::new(settings);

    let runs = SCENARIOS.iter().map(|(name, kind, path)| {
        let engine = engine.clone();
        let base = base.clone();
        let folder = work.join("out").join(name);
        async move {
            std::fs::create_dir_all(&folder).unwrap();
            let status = run_scenario(&engine, &base, &folder, kind, path).await;
            (name.to_string(), status, files_in(&folder))
        }
    });
    let results = futures_util::future::join_all(runs).await;

    let mut failures = Vec::new();
    for (name, status, files) in results {
        let expected: Value = serde_json::from_str(
            &std::fs::read_to_string(expected_dir.join(format!("{name}.json"))).unwrap(),
        )
        .unwrap();
        let expected_status = expected["status"].as_str().unwrap();
        let expected_status = if expected_status.starts_with("AddFailed") {
            "AddFailed"
        } else {
            expected_status
        };
        let expected_files = expected["files"].as_array().unwrap();
        if status != expected_status || &files != expected_files {
            failures.push(format!(
                "{name}: got {status} {files:?}, expected {expected_status} {expected_files:?}"
            ));
        } else {
            println!("{name}: {status} ({} file(s))", files.len());
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
