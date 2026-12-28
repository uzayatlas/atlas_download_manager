//! HTTP basic authentication (`Credentials.basic` in `OkHttpHttpDownloaderClient`): sent when
//! the download has a user name and a password, and kept in the database.

use std::path::PathBuf;
use std::time::Duration;

use atlas_engine::{Credentials, Engine, ItemStatus, Kind, NewDownload, Settings};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;

const BODY: &[u8] = b"secret content";

async fn guarded(headers: HeaderMap) -> axum::response::Response {
    let ok = headers
        .get(header::AUTHORIZATION)
        .is_some_and(|v| v == "Basic dXNlcjpwYXNz"); // user:pass
    if ok {
        ([(header::CONTENT_TYPE, "application/octet-stream")], BODY).into_response()
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn basic_auth_is_sent_and_kept() {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/auth-work");
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    let out = work.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let router = axum::Router::new().route("/f.bin", axum::routing::get(guarded));
    tokio::spawn(async move { axum::serve(listener, router).await });

    let mut settings = Settings::new(work.join("data"));
    settings.db_dir = Some(work.join("db"));
    settings.job_retry_delay = Duration::from_millis(50);
    let engine = Engine::new(settings);
    let add = |name: &str, user: Option<&str>, pass: Option<&str>| {
        let mut c = Credentials::new(format!("{base}/f.bin"));
        c.username = user.map(str::to_string);
        c.password = pass.map(str::to_string);
        // A header of the download's own is replaced by the credentials.
        c.headers
            .insert("Authorization".into(), "Basic d3Jvbmc6d3Jvbmc=".into());
        engine
            .add(NewDownload {
                kind: Kind::Http,
                credentials: c,
                folder: out.clone(),
                name: Some(name.into()),
            })
            .unwrap()
    };
    let with = add("with.bin", Some("user"), Some("pass"));
    let blank = add("blank.bin", Some("user"), Some(" "));
    for id in [with, blank] {
        engine.start(id);
    }
    let done = engine.wait(with, Duration::from_secs(30)).await.unwrap();
    assert_eq!(done.status, ItemStatus::Completed, "{:?}", done.job_status);
    assert_eq!(std::fs::read(done.output_file()).unwrap(), BODY);
    // A blank password sends nothing: the download's own (wrong) header stays, 401.
    let refused = engine.wait(blank, Duration::from_secs(30)).await.unwrap();
    assert_eq!(refused.status, ItemStatus::Error);

    let item = std::fs::read_to_string(work.join(format!("db/downloadlist/{with}.json"))).unwrap();
    assert!(item.contains("\"username\": \"user\""), "{item}");
    assert!(item.contains("\"password\": \"pass\""), "{item}");
}
