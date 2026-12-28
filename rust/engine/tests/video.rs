//! The video of a page through the real yt-dlp and ffmpeg (`node rust/app/package/tools.mjs`
//! gets them), against a server of this test. Without the tools the test says so and passes.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use atlas_engine::{Credentials, Engine, ItemStatus, JobStatus, Kind, NewDownload, Settings};
use axum::response::Html;
use axum::routing::get;

fn tools() -> Option<PathBuf> {
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/package/tools");
    let there = tools.join("yt-dlp.exe").is_file() && tools.join("ffmpeg/ffmpeg.exe").is_file();
    if !there {
        eprintln!("skipped: no yt-dlp in {}", tools.display());
    }
    there.then(|| std::fs::canonicalize(tools).unwrap())
}

/// A DASH stream with its picture and its sound apart, as YouTube has them.
fn make_stream(tools: &Path, to: &Path) {
    let done = Command::new(tools.join("ffmpeg/ffmpeg.exe"))
        .current_dir(to)
        .args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=20"])
        .args(["-f", "lavfi", "-i", "sine=duration=20", "-c:v", "mpeg4", "-b:v", "1500k"])
        .args(["-c:a", "aac", "-f", "dash", "-seg_duration", "2", "film.mpd"])
        .status()
        .unwrap();
    assert!(done.success());
}

/// `codec_type` of the streams of a file.
fn streams(tools: &Path, file: &Path) -> String {
    let out = Command::new(tools.join("ffmpeg/ffprobe.exe"))
        .args(["-v", "error", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(file)
        .output()
        .unwrap();
    let mut list: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .collect();
    list.sort();
    list.join(" ")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn page_videos() {
    let Some(tools) = tools() else { return };
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/video-work");
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    let site = work.join("site");
    std::fs::create_dir_all(&site).unwrap();
    make_stream(&tools, &site);
    let files = site.clone();
    let router = axum::Router::new()
        .route(
            "/watch",
            get(|| async {
                Html(
                    "<html><head><title>My: film</title></head><body><video>\
                     <source src=\"/files/film.mpd\" type=\"application/dash+xml\"></video></body></html>",
                )
            }),
        )
        .route("/empty", get(|| async { Html("<html><title>x</title>nothing</html>") }))
        .route(
            "/files/{name}",
            get(move |axum::extract::Path(name): axum::extract::Path<String>| {
                let file = files.join(name);
                async move {
                    let mime = if file.extension().is_some_and(|e| e == "mpd") {
                        "application/dash+xml"
                    } else {
                        "video/iso.segment"
                    };
                    ([("content-type", mime)], std::fs::read(file).unwrap_or_default())
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, router).await });

    let mut settings = Settings::new(work.join("data"));
    settings.db_dir = Some(work.join("db"));
    settings.tools_dir = Some(tools.clone());
    let engine = Engine::new(settings.clone());
    let out = work.join("out");
    let add = |engine: &Engine, link: String, name: &str| {
        engine
            .add(NewDownload {
                kind: Kind::Http,
                credentials: Credentials::new(link),
                folder: out.clone(),
                name: Some(name.into()),
            })
            .unwrap()
    };
    let wait = Duration::from_secs(60);

    // The link check names it after the page.
    let link = format!("{base}/watch#atlas-video=best");
    let info = engine.test_link(&Credentials::new(link.clone())).await.unwrap();
    assert!(info.is_successful());
    // yt-dlp counts the videos of a page it has no rules for.
    assert_eq!(info.file_name().as_deref(), Some("My: film (1).mp4"));

    // Slow enough to pause; what is there stays, and a new engine goes on with it.
    let film = add(&engine, link, "film.mp4");
    engine.set_speed_limit(film, 300_000);
    engine.start(film);
    let mut seen = 0;
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        seen = engine.snapshot(film).unwrap().downloaded;
        if seen > 200_000 {
            break;
        }
    }
    assert!(seen > 200_000, "{:?}", engine.snapshot(film));
    engine.pause(film).await;
    let paused = engine.snapshot(film).unwrap();
    assert_eq!(paused.status, ItemStatus::Paused);
    assert!(engine.has_partial_data(film));
    // Its processes are gone: nothing is written any more.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let size = || -> u64 {
        std::fs::read_dir(work.join("data").join(film.to_string()))
            .unwrap()
            .map(|e| e.unwrap().metadata().unwrap().len())
            .sum()
    };
    let before = size();
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(size(), before);
    drop(engine);
    let engine = Engine::new(settings.clone());
    assert_eq!(engine.snapshot(film).unwrap().status, ItemStatus::Paused);
    engine.start(film);
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    // A new limit while it runs.
    engine.set_speed_limit(film, 0);

    // At the same time: the sound alone, and a page without a video.
    let sound = add(&engine, format!("{base}/watch#atlas-video=audio"), "film.mp3");
    engine.start(sound);
    let nothing = add(&engine, format!("{base}/empty#atlas-video=720"), "x.mp4");
    engine.start(nothing);

    let done = engine.wait(film, wait).await.unwrap();
    assert_eq!(done.status, ItemStatus::Completed, "{:?}", done.job_status);
    assert_eq!(streams(&tools, &done.output_file()), "audio video");
    let length = std::fs::metadata(done.output_file()).unwrap().len() as i64;
    assert_eq!((done.content_length, done.downloaded), (length, length));
    assert!(!work.join("data").join(film.to_string()).exists());

    let done = engine.wait(sound, wait).await.unwrap();
    assert_eq!(done.status, ItemStatus::Completed, "{:?}", done.job_status);
    assert_eq!(streams(&tools, &done.output_file()), "audio");

    let failed = engine.wait(nothing, wait).await.unwrap();
    assert_eq!(failed.status, ItemStatus::Error);
    let JobStatus::Canceled(e) = failed.job_status else { panic!("{:?}", failed.job_status) };
    assert!(e.to_string().contains("Unsupported URL"), "{e}");
}
