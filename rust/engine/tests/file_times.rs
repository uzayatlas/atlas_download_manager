//! `useServerLastModifiedTime` (`HttpDownloadJob.serverLastModified`, `updateLastModified`) and
//! `useSparseFileAllocation` (`EmptyFileCreator`): a ranged download from a server that sends
//! `Last-Modified`, with each setting on and off.

use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use atlas_engine::{Credentials, Engine, ItemStatus, Kind, NewDownload, Settings};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;

/// `Wed, 21 Oct 2015 07:28:00 GMT`.
const SERVER_TIME_MS: u64 = 1_445_412_480_000;

fn body() -> Vec<u8> {
    (0..300_000u32).map(|i| (i % 251) as u8).collect()
}

/// A file with ranges (`bytes=a-` and `bytes=a-b`) and a `Last-Modified` time.
async fn ranged(headers: HeaderMap) -> axum::response::Response {
    let body = body();
    let len = body.len();
    let common = [
        (
            header::LAST_MODIFIED,
            "Wed, 21 Oct 2015 07:28:00 GMT".to_string(),
        ),
        (header::ACCEPT_RANGES, "bytes".to_string()),
        (header::CONTENT_TYPE, "application/octet-stream".to_string()),
    ];
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.split_once('-'))
        .map(|(a, b)| {
            let from: usize = a.parse().unwrap_or(0);
            let to: usize = b.parse().unwrap_or(len - 1).min(len - 1);
            (from, to)
        });
    match range {
        Some((from, to)) => (
            StatusCode::PARTIAL_CONTENT,
            common,
            [(header::CONTENT_RANGE, format!("bytes {from}-{to}/{len}"))],
            body[from..=to].to_vec(),
        )
            .into_response(),
        None => (common, body).into_response(),
    }
}

async fn download(name: &str, setup: impl FnOnce(&mut Settings)) -> PathBuf {
    let work = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("target/file-times-{name}"));
    if work.exists() {
        std::fs::remove_dir_all(&work).unwrap();
    }
    let out = work.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let router = axum::Router::new().route("/f.bin", axum::routing::get(ranged));
    tokio::spawn(async move { axum::serve(listener, router).await });

    let mut settings = Settings::new(work.join("data"));
    settings.thread_count = 3;
    settings.min_part_size = 64 * 1024;
    setup(&mut settings);
    let engine = Engine::new(settings);
    let id = engine
        .add(NewDownload {
            kind: Kind::Http,
            credentials: Credentials::new(format!("{base}/f.bin")),
            folder: out.clone(),
            name: Some("f.bin".into()),
        })
        .unwrap();
    engine.start(id);
    let done = engine.wait(id, Duration::from_secs(30)).await.unwrap();
    assert_eq!(done.status, ItemStatus::Completed, "{:?}", done.job_status);
    let file = done.output_file();
    assert_eq!(std::fs::read(&file).unwrap(), body());
    file
}

fn modified_ms(file: &PathBuf) -> u64 {
    std::fs::metadata(file)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_time_on_the_finished_file() {
    let file = download("server-time", |s| s.use_server_last_modified_time = true).await;
    assert_eq!(modified_ms(&file), SERVER_TIME_MS);
    // With the incomplete extension the moved file takes it too (Kotlin set it on the `.part`
    // file it had moved away).
    let file = download("server-time-part", |s| {
        s.use_server_last_modified_time = true;
        s.append_extension_to_incomplete_downloads = true;
    })
    .await;
    assert_eq!(modified_ms(&file), SERVER_TIME_MS);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_time_by_default() {
    let file = download("download-time", |_| {}).await;
    assert!(modified_ms(&file) > SERVER_TIME_MS + 365 * 86_400_000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn zeros_instead_of_a_sparse_file() {
    // The parts overwrite the zeros: the same file as with a sparse one.
    download("zeros", |s| s.use_sparse_file_allocation = false).await;
    let file = download("sparse", |_| {}).await;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x200;
        let sparse = |f: &PathBuf| {
            std::fs::metadata(f).unwrap().file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE != 0
        };
        let zeros = file
            .parent()
            .unwrap()
            .join("../../file-times-zeros/out/f.bin");
        assert!(!sparse(&zeros));
        if file_system(&file).as_deref() == Some("NTFS") {
            assert!(sparse(&file), "the file should be sparse on NTFS");
        }
    }
    let _ = file;
}

/// The file system name of the drive of a path (`GetVolumeInformationW` of its root).
#[cfg(windows)]
fn file_system(path: &std::path::Path) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    let root = format!("{}\\", &path.to_string_lossy()[..2]);
    let root: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    let mut name = [0u16; 64];
    // SAFETY: `root` is NUL-terminated, the null pointers are optional outputs, `name` has
    // the length passed.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    (ok != 0).then(|| String::from_utf16_lossy(&name[..len]))
}
