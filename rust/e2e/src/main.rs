//! Black-box download scenarios (ADR-013).
//!
//! `atlas-e2e serve [port]` runs the test server alone.
//! `atlas-e2e run kotlin|rust <out-dir> [scenario]` starts the test server, starts the app in
//! portable mode with a fresh data folder, adds every scenario through its CLI, waits for each to
//! finish or fail, and writes one JSON result per scenario to `<out-dir>`. `kotlin` is the
//! reference build in `rust/reference/`, `rust` is `rust/app/target/release` (build it first).
//! `atlas-e2e compare <expected-dir> <actual-dir>` compares two result folders: status, file
//! names, sizes and SHA-256; an `AddFailed` status compares the kind, not the text (ADR-007).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::process::Command;

use atlas_e2e::{SCENARIOS, server};

/// How long one scenario may take before it counts as stuck.
const SCENARIO_TIMEOUT: Duration = Duration::from_secs(120);

/// Restart scenarios: their name, the path on the test server, and whether the download is
/// paused through the CLI before the app is killed (`taskkill /F`, no clean shutdown).
/// Each one downloads part of the file, reopens the app on the same data folder, reads the
/// status it shows, then runs `download resume` and waits for the end.
const RESTART_SCENARIOS: &[(&str, &str, bool)] = &[
    ("restart-paused", "/s/slow/8000000", true),
    ("restart-killed", "/s/slow/8000000", false),
];

/// The queue scenario adds these to the main queue (id 0) without starting them; the last one
/// is added with `--start-queue`. The queue runs `maxConcurrent` (2) at a time.
const QUEUE_LINKS: [&str; 3] = [
    "/s/slow/3000000/a.bin",
    "/s/slow/3000000/b.bin",
    "/s/slow/3000000/c.bin",
];

/// The statuses of a download that runs.
const ACTIVE: [&str; 4] = ["Downloading", "PreparingFile", "Resuming", "Retrying"];

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct FileResult {
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
struct ScenarioResult {
    scenario: String,
    /// The last status the app reported: Finished, Error, Paused, ... or Timeout.
    status: String,
    files: Vec<FileResult>,
    /// The SHA-256 of the content the server means to deliver, where one file is expected.
    source_sha256: Option<String>,
    /// Whether one of the downloaded files has exactly that content.
    source_matched: Option<bool>,
    /// The id the CLI printed for the download.
    #[serde(default)]
    id: Option<String>,
    /// What the app keeps of the download in `config/download_db` (ADR-015), masked by `mask`.
    #[serde(default)]
    db: Option<DbFiles>,
    /// For a restart scenario: the status the reopened app shows before `download resume`.
    #[serde(default)]
    after_restart: Option<String>,
    /// For a queue scenario: the most downloads of the scenario seen running at once.
    #[serde(default)]
    max_active: Option<u32>,
    /// For a queue scenario: `config/download_db/queues/*.json` at the end, by file name.
    #[serde(default)]
    queues: Option<serde_json::Value>,
    /// For a queue scenario: how many downloads the add left in `downloadlist`.
    #[serde(default)]
    added_downloads: Option<usize>,
    /// For the category scenario: `categories/categories.json` at the end.
    #[serde(default)]
    categories: Option<serde_json::Value>,
}

/// `downloadlist/<id>.json` and `parts/<id>.json`, as JSON values (key order does not count).
#[derive(Serialize, Deserialize, PartialEq, Debug, Default)]
struct DbFiles {
    item: Option<serde_json::Value>,
    parts: Option<serde_json::Value>,
}

/// The database fields that hold a time: compared as set or not.
const TIME_KEYS: [&str; 3] = ["dateAdded", "startTime", "completeTime"];

/// Masks what differs between two runs: times, the test server's address and the work folder.
fn mask(value: &mut serde_json::Value, base: &str, work: &str) {
    use serde_json::Value;
    match value {
        Value::String(s) => {
            if s.starts_with(base) {
                *s = s.replacen(base, "{base}", 1);
            }
            if s.starts_with(work) {
                *s = s.replacen(work, "{work}", 1);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| mask(v, base, work)),
        Value::Object(map) => {
            for (key, v) in map.iter_mut() {
                if TIME_KEYS.contains(&key.as_str()) && v.is_number() {
                    *v = Value::String("{time}".into());
                } else {
                    mask(v, base, work);
                }
            }
        }
        _ => {}
    }
}

/// The default category folders without the name of the user's profile folder: the expected
/// results may come from another account.
fn any_user(mut value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match &mut value {
        Value::String(s) => {
            let mut pieces: Vec<&str> = s.split('\\').collect();
            if pieces.len() > 3 && pieces[1].eq_ignore_ascii_case("Users") {
                pieces[2] = "{user}";
                *s = pieces.join("\\");
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| *v = any_user(v.take())),
        Value::Object(map) => map.values_mut().for_each(|v| *v = any_user(v.take())),
        _ => {}
    }
    value
}

/// Reads one database file; `None` when it is missing.
fn read_db_file(path: &Path, base: &str, work: &str) -> Result<Option<serde_json::Value>> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path)?;
    let mut value: serde_json::Value =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    mask(&mut value, base, work);
    Ok(Some(value))
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("serve") => {
            let port = args
                .get(1)
                .map_or(Ok(8765), |p| p.parse())
                .context("port")?;
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
            println!("test server on http://127.0.0.1:{port}/s/");
            axum::serve(listener, server::router()).await?;
            Ok(())
        }
        Some("run") => {
            let (Some(app), Some(out)) = (args.get(1), args.get(2)) else {
                bail!("usage: atlas-e2e run kotlin|rust <out-dir> [scenario]");
            };
            let kind = match app.as_str() {
                "kotlin" => AppKind::Kotlin,
                "rust" => AppKind::Rust,
                other => bail!("unknown app {other}: kotlin or rust"),
            };
            run_app(kind, Path::new(out), args.get(3).map(String::as_str)).await
        }
        Some("compare") => {
            let (Some(expected), Some(actual)) = (args.get(1), args.get(2)) else {
                bail!("usage: atlas-e2e compare <expected-dir> <actual-dir>");
            };
            let differences = compare(Path::new(expected), Path::new(actual))?;
            if differences > 0 {
                bail!("{differences} scenario(s) differ");
            }
            Ok(())
        }
        _ => bail!(
            "usage: atlas-e2e serve [port] | atlas-e2e run kotlin|rust <out-dir> [scenario] | atlas-e2e compare <expected-dir> <actual-dir>"
        ),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum AppKind {
    Kotlin,
    Rust,
}

impl AppKind {
    fn name(self) -> &'static str {
        match self {
            AppKind::Kotlin => "kotlin",
            AppKind::Rust => "rust",
        }
    }

    /// The app folder, its executable, its CLI executable and its portable data folder.
    fn layout(self, root: &Path) -> (PathBuf, &'static str, &'static str, &'static str) {
        match self {
            AppKind::Kotlin => (
                root.join("rust/reference/AtlasDownloadManager"),
                "AtlasDownloadManager.exe",
                "AtlasDownloadManagerCli.exe",
                ".atlasdm",
            ),
            // One binary: `download ...` is its CLI. `.atlasdm` beside it makes it portable.
            AppKind::Rust => (
                root.join("rust/app/target/release"),
                "atlasdownloadmanager.exe",
                "atlasdownloadmanager.exe",
                ".atlasdm",
            ),
        }
    }
}

/// An app build in portable mode with a fresh data folder (see rust/HANDOFF.md).
struct App {
    dir: PathBuf,
    cli_exe: &'static str,
    child: tokio::process::Child,
}

impl App {
    /// Starts the app; `fresh` clears its portable data folder first, otherwise it reopens
    /// on what the last run left.
    async fn start(kind: AppKind, root: &Path, fresh: bool) -> Result<Self> {
        let (dir, exe, cli_exe, data_name) = kind.layout(root);
        if !dir.join(exe).is_file() {
            bail!("{} not found; build it first", dir.join(exe).display());
        }
        let data = dir.join(data_name);
        if fresh && data.exists() {
            std::fs::remove_dir_all(&data).context("clearing the portable data folder")?;
        }
        std::fs::create_dir_all(&data)?;
        if fresh {
            // The progress and completion dialogs open in the middle of the screen for every
            // download the CLI starts; they change nothing the scenarios compare.
            std::fs::create_dir_all(data.join("config"))?;
            std::fs::write(
                data.join("config/appSettings.json"),
                r#"{"showDownloadProgressDialog":false,"showDownloadCompletionDialog":false}"#,
            )?;
        }
        // A killed app leaves its port file: remove it, so the wait below is for the new one.
        let _ = std::fs::remove_file(data.join("config/app.port"));
        let mut command = Command::new(dir.join(exe));
        // `AppArguments.Args.BACKGROUND`: no main window, as when started with Windows.
        command.arg("--background");
        let child = command
            .env("PORT", "0")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("starting {exe}"))?;
        let app = App {
            dir: dir.clone(),
            cli_exe,
            child,
        };
        let started = Instant::now();
        // The Rust CLI starts an app when none answers; wait for this one's port file first,
        // so the CLI never starts a second one.
        if kind == AppKind::Rust {
            while !data.join("config/app.port").exists() {
                if started.elapsed() > Duration::from_secs(120) {
                    bail!("the app wrote no port file within 120 s");
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        while app.cli(&["download", "show"]).await.is_err() {
            if started.elapsed() > Duration::from_secs(120) {
                bail!("the app did not answer its CLI within 120 s");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok(app)
    }

    async fn cli(&self, args: &[&str]) -> Result<String> {
        let out = Command::new(self.dir.join(self.cli_exe))
            .args(args)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .await?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if !out.status.success() {
            bail!(
                "cli {args:?} failed: {}{}",
                text,
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(text)
    }

    async fn stop(mut self) {
        if let Some(pid) = self.child.id() {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .output()
                .await;
        }
        let _ = self.child.wait().await;
    }
}

const STATUSES: [&str; 8] = [
    "Finished",
    "Error",
    "Paused",
    "Downloading",
    "PreparingFile",
    "Resuming",
    "Retrying",
    "Added",
];

/// The status word in the `download show <id>` row of `id`. The table fits the terminal width,
/// so a long folder cuts the status cell: `Finished` shows as `Finishe`, `Paused` as `Pause`
/// (the header is cut too, to `Statu`). The first five letters tell every status apart.
fn status_of(table: &str, id: &str) -> Option<String> {
    table
        .lines()
        // The id is the first number of its row: a later one may be in the folder (`e2e`).
        .filter(|line| line.split(|c: char| !c.is_ascii_digit()).find(|w| !w.is_empty()) == Some(id))
        .find_map(|line| {
            STATUSES
                .iter()
                .find(|s| line.contains(&s[..s.len().min(5)]))
                .map(|s| s.to_string())
        })
}

async fn run_app(app_kind: AppKind, out: &Path, only: Option<&str>) -> Result<()> {
    let root = std::env::current_dir()?;
    let work = root.join("rust/e2e/work").join(app_kind.name());
    if work.exists() {
        std::fs::remove_dir_all(&work)?;
    }
    std::fs::create_dir_all(out)?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let base = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    tokio::spawn(async move { axum::serve(listener, server::router()).await });
    let mut app = App::start(app_kind, &root, true).await?;
    let mut results = Vec::new();
    for (name, kind, path) in SCENARIOS
        .iter()
        .filter(|(n, _, _)| only.is_none_or(|o| o == *n))
    {
        let folder = work.join(name);
        std::fs::create_dir_all(&folder)?;
        let link = format!("{base}{path}");
        let folder_arg = folder.to_string_lossy().into_owned();
        let mut id = None;
        let status = match app
            .cli(&[
                "download",
                "add",
                kind,
                "--link",
                &link,
                "--folder",
                &folder_arg,
                "--start",
            ])
            .await
        {
            // Only the error, without the command line, which holds the random port: the Java
            // exception of the Kotlin CLI, or the `Error:` line of the Rust CLI.
            Err(e) => {
                let text = e.to_string();
                let reason = text
                    .lines()
                    .find_map(|l| {
                        l.split_once("Exception in thread \"main\" ")
                            .map(|(_, r)| r)
                            .or_else(|| l.split_once("Error: ").map(|(_, r)| r))
                    })
                    .unwrap_or("unknown");
                format!("AddFailed: {reason}")
            }
            Ok(text) => {
                let printed = text.trim().to_string();
                let status = wait_for(&app, &printed).await;
                id = Some(printed);
                status
            }
        };
        let files = files_in(&folder)?;
        let source_sha256 = source_content(name).map(|c| hex(&Sha256::digest(&c)));
        let source_matched = source_sha256
            .as_ref()
            .map(|s| files.iter().any(|f| &f.sha256 == s));
        let result = ScenarioResult {
            scenario: name.to_string(),
            status,
            files,
            source_sha256,
            source_matched,
            id,
            db: None,
            after_restart: None,
            max_active: None,
            queues: None,
            added_downloads: None,
            categories: None,
        };
        println!("{name}: {} ({} file(s))", result.status, result.files.len());
        results.push(result);
    }
    // The apps write the database after the status changes: read it once every scenario is
    // done, with a moment for the last writes.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (dir, _, _, data_name) = app_kind.layout(&root);
    let db = dir.join(data_name).join("config/download_db");
    // `java.io.File` writes the folder with `\`; the work folder is masked in that form.
    let work_text = work.to_string_lossy().replace('/', "\\");
    for result in &mut results {
        if let Some(id) = &result.id {
            result.db = Some(DbFiles {
                item: read_db_file(&db.join(format!("downloadlist/{id}.json")), &base, &work_text)?,
                parts: read_db_file(&db.join(format!("parts/{id}.json")), &base, &work_text)?,
            });
        }
        std::fs::write(
            out.join(format!("{}.json", result.scenario)),
            serde_json::to_string_pretty(&result)? + "\n",
        )?;
    }
    for (name, path, pause) in RESTART_SCENARIOS
        .iter()
        .filter(|(n, _, _)| only.is_none_or(|o| o == *n))
    {
        let folder = work.join(name);
        std::fs::create_dir_all(&folder)?;
        let link = format!("{base}{path}");
        let folder_arg = folder.to_string_lossy().into_owned();
        let id = app
            .cli(&[
                "download",
                "add",
                "http",
                "--link",
                &link,
                "--folder",
                &folder_arg,
                "--start",
            ])
            .await?
            .trim()
            .to_string();
        // Some bytes on disk first, so the restart has a part to keep.
        let started = Instant::now();
        while files_in(&folder)?.iter().all(|f| f.size == 0) {
            if started.elapsed() > SCENARIO_TIMEOUT {
                bail!("{name}: nothing written within {SCENARIO_TIMEOUT:?}");
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let before = status_now(&app, &id).await;
        if *pause {
            app.cli(&["download", "pause", &id]).await?;
            let paused = wait_until(&app, &id, |s| s == "Paused").await;
            println!("{name}: {before}, paused: {paused}");
        } else {
            println!("{name}: {before}, killed while downloading");
        }
        // Let the app save what it has (Rust: every second).
        tokio::time::sleep(Duration::from_secs(2)).await;
        app.stop().await;
        app = App::start(app_kind, &root, false).await?;
        let after_restart = status_now(&app, &id).await;
        let status = match app.cli(&["download", "resume", &id]).await {
            Err(e) => format!(
                "ResumeFailed: {}",
                e.to_string().lines().last().unwrap_or("")
            ),
            Ok(_) => wait_for(&app, &id).await,
        };
        tokio::time::sleep(Duration::from_secs(2)).await;
        let files = files_in(&folder)?;
        let source_sha256 = source_content(name).map(|c| hex(&Sha256::digest(&c)));
        let source_matched = source_sha256
            .as_ref()
            .map(|s| files.iter().any(|f| &f.sha256 == s));
        let result = ScenarioResult {
            scenario: name.to_string(),
            status,
            files,
            source_sha256,
            source_matched,
            db: Some(DbFiles {
                item: read_db_file(&db.join(format!("downloadlist/{id}.json")), &base, &work_text)?,
                parts: read_db_file(&db.join(format!("parts/{id}.json")), &base, &work_text)?,
            }),
            id: Some(id),
            after_restart: Some(after_restart),
            max_active: None,
            queues: None,
            added_downloads: None,
            categories: None,
        };
        println!(
            "{name}: after restart {}, then {} ({} file(s))",
            result.after_restart.as_deref().unwrap_or("?"),
            result.status,
            result.files.len()
        );
        std::fs::write(
            out.join(format!("{name}.json")),
            serde_json::to_string_pretty(&result)? + "\n",
        )?;
    }
    if only.is_none_or(|o| o == "queue-main") {
        let result = queue_main(&app, &base, &work, &db, &work_text).await?;
        write_result(out, &result)?;
    }
    if only.is_none_or(|o| o == "queue-unknown") {
        let result = queue_unknown(&app, &base, &work, &db, &work_text).await?;
        write_result(out, &result)?;
    }
    if only.is_none_or(|o| o == "category") {
        let result = category(&app, &base, &work, &db, &work_text).await?;
        write_result(out, &result)?;
    }
    if only.is_none_or(|o| o == "manual-limit") {
        let result = manual_limit(&app, &base, &work).await?;
        write_result(out, &result)?;
    }
    app.stop().await;
    Ok(())
}

/// Five slow downloads added with `--start`, no queue: the user's downloads go through
/// `ManualDownloadQueue`, which runs `maxConcurrentDownloads` (3 by default) at a time.
async fn manual_limit(app: &App, base: &str, work: &Path) -> Result<ScenarioResult> {
    let name = "manual-limit";
    let folder = work.join(name);
    std::fs::create_dir_all(&folder)?;
    let folder_arg = folder.to_string_lossy().into_owned();
    let mut ids = Vec::new();
    for n in 1..=5 {
        let link = format!("{base}/s/slow/6000000/m{n}.bin");
        let args = [
            "download", "add", "http", "--link", &link, "--folder", &folder_arg, "--start",
        ];
        match app.cli(&args).await {
            Ok(text) => ids.push(text.trim().to_string()),
            Err(e) => return Ok(queue_result(name, add_failed(&e), files_in(&folder)?)),
        }
    }
    let (statuses, max_active) = watch(app, &ids).await;
    let mut result = queue_result(name, statuses.join(","), files_in(&folder)?);
    result.id = Some(ids.join(","));
    result.max_active = Some(max_active);
    Ok(result)
}

/// Polls `download show <ids>` until every one is finished or failed: the last statuses and
/// the most seen running at once.
async fn watch(app: &App, ids: &[String]) -> (Vec<String>, u32) {
    let started = Instant::now();
    let mut max_active = 0;
    let mut statuses = vec![String::from("Unknown"); ids.len()];
    while started.elapsed() < SCENARIO_TIMEOUT {
        let mut show = vec!["download", "show"];
        show.extend(ids.iter().map(String::as_str));
        if let Ok(table) = app.cli(&show).await {
            let before = statuses.clone();
            for (status, id) in statuses.iter_mut().zip(ids) {
                if let Some(s) = status_of(&table, id) {
                    *status = s;
                }
            }
            if std::env::var_os("E2E_DEBUG").is_some() && before != statuses {
                eprintln!("{} ms: {statuses:?}", started.elapsed().as_millis());
            }
            let active = statuses.iter().filter(|s| ACTIVE.contains(&s.as_str())).count();
            max_active = max_active.max(active as u32);
            if statuses.iter().all(|s| s == "Finished" || s == "Error") {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    (statuses, max_active)
}

/// `--category 2` (Videos) twice and `--category 999` (none) once, without starting them, then
/// the second Videos download removed: what `categories.json` keeps of each.
async fn category(
    app: &App,
    base: &str,
    work: &Path,
    db: &Path,
    work_text: &str,
) -> Result<ScenarioResult> {
    let name = "category";
    let folder = work.join(name);
    std::fs::create_dir_all(&folder)?;
    let folder_arg = folder.to_string_lossy().into_owned();
    let before = count_downloads(db);
    let mut ids = Vec::new();
    for (file, category) in [("x.mp4", "2"), ("y.bin", "999"), ("z.mp4", "2")] {
        let link = format!("{base}/s/range/1000/{file}");
        let args = [
            "download", "add", "http", "--link", &link, "--folder", &folder_arg, "--category",
            category,
        ];
        match app.cli(&args).await {
            Ok(text) => ids.push(text.trim().to_string()),
            Err(e) => ids.push(add_failed(&e)),
        }
    }
    let removed = match ids.last() {
        Some(id) => app.cli(&["download", "remove", id]).await.is_ok(),
        None => false,
    };
    tokio::time::sleep(Duration::from_secs(2)).await;
    let file = db.join("categories/categories.json");
    let mut result = queue_result(
        name,
        format!("removed last: {removed}"),
        files_in(&folder)?,
    );
    result.id = Some(ids.join(","));
    result.added_downloads = Some(count_downloads(db) - before);
    result.categories = read_db_file(&file, base, work_text)?;
    Ok(result)
}

fn write_result(out: &Path, result: &ScenarioResult) -> Result<()> {
    println!(
        "{}: {} ({} file(s), max active {:?}, added {:?})",
        result.scenario,
        result.status,
        result.files.len(),
        result.max_active,
        result.added_downloads
    );
    std::fs::write(
        out.join(format!("{}.json", result.scenario)),
        serde_json::to_string_pretty(result)? + "\n",
    )?;
    Ok(())
}

/// How many downloads `downloadlist` holds.
fn count_downloads(db: &Path) -> usize {
    std::fs::read_dir(db.join("downloadlist"))
        .map(|d| {
            d.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .count()
        })
        .unwrap_or(0)
}

/// Every `queues/*.json`, masked, by file name.
fn read_queues(db: &Path, base: &str, work: &str) -> Result<serde_json::Value> {
    let mut map = serde_json::Map::new();
    if let Ok(dir) = std::fs::read_dir(db.join("queues")) {
        for entry in dir.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".json")
                && let Some(value) = read_db_file(&entry.path(), base, work)?
            {
                map.insert(name, value);
            }
        }
    }
    Ok(serde_json::Value::Object(map))
}

/// The `AddFailed: <reason>` status of a failed `download add`, without the command line.
fn add_failed(e: &anyhow::Error) -> String {
    let text = e.to_string();
    let reason = text
        .lines()
        .find_map(|l| {
            l.split_once("Exception in thread \"main\" ")
                .map(|(_, r)| r)
                .or_else(|| l.split_once("Error: ").map(|(_, r)| r))
        })
        .unwrap_or("unknown");
    format!("AddFailed: {reason}")
}

fn queue_result(scenario: &str, status: String, files: Vec<FileResult>) -> ScenarioResult {
    ScenarioResult {
        scenario: scenario.to_string(),
        status,
        files,
        source_sha256: None,
        source_matched: None,
        id: None,
        db: None,
        after_restart: None,
        max_active: None,
        queues: None,
        added_downloads: None,
        categories: None,
    }
}

/// Three downloads into the main queue, the last with `--start-queue`: the queue runs two at a
/// time and takes each finished one out.
async fn queue_main(
    app: &App,
    base: &str,
    work: &Path,
    db: &Path,
    work_text: &str,
) -> Result<ScenarioResult> {
    let name = "queue-main";
    let folder = work.join(name);
    std::fs::create_dir_all(&folder)?;
    let folder_arg = folder.to_string_lossy().into_owned();
    let before = count_downloads(db);
    let mut ids = Vec::new();
    for (i, path) in QUEUE_LINKS.iter().enumerate() {
        let link = format!("{base}{path}");
        let mut args = vec![
            "download", "add", "http", "--link", &link, "--folder", &folder_arg, "--queue", "0",
        ];
        if i + 1 == QUEUE_LINKS.len() {
            args.push("--start-queue");
        }
        match app.cli(&args).await {
            Ok(text) => {
                if std::env::var_os("E2E_DEBUG").is_some() {
                    eprintln!("added {} at {:?}", text.trim(), std::time::SystemTime::now());
                }
                ids.push(text.trim().to_string());
            }
            Err(e) => {
                let mut result = queue_result(name, add_failed(&e), files_in(&folder)?);
                result.queues = Some(read_queues(db, base, work_text)?);
                return Ok(result);
            }
        }
    }
    let started = Instant::now();
    let mut max_active = 0;
    let mut statuses = vec![String::from("Unknown"); ids.len()];
    while started.elapsed() < SCENARIO_TIMEOUT {
        let mut show = vec!["download", "show"];
        show.extend(ids.iter().map(String::as_str));
        let shown = app.cli(&show).await;
        if let Ok(table) = shown {
            let before = statuses.clone();
            for (status, id) in statuses.iter_mut().zip(&ids) {
                if let Some(s) = status_of(&table, id) {
                    *status = s;
                }
            }
            if std::env::var_os("E2E_DEBUG").is_some() && before != statuses {
                eprintln!("{} ms: {statuses:?}", started.elapsed().as_millis());
            }
            let active = statuses.iter().filter(|s| ACTIVE.contains(&s.as_str())).count();
            max_active = max_active.max(active as u32);
            if statuses.iter().all(|s| s == "Finished" || s == "Error") {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut result = queue_result(name, statuses.join(","), files_in(&folder)?);
    result.id = Some(ids.join(","));
    result.max_active = Some(max_active);
    result.queues = Some(read_queues(db, base, work_text)?);
    result.added_downloads = Some(count_downloads(db) - before);
    Ok(result)
}

/// `--queue 99`, a queue that does not exist.
async fn queue_unknown(
    app: &App,
    base: &str,
    work: &Path,
    db: &Path,
    work_text: &str,
) -> Result<ScenarioResult> {
    let name = "queue-unknown";
    let folder = work.join(name);
    std::fs::create_dir_all(&folder)?;
    let folder_arg = folder.to_string_lossy().into_owned();
    let link = format!("{base}/s/range/1000/u.bin");
    let before = count_downloads(db);
    let added = app
        .cli(&[
            "download", "add", "http", "--link", &link, "--folder", &folder_arg, "--queue", "99",
        ])
        .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let status = match &added {
        Err(e) => add_failed(e),
        Ok(text) => status_now(app, text.trim()).await,
    };
    let mut result = queue_result(name, status, files_in(&folder)?);
    result.id = added.ok().map(|t| t.trim().to_string());
    result.queues = Some(read_queues(db, base, work_text)?);
    result.added_downloads = Some(count_downloads(db) - before);
    Ok(result)
}

/// The status in `download show <id>`, if the CLI answers with one; with `E2E_DEBUG` set it
/// prints what the CLI said otherwise.
async fn show_status(app: &App, id: &str) -> Option<String> {
    let shown = app.cli(&["download", "show", id]).await;
    let status = shown.as_ref().ok().and_then(|t| status_of(t, id));
    if status.is_none() && std::env::var_os("E2E_DEBUG").is_some() {
        eprintln!("show {id}: {shown:?}");
    }
    status
}

/// The status `download show <id>` gives now, after up to 30 s of asking.
async fn status_now(app: &App, id: &str) -> String {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(30) {
        if let Some(status) = show_status(app, id).await {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    "Unknown".into()
}

/// Polls until the status passes `done`; returns it, or `Timeout (<last status>)`.
async fn wait_until(app: &App, id: &str, done: impl Fn(&str) -> bool) -> String {
    let started = Instant::now();
    let mut last = String::from("Unknown");
    while started.elapsed() < SCENARIO_TIMEOUT {
        if let Some(status) = show_status(app, id).await {
            if done(&status) {
                return status;
            }
            last = status;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    format!("Timeout ({last})")
}

/// Polls `download show <id>` until the download finishes or fails.
async fn wait_for(app: &App, id: &str) -> String {
    let started = Instant::now();
    let mut last = String::from("Unknown");
    while started.elapsed() < SCENARIO_TIMEOUT {
        if std::env::var_os("E2E_DEBUG").is_some() {
            eprintln!("show {id}: {:?}", app.cli(&["download", "show", id]).await);
        }
        if let Ok(table) = app.cli(&["download", "show", id]).await
            && let Some(status) = status_of(&table, id)
        {
            if status == "Finished" || status == "Error" {
                return status;
            }
            last = status;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    format!("Timeout ({last})")
}

fn files_in(folder: &Path) -> Result<Vec<FileResult>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            let bytes = std::fs::read(entry.path())?;
            let hash = Sha256::digest(&bytes);
            files.push(FileResult {
                name: entry.file_name().to_string_lossy().into_owned(),
                size: bytes.len() as u64,
                sha256: hex(&hash),
            });
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}

/// The status as compared: `AddFailed` by its kind only (ADR-007).
fn status_kind(status: &str) -> &str {
    if status.starts_with("AddFailed") {
        "AddFailed"
    } else {
        status
    }
}

/// The differences between two results, empty when they agree.
fn differences(expected: &ScenarioResult, actual: &ScenarioResult) -> Vec<String> {
    let mut out = Vec::new();
    if status_kind(&expected.status) != status_kind(&actual.status) {
        out.push(format!("status: expected {}, got {}", expected.status, actual.status));
    }
    if expected.files != actual.files {
        out.push(format!(
            "files: expected {:?}, got {:?}",
            expected.files, actual.files
        ));
    }
    if expected.source_matched != actual.source_matched {
        out.push(format!(
            "source_matched: expected {:?}, got {:?}",
            expected.source_matched, actual.source_matched
        ));
    }
    if expected.after_restart != actual.after_restart {
        out.push(format!(
            "after_restart: expected {:?}, got {:?}",
            expected.after_restart, actual.after_restart
        ));
    }
    if expected.max_active != actual.max_active {
        out.push(format!(
            "max_active: expected {:?}, got {:?}",
            expected.max_active, actual.max_active
        ));
    }
    if expected.queues != actual.queues {
        out.push(format!(
            "queues: expected {:?}, got {:?}",
            expected.queues, actual.queues
        ));
    }
    if expected.categories.clone().map(any_user) != actual.categories.clone().map(any_user) {
        out.push(format!(
            "categories: expected {:?}, got {:?}",
            expected.categories, actual.categories
        ));
    }
    if expected.added_downloads != actual.added_downloads {
        out.push(format!(
            "added_downloads: expected {:?}, got {:?}",
            expected.added_downloads, actual.added_downloads
        ));
    }
    if expected.id != actual.id {
        out.push(format!("id: expected {:?}, got {:?}", expected.id, actual.id));
    }
    let empty = DbFiles::default();
    let (e, a) = (
        expected.db.as_ref().unwrap_or(&empty),
        actual.db.as_ref().unwrap_or(&empty),
    );
    for (what, e, a) in [("item", &e.item, &a.item), ("parts", &e.parts, &a.parts)] {
        if e != a {
            out.push(format!(
                "db {what}: expected {}, got {}",
                e.as_ref().map_or("none".into(), |v| v.to_string()),
                a.as_ref().map_or("none".into(), |v| v.to_string())
            ));
        }
    }
    out
}

fn read_result(path: &Path) -> Result<ScenarioResult> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

fn result_names(dir: &Path) -> Result<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_suffix(".json")
                .map(str::to_string)
        })
        .collect();
    names.sort();
    Ok(names)
}

/// Compares every expected scenario with the actual one; returns how many differ.
fn compare(expected_dir: &Path, actual_dir: &Path) -> Result<usize> {
    let expected_names = result_names(expected_dir)?;
    let actual_names = result_names(actual_dir)?;
    let mut differing = 0;
    let mut same = 0;
    for name in &expected_names {
        let expected = read_result(&expected_dir.join(format!("{name}.json")))?;
        let actual_path = actual_dir.join(format!("{name}.json"));
        if !actual_path.exists() {
            println!("{name}: missing");
            differing += 1;
            continue;
        }
        let diffs = differences(&expected, &read_result(&actual_path)?);
        if diffs.is_empty() {
            same += 1;
            println!("{name}: same ({})", status_kind(&expected.status));
        } else {
            differing += 1;
            println!("{name}: DIFFERS");
            for d in diffs {
                println!("  {d}");
            }
        }
    }
    for name in actual_names.iter().filter(|n| !expected_names.contains(n)) {
        println!("{name}: not in the expected results");
        differing += 1;
    }
    println!("{same}/{} scenarios same", expected_names.len());
    Ok(differing)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The content a scenario should end up as, where that is one known file.
fn source_content(scenario: &str) -> Option<Vec<u8>> {
    use server::content;
    Some(match scenario {
        "range-1mb" => content(1, 1_048_576),
        "range-named" => content(1, 10_000),
        "norange-300k" => content(2, 307_200),
        "chunked-200k" => content(3, 200_000),
        "zero-length" => Vec::new(),
        "disposition" => content(4, 100_000),
        "redirect" => content(1, 65_536),
        "flaky-2mb" => content(5, 2_000_000),
        // The content does not depend on the size, so the first 1,000,000 bytes match either way.
        "size-change" => content(6, 1_000_000),
        "etag-change" => content(7, 1_000_000),
        "hls" => (0..3).flat_map(|n| content(10 + n, 100_000)).collect(),
        "restart-paused" | "restart-killed" => content(8, 8_000_000),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(status: &str, size: u64) -> ScenarioResult {
        ScenarioResult {
            scenario: "s".into(),
            status: status.into(),
            files: vec![FileResult { name: "a".into(), size, sha256: "x".into() }],
            source_sha256: None,
            source_matched: None,
            id: None,
            db: None,
            after_restart: None,
            max_active: None,
            queues: None,
            added_downloads: None,
            categories: None,
        }
    }

    #[test]
    fn masks_times_address_and_work_folder() {
        let mut v = serde_json::json!({
            "link": "http://127.0.0.1:5000/s/a",
            "folder": "C:\\w\\kotlin\\a",
            "dateAdded": 17,
            "startTime": null,
            "list": [{"link": "seg0.ts"}]
        });
        mask(&mut v, "http://127.0.0.1:5000", "C:\\w\\kotlin");
        assert_eq!(
            v,
            serde_json::json!({
                "link": "{base}/s/a",
                "folder": "{work}\\a",
                "dateAdded": "{time}",
                "startTime": null,
                "list": [{"link": "seg0.ts"}]
            })
        );
    }

    #[test]
    fn compares_add_failures_by_kind() {
        let kotlin = result("AddFailed: java.lang.IllegalArgumentException: name of new download is not valid: a?b", 1);
        let rust = result("AddFailed: name of new download is not valid: a?b", 1);
        assert!(differences(&kotlin, &rust).is_empty());
        assert_eq!(differences(&result("Finished", 1), &result("Error", 1)).len(), 1);
        assert_eq!(differences(&result("Finished", 1), &result("Finished", 2)).len(), 1);
    }

    #[test]
    fn category_folders_of_any_user_are_the_same() {
        let of = |path: &str| any_user(serde_json::json!([{ "path": path }]));
        assert_eq!(of("C:\\Users\\A\\Downloads\\x"), of("C:\\Users\\b\\Downloads\\x"));
        assert_ne!(of("C:\\Users\\A\\Downloads\\x"), of("C:\\Users\\A\\Downloads\\y"));
        assert_ne!(of("D:\\files\\A\\x"), of("D:\\files\\b\\x"));
    }

    #[test]
    fn finds_the_status_of_one_row() {
        let table = "ID | Status   | Name\n12 | Finished | a.bin\n3  | Error    | b.bin\n";
        assert_eq!(status_of(table, "3").as_deref(), Some("Error"));
        assert_eq!(status_of(table, "12").as_deref(), Some("Finished"));
        assert_eq!(status_of(table, "1"), None);
        let squeezed = "? 0  ? Finishe? 30720? C:\\very\\long\\folder?\n";
        let cut = "? 0  ? Pause? 800000? C:\\very\\long\\folder?\n";
        assert_eq!(status_of(cut, "0").as_deref(), Some("Paused"));
        assert_eq!(status_of(squeezed, "0").as_deref(), Some("Finished"));
        let many = "? 0  ? Downloadin? a.bi? C:\\rust\\e2e\\work?\n? 2  ? Paused    ? c.bi? C:\\rust\\e2e\\work?\n";
        assert_eq!(status_of(many, "2").as_deref(), Some("Paused"));
    }
}
