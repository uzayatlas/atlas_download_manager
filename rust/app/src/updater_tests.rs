use super::*;
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn release(assets: &str) -> String {
    format!(r#"{{"tag_name":"v1.2.0","body":"notes","assets":[{assets}],"other":1}}"#)
}

fn asset(name: &str, digest: &str) -> String {
    format!(r#"{{"name":"{name}","browser_download_url":"https://h/{name}","digest":{digest}}}"#)
}

fn work_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("atlas-updater-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn release_files_for_this_computer() {
    let hash = "AB".repeat(32);
    let json = release(
        &[
            asset("AtlasDownloadManager_1.2.0_linux_x64.tar.gz", "null"),
            asset("AtlasDownloadManager_1.2.0_windows_arm64.zip", "null"),
            // Kotlin's check fails on an architecture it does not know.
            asset("AtlasDownloadManager_1.2.0_windows_riscv.zip", "null"),
            asset("AtlasDownloadManager_1.2.0_windows_x64.zip.md5", "null"),
            asset("notes.txt", "null"),
            asset(
                "AtlasDownloadManager_1.2.0_windows_x64.exe",
                &format!("\"sha256:{hash}\""),
            ),
            asset(
                "AtlasDownloadManager_1.2.0_windows_x64.zip",
                "\"sha256:12\"",
            ),
        ]
        .join(","),
    );
    let update = read_release(&json, "x86_64").unwrap();
    assert_eq!(update.version, Version::new(1, 2, 0));
    assert_eq!(update.change_log, "notes");
    let names: Vec<_> = update.packages.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "AtlasDownloadManager_1.2.0_windows_x64.exe",
            "AtlasDownloadManager_1.2.0_windows_x64.zip"
        ]
    );
    assert_eq!(update.packages[0].sha256, Some(hash.to_lowercase()));
    // Not a SHA-256: as if there were none.
    assert_eq!(update.packages[1].sha256, None);
    let picked = |installed| best_package(&update, installed).unwrap().name.clone();
    assert!(picked(true).ends_with(".exe"));
    assert!(picked(false).ends_with(".zip"));

    assert!(newer(update.clone(), &Version::new(1, 1, 9)).is_some());
    assert!(newer(update.clone(), &Version::new(1, 2, 0)).is_none());
    assert!(newer(update, &Version::new(1, 10, 0)).is_none());
    assert!(read_release(&release(""), "x86_64").is_err());
    assert!(read_release(r#"{"message":"Not Found"}"#, "x86_64").is_err());
}

#[test]
fn release_notes_as_lines() {
    let lines = change_lines(
        "<!-- generated -->\n## What's **new**\n* fix by @a in https://h/pull/1.\n* **bold** `code`\n\n---\n| a | b |\n|---|---|\n```\n# not a heading\n```\n#hashtag",
    );
    let sizes: Vec<f32> = lines.iter().map(|l| l.size).collect();
    assert_eq!(lines[0].size, 16.0);
    assert!(sizes[1..].iter().all(|s| *s == 12.0));
    assert_eq!(
        lines[0].text,
        StyledText::from_markdown("**What's new**").unwrap()
    );
    assert_eq!(
        lines[1].text,
        StyledText::from_markdown("* fix by @a in <https://h/pull/1>.\n* **bold** `code`").unwrap()
    );
    let plain = |t: &str| {
        lines
            .iter()
            .any(|l| l.text == StyledText::from_plain_text(t))
    };
    assert!(plain("# not a heading"));
    assert!(lines.len() >= 5);
    assert!(change_lines("").is_empty());
}

#[test]
fn files_are_replaced_or_all_come_back() {
    let dir = work_dir("replace");
    let (new, install) = (dir.join("new"), dir.join("install"));
    for d in [&new, &install] {
        std::fs::create_dir_all(d.join("lib")).unwrap();
    }
    std::fs::create_dir_all(new.join(".atlasdm")).unwrap();
    std::fs::create_dir_all(install.join(".atlasdm")).unwrap();
    std::fs::write(install.join(".atlasdm/data"), "user").unwrap();
    std::fs::write(new.join("app.exe"), "2").unwrap();
    std::fs::write(new.join("lib/a"), "2").unwrap();
    std::fs::write(install.join("app.exe"), "1").unwrap();
    std::fs::write(install.join("lib/gone"), "1").unwrap();
    let read = |p: &str| std::fs::read_to_string(install.join(p)).ok();

    // `lib` cannot be renamed while a file in it is open without sharing.
    use std::os::windows::fs::OpenOptionsExt;
    let open = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(install.join("lib/gone"))
        .unwrap();
    assert!(replace_files(&new, &install).is_err());
    drop(open);
    assert_eq!(read("app.exe").as_deref(), Some("1"));
    assert_eq!(read("lib/gone").as_deref(), Some("1"));
    assert!(!install.join("app.exe.atlas-old").exists());

    replace_files(&new, &install).unwrap();
    assert_eq!(read("app.exe").as_deref(), Some("2"));
    assert_eq!(read("lib/a").as_deref(), Some("2"));
    assert_eq!(read("lib/gone"), None);
    assert_eq!(read(".atlasdm/data").as_deref(), Some("user"));
    assert_eq!(read("app.exe.atlas-old").as_deref(), Some("1"));
    remove_old_files(&install);
    assert_eq!(std::fs::read_dir(&install).unwrap().count(), 3);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_running_program_can_be_replaced() {
    let dir = work_dir("running");
    let (new, install) = (dir.join("new"), dir.join("install"));
    std::fs::create_dir_all(&new).unwrap();
    std::fs::create_dir_all(&install).unwrap();
    std::fs::copy(r"C:\Windows\System32\ping.exe", install.join("app.exe")).unwrap();
    std::fs::write(new.join("app.exe"), "2").unwrap();
    let mut child = Command::new(install.join("app.exe"))
        .args(["-n", "30", "127.0.0.1"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let replaced = replace_files(&new, &install);
    let running = child.try_wait().unwrap().is_none();
    child.kill().unwrap();
    child.wait().unwrap();
    replaced.unwrap();
    assert!(running);
    assert_eq!(std::fs::read(install.join("app.exe")).unwrap(), b"2");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A real zip through the `tar` of Windows, a folder with spaces and other letters included.
#[test]
fn archive_is_extracted_into_an_empty_folder() {
    let dir = work_dir("zip ışık 漢");
    let source = dir.join("source");
    std::fs::create_dir_all(source.join(APP_FOLDER)).unwrap();
    std::fs::write(source.join(APP_FOLDER).join("app.exe"), "2").unwrap();
    let zip = dir.join("a.zip");
    let made = Command::new(r"C:\Windows\System32\tar.exe")
        .args(["-acf", "a.zip", "-C", "source"])
        .arg(APP_FOLDER)
        .current_dir(&dir)
        .status()
        .unwrap();
    assert!(made.success());
    assert!(std::fs::read(&zip).unwrap().starts_with(b"PK"));
    let out = dir.join("extracted");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("left"), "").unwrap();
    extract(&zip, &out).unwrap();
    assert!(!out.join("left").exists());
    assert!(out.join(APP_FOLDER).join("app.exe").is_file());
    // Without the program in it nothing of the installation is touched.
    let install = dir.join("install");
    std::fs::create_dir_all(&install).unwrap();
    assert!(install_archive(&zip, &out, &install).is_err());
    assert_eq!(std::fs::read_dir(&install).unwrap().count(), 0);
    std::fs::write(&zip, "not a zip").unwrap();
    assert!(extract(&zip, &out).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Download and check through the engine: a file with another SHA-256 is refused and deleted,
/// nothing is installed; a release without a SHA-256 is not even downloaded.
#[tokio::test(flavor = "multi_thread")]
async fn wrong_file_is_refused_and_deleted() {
    let dir = work_dir("download");
    let app = axum::Router::new().route("/{file}", axum::routing::get(|| async { "content" }));
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await });
    let engine = Engine::new(atlas_engine::Settings::new(dir.join("engine")));
    let manual = ManualQueue::boot(engine.clone(), 3);
    let paths = Paths {
        data: dir.join("data"),
    };
    let install = dir.join("install");
    std::fs::create_dir_all(&install).unwrap();
    let name = "AtlasDownloadManager_9.0.0_windows_x64.zip";
    let mut update = Update {
        version: Version::new(9, 0, 0),
        change_log: String::new(),
        packages: vec![Package {
            name: name.into(),
            link: format!("http://127.0.0.1:{port}/{name}"),
            sha256: None,
        }],
    };
    assert!(
        apply(&engine, &manual, &update, &paths, &install)
            .await
            .is_err()
    );
    assert!(engine.list().is_empty());

    update.packages[0].sha256 = Some("0".repeat(64));
    let error = apply(&engine, &manual, &update, &paths, &install)
        .await
        .unwrap_err();
    assert!(error.contains("SHA-256"), "{error}");
    assert!(engine.list().is_empty());
    assert!(!paths.update_downloads().join(name).exists());
    assert_eq!(std::fs::read_dir(&install).unwrap().count(), 0);

    // The right file: kept for a second try, which does not download it again.
    let folder = paths.update_downloads();
    let first = download(&engine, &manual, &folder, &update.packages[0])
        .await
        .unwrap()
        .unwrap();
    let hash = crate::hash::file_hash("SHA-256", &first.1, |_| ()).unwrap();
    assert!(verified(&first.1, &hash).unwrap());
    let again = download(&engine, &manual, &folder, &update.packages[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first, again);
    clean(&engine, &folder).await;
    assert!(engine.list().is_empty() && !first.1.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn upgrade_is_told_once() {
    let dir = work_dir("version");
    let system = dir.join("system");
    assert!(!boot_version(&system, &Version::new(1, 0, 0)));
    assert!(boot_version(&system, &Version::new(1, 1, 0)));
    assert!(!boot_version(&system, &Version::new(1, 1, 0)));
    assert!(!boot_version(&system, &Version::new(1, 0, 0)));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn update_window_shows_and_closes() {
    i_slint_backend_testing::init_no_event_loop();
    let update = Update {
        version: Version::new(1, 2, 0),
        change_log: "# New\ntext".into(),
        packages: Vec::new(),
    };
    checked(Ok(Some(update)));
    let w = OPEN
        .with(|o| o.borrow().as_ref().map(|w| w.clone_strong()))
        .unwrap();
    assert_eq!(w.get_version(), "1.2.0");
    assert_eq!(slint::Model::row_count(&w.get_changes()), 2);
    w.invoke_dismiss();
    assert!(OPEN.with(|o| o.borrow().is_none()));
    // The check's notifications replace each other.
    notice("a", Notice::Loading, None);
    checked(Ok(None));
    assert!(NOTICE.get().is_some());
    clear_notice();
    assert!(NOTICE.get().is_none());
}

#[test]
fn waiting_without_an_old_app_ends_at_once() {
    wait_for_old_app(&["--background".into()]);
    wait_for_old_app(&[WAIT_FOR.into()]);
    wait_for_old_app(&[WAIT_FOR.into(), "0".into()]);
}
