//! `RemovedDownloadsFromDiskTracker` (`trackDeletedFilesOnDisk`): when a download's file is
//! deleted (or renamed away) on disk, the download leaves the list. The folders of the
//! downloads are watched (`KfsDirectoryWatcher`; on Windows not those on removable drives, which
//! could not be ejected while watched); a delete schedules the matching download, and 500 ms
//! after the last such event each one whose file is still missing is removed, its file kept
//! (`RemovedBy(AutoRemoveOption)`). Turning it on first removes every download whose file is
//! missing, unfinished ones only when they have progress (`removeDownloadsThatFilesAreMissing`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use atlas_engine::{Engine, ItemStatus, Snapshot};
use notify::{EventKind, RecursiveMode, Watcher};

use crate::categories::CategoryManager;

/// `itemsToCheck.debounce(500.milliseconds)`.
const DEBOUNCE: Duration = Duration::from_millis(500);
/// How often the watched folders follow the download list (`downloadListFlow`).
const FOLDER_SYNC: Duration = Duration::from_secs(1);

struct Running {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

/// What a removal needs.
#[derive(Clone)]
pub struct Context {
    pub engine: Engine,
    pub categories: Arc<CategoryManager>,
    pub runtime: tokio::runtime::Handle,
}

/// `trackDeletedFilesOnDisk` at start and after a change: on, the missing files go and the
/// watching starts; off, it stops.
pub fn set_enabled(ctx: &Context, on: bool) {
    let mut running = RUNNING.lock().expect("tracker lock");
    if on {
        if running.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (ctx, stop) = (ctx.clone(), stop.clone());
            std::thread::Builder::new()
                .name("disk-tracker".into())
                .spawn(move || {
                    remove_downloads_that_files_are_missing(&ctx);
                    watch(&ctx, &stop);
                })
                .expect("disk tracker thread")
        };
        *running = Some(Running { stop, thread });
    } else if let Some(r) = running.take() {
        r.stop.store(true, Ordering::Relaxed);
        let _ = r.thread.join();
    }
}

/// The file a download is known by (`IDownloadItemState.getFullPath`).
fn file_of(s: &Snapshot) -> PathBuf {
    s.output_file()
}

/// Whether a download's bytes are on disk. Kotlin looks at the output file only, but an
/// unfinished download keeps them in its `.part` file (incomplete extension on) or, for HLS,
/// in its segment folder until it finishes: those count too, else turning the setting on
/// removed every such paused download.
fn has_file(ctx: &Context, s: &Snapshot) -> bool {
    file_of(s).exists() || (s.status != ItemStatus::Completed && ctx.engine.has_partial_data(s.id))
}

/// `isDownloadMissingFileOrHaveNotProgress`: a finished download without its file, or an
/// unfinished one with progress and without its file (one not started has no file yet).
fn is_missing(ctx: &Context, s: &Snapshot) -> bool {
    let counts = s.status == ItemStatus::Completed || s.downloaded > 0;
    counts && !has_file(ctx, s)
}

/// `removeDownloadsThatFilesAreMissing`.
fn remove_downloads_that_files_are_missing(ctx: &Context) {
    let ids: Vec<u64> = ctx
        .engine
        .list()
        .iter()
        .filter(|s| is_missing(ctx, s))
        .map(|s| s.id)
        .collect();
    check_and_remove(ctx, &ids);
}

/// `checkAndRemoveThisItems`: each download whose file is (still) missing is removed, its
/// file left alone, and leaves its category (`DownloadSystem.removeDownload`).
fn check_and_remove(ctx: &Context, ids: &[u64]) {
    for &id in ids {
        let Some(s) = ctx.engine.snapshot(id) else {
            continue;
        };
        if has_file(ctx, &s) {
            continue;
        }
        ctx.runtime.block_on(ctx.engine.remove(id, false));
        ctx.categories.remove_items(&[id as i64]);
    }
}

/// `FileUtils.isRemovableStorage` on Windows: the drive of the path is removable.
#[cfg(windows)]
fn is_removable(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_REMOVABLE: u32 = 2;
    let Some(root) = std::path::absolute(path)
        .ok()
        .and_then(|p| p.ancestors().last().map(Path::to_path_buf))
    else {
        return false;
    };
    let wide: Vec<u16> = root
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that lives through the call.
    unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_REMOVABLE }
}

#[cfg(not(windows))]
fn is_removable(_path: &Path) -> bool {
    false
}

/// A path the event says is gone: deleted, or renamed away (Kfs reports a rename as a delete
/// of the old name and a create of the new one).
fn gone_paths(event: notify::Event) -> Vec<PathBuf> {
    use notify::event::{ModifyKind, RenameMode};
    match event.kind {
        EventKind::Remove(_) => event.paths,
        EventKind::Modify(ModifyKind::Name(RenameMode::From | RenameMode::Any)) => event.paths,
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            event.paths.into_iter().take(1).collect()
        }
        _ => Vec::new(),
    }
}

/// The watch loop: the folders follow the list, a gone path schedules its download, and the
/// scheduled ones are checked once no new one came for 500 ms.
fn watch(ctx: &Context, stop: &AtomicBool) {
    let (tx, rx) = mpsc::channel();
    let Ok(mut watcher) = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
        if let Ok(e) = e {
            let _ = tx.send(e);
        }
    }) else {
        return;
    };
    let mut watched: HashSet<PathBuf> = HashSet::new();
    let mut next_sync = Instant::now();
    let mut to_check: HashSet<u64> = HashSet::new();
    let mut last_scheduled = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if Instant::now() >= next_sync {
            let folders: HashSet<PathBuf> =
                ctx.engine.list().into_iter().map(|s| s.folder).collect();
            for gone in watched.difference(&folders) {
                let _ = watcher.unwatch(gone);
            }
            watched.retain(|f| folders.contains(f));
            for added in folders.difference(&watched.clone()) {
                // A folder that does not exist yet is tried again at the next sync.
                if !is_removable(added) && watcher.watch(added, RecursiveMode::NonRecursive).is_ok()
                {
                    watched.insert(added.clone());
                }
            }
            next_sync = Instant::now() + FOLDER_SYNC;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(event) => {
                let gone = gone_paths(event);
                if !gone.is_empty() {
                    // `getDownloadItemByPath`: the download whose file is that path.
                    let by_path: HashMap<PathBuf, u64> = ctx
                        .engine
                        .list()
                        .iter()
                        .map(|s| (file_of(s), s.id))
                        .collect();
                    for p in gone {
                        if let Some(&id) = by_path.get(&p) {
                            to_check.insert(id);
                            last_scheduled = Instant::now();
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if !to_check.is_empty() && last_scheduled.elapsed() >= DEBOUNCE {
            let ids: Vec<u64> = to_check.drain().collect();
            check_and_remove(ctx, &ids);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};

    fn event(kind: EventKind, paths: &[&str]) -> notify::Event {
        notify::Event {
            kind,
            paths: paths.iter().map(PathBuf::from).collect(),
            attrs: Default::default(),
        }
    }

    #[test]
    fn deletes_and_renames_away_count() {
        let gone = |e| gone_paths(e);
        assert_eq!(
            gone(event(EventKind::Remove(RemoveKind::File), &["a"])),
            vec![PathBuf::from("a")]
        );
        assert_eq!(
            gone(event(
                EventKind::Modify(ModifyKind::Name(RenameMode::From)),
                &["a"]
            )),
            vec![PathBuf::from("a")]
        );
        assert_eq!(
            gone(event(
                EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
                &["a", "b"]
            )),
            vec![PathBuf::from("a")]
        );
        assert!(gone(event(EventKind::Create(CreateKind::File), &["a"])).is_empty());
        assert!(
            gone(event(
                EventKind::Modify(ModifyKind::Name(RenameMode::To)),
                &["b"]
            ))
            .is_empty()
        );
    }

    /// A server that answers every request with the same small file (no ranges).
    fn serve(body: &'static [u8]) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(body);
            }
        });
        format!("http://127.0.0.1:{port}/file.bin")
    }

    /// A server that sends the first 64 KiB of a 1 MiB file, then nothing more.
    fn serve_stalling() -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    let _ = s.read(&mut buf);
                    let head = "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 1048576\r\n\r\n";
                    let _ = s.write_all(head.as_bytes());
                    let _ = s.write_all(&[7u8; 65536]);
                    let _ = s.flush();
                    std::thread::sleep(Duration::from_secs(30));
                });
            }
        });
        format!("http://127.0.0.1:{port}/big.bin")
    }

    /// Two finished downloads: the one whose file is gone before the tracker starts leaves at
    /// once, the other when its file is deleted while watched; turned off, nothing leaves.
    #[test]
    fn removes_downloads_whose_files_are_deleted() {
        let work = std::env::temp_dir().join(format!("atlas-disk-tracker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        let out = work.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        // `Engine::start` spawns on the current runtime.
        let _inside = rt.enter();
        let engine = Engine::new(atlas_engine::Settings::new(work.join("data")));
        let url = serve(b"hello tracker");
        let finished = |name: &str| {
            let id = engine
                .add(atlas_engine::NewDownload {
                    kind: atlas_engine::Kind::Http,
                    credentials: atlas_engine::Credentials::new(url.clone()),
                    folder: out.clone(),
                    name: Some(name.into()),
                })
                .unwrap();
            engine.start(id);
            let s = rt
                .block_on(engine.wait(id, Duration::from_secs(20)))
                .unwrap();
            assert_eq!(s.status, ItemStatus::Completed, "{:?}", s.job_status);
            id
        };
        let (early, late, kept) = (
            finished("early.bin"),
            finished("late.bin"),
            finished("kept.bin"),
        );
        let ctx = Context {
            engine: engine.clone(),
            categories: CategoryManager::boot(&work.join("db"), &out, Vec::new()),
            runtime: rt.handle().clone(),
        };
        let gone_within = |engine: &Engine, id: u64, secs: u64| {
            let until = Instant::now() + Duration::from_secs(secs);
            while Instant::now() < until {
                if engine.snapshot(id).is_none() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };
        std::fs::remove_file(out.join("early.bin")).unwrap();
        set_enabled(&ctx, true);
        assert!(gone_within(&ctx.engine, early, 5), "missing at start");
        // The folder is watched within a second.
        std::thread::sleep(FOLDER_SYNC + Duration::from_millis(300));
        std::fs::remove_file(out.join("late.bin")).unwrap();
        assert!(gone_within(&ctx.engine, late, 5), "deleted while watched");
        set_enabled(&ctx, false);
        std::fs::remove_file(out.join("kept.bin")).unwrap();
        assert!(!gone_within(&ctx.engine, kept, 2), "removed while off");

        // A paused download with its bytes in the `.part` file stays (Kotlin removed it).
        let mut settings = atlas_engine::Settings::new(work.join("data2"));
        settings.append_extension_to_incomplete_downloads = true;
        let engine = Engine::new(settings);
        let paused = engine
            .add(atlas_engine::NewDownload {
                kind: atlas_engine::Kind::Http,
                credentials: atlas_engine::Credentials::new(serve_stalling()),
                folder: out.clone(),
                name: Some("big.bin".into()),
            })
            .unwrap();
        engine.start(paused);
        let until = Instant::now() + Duration::from_secs(10);
        while engine
            .snapshot(paused)
            .is_some_and(|s| s.downloaded < 65536)
            && Instant::now() < until
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        rt.block_on(engine.pause(paused));
        let s = engine.snapshot(paused).unwrap();
        assert!(s.downloaded > 0 && s.status != ItemStatus::Completed);
        assert!(!s.output_file().exists());
        assert!(engine.has_partial_data(paused));
        let ctx = Context {
            engine: engine.clone(),
            ..ctx
        };
        set_enabled(&ctx, true);
        let gone = gone_within(&engine, paused, 2);
        set_enabled(&ctx, false);
        assert!(!gone, "a paused download with a .part file was removed");
        drop(_inside);
        drop(rt);
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn fixed_drive_is_not_removable() {
        assert!(!is_removable(&std::env::temp_dir()));
    }
}
