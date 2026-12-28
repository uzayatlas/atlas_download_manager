//! `UpdateManager`, `GithubUpdateChecker`, `DesktopDirectLinkUpdateApplier` and
//! `UpdateComponent`: "Check for Update" reads the latest release of the Atlas repository on
//! GitHub, shows its notes in a window, downloads the file for this computer with the engine
//! and installs it.
//!
//! Better than Kotlin: the file must have the SHA-256 GitHub gives for it (Kotlin passes
//! `hash = null`), read over a connection whose certificate is always checked. An archive is
//! put in place by the app itself: the old files are renamed aside and come back when a copy
//! fails. The next start deletes them (`remove_old_files`).

use std::cell::{Cell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use atlas_engine::manual::ManualQueue;
use atlas_engine::{Credentials, DownloadError, Engine, Event, ItemStatus, Kind, NewDownload};
use semver::Version;
use serde::Deserialize;
use slint::{ComponentHandle, ModelRc, StyledText, VecModel};

use crate::notifications::Kind as Notice;
use crate::paths::Paths;
use crate::ui::{ChangeLine, UpdateWindow};

/// `GithubApi.getLatestReleases` with `PROJECT_GITHUB_OWNER` and `PROJECT_GITHUB_REPO`.
const LATEST_RELEASE: &str =
    "https://api.github.com/repos/uzayatlas/atlas_download_manager/releases/latest";
/// `AppInfo.name`: the folder with the app in a release archive.
const APP_FOLDER: &str = "AtlasDownloadManager";
const TAG: &str = "Updater";
/// `clearMessageAfter(3000)`.
const SHOWN_FOR: Duration = Duration::from_secs(3);
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// Added to the name of a replaced file until the next start.
const OLD: &str = ".atlas-old";
/// The new app gets this and the process id of the old one, and waits for its end.
const WAIT_FOR: &str = "--wait-for";

thread_local! {
    static CHECKING: Cell<bool> = const { Cell::new(false) };
    static UPDATING: Cell<bool> = const { Cell::new(false) };
    /// `AppVersionTracker.isUpgraded`, until the home window has told it.
    static UPGRADED: Cell<bool> = const { Cell::new(false) };
    static NOTICE: Cell<Option<u64>> = const { Cell::new(None) };
    static OPEN: RefCell<Option<UpdateWindow>> = const { RefCell::new(None) };
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    /// `sha256:<hex>`, computed by GitHub at the upload.
    digest: Option<String>,
}

/// `UpdateSource.DirectDownloadLink`.
#[derive(Debug, Clone, PartialEq)]
struct Package {
    name: String,
    link: String,
    sha256: Option<String>,
}

/// `UpdateInfo`.
#[derive(Debug, Clone, PartialEq)]
struct Update {
    version: Version,
    change_log: String,
    packages: Vec<Package>,
}

/// `Arch.fromString`, by the names of `std::env::consts::ARCH`.
fn arch(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "amd64" | "x64" | "x86_64" => "x86_64",
        "arm64" | "aarch64" => "aarch64",
        "x86" | "i686" => "x86",
        "armv8l" | "armv7l" | "arm" => "arm",
        _ => return None,
    })
}

/// `ArtifactUtil.getArtifactInfo`: the version of `App_1.2.3_windows_x64.zip` when the file is
/// for `this_arch` of Windows. An unknown architecture is another computer's file (Kotlin's
/// `firstNotNullOf` fails the whole check on it).
fn artifact_version(name: &str, this_arch: &str) -> Option<Version> {
    let mut parts = name.rsplitn(4, '_');
    let (file_arch, extension) = parts.next()?.split_once('.')?;
    let platform = parts.next()?;
    let version = Version::parse(parts.next()?).ok()?;
    parts.next().filter(|app| !app.is_empty())?;
    let fits = platform.eq_ignore_ascii_case("windows")
        && matches!(extension, "zip" | "exe")
        && version.pre.is_empty()
        && version.build.is_empty()
        && (file_arch.eq_ignore_ascii_case("universal") || arch(file_arch) == Some(this_arch));
    fits.then_some(version)
}

fn sha256_of(digest: &str) -> Option<String> {
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_lowercase())
}

/// `getLatestVersionsForThisDevice`: the version is the one of the first fitting file.
fn read_release(json: &str, this_arch: &str) -> Result<Update, String> {
    let release: Release = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut version = None;
    let mut packages = Vec::new();
    for asset in release.assets {
        let Some(v) = artifact_version(&asset.name, this_arch) else {
            continue;
        };
        // Files of another version in the same release are not this update's.
        if *version.get_or_insert_with(|| v.clone()) != v {
            continue;
        }
        packages.push(Package {
            sha256: asset.digest.as_deref().and_then(sha256_of),
            name: asset.name,
            link: asset.browser_download_url,
        });
    }
    let Some(version) = version else {
        return Err(format!(
            "There is no release for this platform ({})",
            release.tag_name
        ));
    };
    Ok(Update {
        version,
        change_log: release.body.unwrap_or_default(),
        packages,
    })
}

/// `UpdateChecker.check`: the update, when it is newer than `current`.
fn newer(update: Update, current: &Version) -> Option<Update> {
    (update.version > *current).then_some(update)
}

/// `getBestDownloadSource`: the installer for an app it installed, else the archive.
fn best_package(update: &Update, installed: bool) -> Option<&Package> {
    let of = |extension: &str| update.packages.iter().find(|p| p.name.ends_with(extension));
    installed
        .then(|| of(".exe"))
        .flatten()
        .or_else(|| of(".zip"))
}

fn current_version() -> Version {
    Version::parse(crate::about::version()).unwrap_or_else(|_| Version::new(0, 0, 0))
}

fn message(e: DownloadError) -> String {
    crate::errors::check_error_title(&Err(e))
        .unwrap_or_default()
        .to_string()
}

async fn look(engine: &Engine) -> Result<Option<Update>, String> {
    let json = tokio::time::timeout(CHECK_TIMEOUT, engine.verified_text(LATEST_RELEASE))
        .await
        .unwrap_or_else(|_| Err(DownloadError::Network("timed out".into())))
        .map_err(message)?;
    let update = read_release(&json, std::env::consts::ARCH)?;
    Ok(newer(update, &current_version()))
}

/// `AppInfo.installationFolder`.
fn install_folder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_path_buf())
}

/// `updateSupported`: the app may write to its folder.
pub fn supported() -> bool {
    install_folder()
        .and_then(|f| std::fs::metadata(f).ok())
        .is_some_and(|m| !m.permissions().readonly())
}

/// `RenderUpdateNotifications`: one notification without a sound, replaced by the next.
fn notice(text: &str, kind: Notice, shown_for: Option<Duration>) {
    clear_notice();
    let seq = crate::notifications::add(TAG, crate::tr::t("update_updater"), text, kind);
    NOTICE.set(Some(seq));
    if let Some(time) = shown_for {
        slint::Timer::single_shot(time, move || crate::notifications::remove(seq));
    }
}

fn clear_notice() {
    if let Some(seq) = NOTICE.take() {
        crate::notifications::remove(seq);
    }
}

/// `requestCheckForUpdate`.
pub fn check() {
    let Some(shared) = crate::add::shared() else {
        return;
    };
    if CHECKING.replace(true) {
        return;
    }
    notice(
        crate::tr::t("update_checking_for_update"),
        Notice::Loading,
        None,
    );
    let engine = shared.engine.clone();
    shared.runtime.spawn(async move {
        let found = look(&engine).await;
        let _ = slint::invoke_from_event_loop(move || {
            CHECKING.set(false);
            checked(found);
        });
    });
}

/// `RenderUpdateNotifications` of the check's result.
fn checked(found: Result<Option<Update>, String>) {
    match found {
        Ok(Some(update)) => {
            clear_notice();
            open(update);
        }
        Ok(None) => notice(
            crate::tr::t("update_no_update"),
            Notice::Info,
            Some(SHOWN_FOR),
        ),
        Err(e) => notice(
            &format!("{}\n{e}", crate::tr::t("update_check_error")),
            Notice::Error,
            Some(SHOWN_FOR),
        ),
    }
}

/// `ShowUpdaterDialog`.
fn open(update: Update) {
    close();
    let Ok(w) = UpdateWindow::new() else {
        return;
    };
    crate::ui::translate(&w);
    w.set_version(update.version.to_string().into());
    w.set_changes(ModelRc::from(std::rc::Rc::new(VecModel::from(
        change_lines(&update.change_log),
    ))));
    w.on_dismiss(close);
    w.on_open_link(|url| {
        crate::shell::open_url(&url);
    });
    w.on_drag({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                crate::add::drag(w.window());
            }
        }
    });
    w.on_minimize({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                w.window().set_minimized(true);
            }
        }
    });
    w.on_maximize({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                w.window().set_maximized(!w.window().is_maximized());
            }
        }
    });
    w.on_update(move || {
        close();
        perform(update.clone());
    });
    if w.show().is_ok() {
        crate::add::center(&w, 500.0, 400.0);
        OPEN.with(|o| *o.borrow_mut() = Some(w));
    }
}

fn close() {
    if let Some(w) = OPEN.with(|o| o.borrow_mut().take()) {
        let _ = w.hide();
    }
}

/// `RenderChangeLog`: the release notes as lines of styled text. Slint's markdown has no
/// headings, tables, images or HTML: a heading becomes a bold line of its size, and what Slint
/// cannot read shows as it is written.
fn change_lines(notes: &str) -> Vec<ChangeLine> {
    let mut lines = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut code = false;
    let line = |size: f32, text: StyledText| ChangeLine { size, text };
    let end_paragraph = |paragraph: &mut Vec<String>, lines: &mut Vec<ChangeLine>| {
        if paragraph.is_empty() {
            return;
        }
        match StyledText::from_markdown(&paragraph.join("\n")) {
            Ok(text) => lines.push(line(12.0, text)),
            Err(_) => lines.extend(paragraph.iter().map(|l| {
                let text = StyledText::from_markdown(l.trim_start())
                    .unwrap_or_else(|_| StyledText::from_plain_text(l));
                line(12.0, text)
            })),
        }
        paragraph.clear();
    };
    for l in notes.lines() {
        let trimmed = l.trim();
        if trimmed.starts_with("```") {
            end_paragraph(&mut paragraph, &mut lines);
            code = !code;
        } else if code {
            lines.push(line(12.0, StyledText::from_plain_text(l)));
        } else if trimmed.is_empty()
            || (trimmed.starts_with("<!--") && trimmed.ends_with("-->"))
            || (trimmed.len() >= 3 && trimmed.bytes().all(|b| b == b'-' || b == b'='))
        {
            end_paragraph(&mut paragraph, &mut lines);
        } else if let Some((size, text)) = heading(trimmed) {
            end_paragraph(&mut paragraph, &mut lines);
            let text = with_links(&text.replace("**", ""));
            lines.push(line(
                size,
                StyledText::from_markdown(&format!("**{text}**"))
                    .unwrap_or_else(|_| StyledText::from_plain_text(&text)),
            ));
        } else {
            paragraph.push(with_links(l));
        }
    }
    end_paragraph(&mut paragraph, &mut lines);
    lines
}

/// `# ` to `###### ` with the sizes of `myMarkdownTypography`.
fn heading(line: &str) -> Option<(f32, &str)> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    let text = line[level..].strip_prefix(' ')?.trim();
    let size = *[17.6, 16.0, 14.0, 12.0, 10.0, 8.0].get(level.checked_sub(1)?)?;
    (!text.is_empty()).then_some((size, text))
}

/// Bare links as `<https://...>`, the only form Slint's markdown makes links of (GitHub's
/// generated notes are full of them).
fn with_links(line: &str) -> String {
    line.split_inclusive(char::is_whitespace)
        .map(|word| {
            let text = word.trim_end();
            let link = text.trim_end_matches(['.', ',', ';', ':', ')']);
            if link.starts_with("https://") || link.starts_with("http://") {
                format!("<{link}>{}", &word[link.len()..])
            } else {
                word.to_string()
            }
        })
        .collect()
}

/// `performUpdate`: downloads, verifies and installs, then the app ends for the new one. A
/// download the user stops ends it without a word.
fn perform(update: Update) {
    let (Some(shared), Some(install)) = (crate::add::shared(), install_folder()) else {
        return;
    };
    if UPDATING.replace(true) {
        return;
    }
    let paths = paths_of(&shared.config_dir);
    let (engine, manual) = (shared.engine.clone(), shared.manual.clone());
    shared.runtime.spawn(async move {
        let result = apply(&engine, &manual, &update, &paths, &install).await;
        let _ = slint::invoke_from_event_loop(move || {
            UPDATING.set(false);
            match result {
                Ok(true) => {
                    let _ = slint::quit_event_loop();
                }
                Ok(false) => {}
                Err(e) => crate::message_dialog::show_error(crate::tr::t("update_error"), &e),
            }
        });
    });
}

/// `applyUpdate`: true when the installer or the new app started.
async fn apply(
    engine: &Engine,
    manual: &Arc<ManualQueue>,
    update: &Update,
    paths: &Paths,
    install: &Path,
) -> Result<bool, String> {
    let installed = install.join("uninstall.exe").exists();
    let package = best_package(update, installed)
        .ok_or("Can't find proper download link for your platform! Please update it manually")?;
    let sha256 = package
        .sha256
        .clone()
        .ok_or_else(|| format!("{}: no SHA-256. Please update it manually", package.name))?;
    let Some((id, file)) = download(engine, manual, &paths.update_downloads(), package).await?
    else {
        return Ok(false);
    };
    let started = tokio::task::spawn_blocking({
        let (file, extracted, install) = (
            file.clone(),
            paths.update().join("extracted"),
            install.to_path_buf(),
        );
        move || {
            if !verified(&file, &sha256)? {
                return Ok(false);
            }
            if file.extension().is_some_and(|e| e == "exe") {
                run_installer(&file, &install)
            } else {
                install_archive(&file, &extracted, &install)
            }
            .map(|()| true)
            .map_err(|e| format!("can't start installation\n{e}"))
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    if !started {
        // Not the file of the release: the next try downloads it again.
        engine.remove(id, true).await;
        return Err(format!(
            "{}\nSHA-256: {}",
            package.name,
            crate::tr::t("not_matches")
        ));
    }
    Ok(true)
}

fn verified(file: &Path, sha256: &str) -> Result<bool, String> {
    crate::hash::file_hash("SHA-256", file, |_| ()).map(|hash| hash == sha256)
}

/// `UpdateDownloaderViaDownloadSystem.downloadUpdateFile`: a download of the list, in the
/// update folder; one of an earlier try goes on. `None` when the user stopped it.
async fn download(
    engine: &Engine,
    manual: &Arc<ManualQueue>,
    folder: &Path,
    package: &Package,
) -> Result<Option<(u64, PathBuf)>, String> {
    let mut events = engine.subscribe();
    let mut known = None;
    for s in engine.list() {
        if s.folder != folder || s.name != package.name {
            continue;
        }
        let missing = s.status == ItemStatus::Completed && !s.output_file().exists();
        if s.link == package.link && !missing {
            known = Some(s.id);
        } else {
            engine.remove(s.id, true).await;
        }
    }
    let id = match known {
        Some(id) => id,
        None => engine
            .add(NewDownload {
                kind: Kind::Http,
                credentials: Credentials::new(package.link.clone()),
                folder: folder.to_path_buf(),
                name: Some(package.name.clone()),
            })
            .map_err(|e| format!("{e:?}"))?,
    };
    if engine
        .snapshot(id)
        .is_some_and(|s| s.status != ItemStatus::Completed)
    {
        manual.resume(id);
        // `waitForDownloadToFinishOrCancel`.
        loop {
            match events.recv().await {
                Ok(Event::Completed(i) | Event::Canceled(i) | Event::Removed(i)) if i == id => {
                    break;
                }
                Ok(_) => {}
                // Events were missed: its own may be among them.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if engine.snapshot(id).is_none_or(|s| s.is_done()) {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(None),
            }
        }
    }
    let Some(s) = engine.snapshot(id) else {
        return Ok(None);
    };
    match s.status {
        ItemStatus::Completed => Ok(Some((id, s.output_file()))),
        ItemStatus::Error => Err(s.error.map(message).unwrap_or_default()),
        _ => Ok(None),
    }
}

/// `UpdateInstallerByWindowsExecutable`: the silent installer stops the app if it still runs,
/// replaces it in its folder and starts it. `/D` is the last argument and takes no quotes (NSIS).
fn run_installer(file: &Path, install: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    Command::new(file)
        .raw_arg(format!("/S /D={}", install.display()))
        .spawn()
        .map(drop)
}

/// `UpdateInstallerFromArchiveFile`, without its script.
fn install_archive(archive: &Path, extracted: &Path, install: &Path) -> io::Result<()> {
    extract(archive, extracted)?;
    let new = extracted.join(APP_FOLDER);
    let exe = std::env::current_exe()?;
    let exe = exe.file_name().unwrap_or_default();
    if !new.join(exe).is_file() {
        return Err(io::Error::other(
            "Can't find required files for this update please update it manually",
        ));
    }
    replace_files(&new, install)?;
    let _ = std::fs::remove_dir_all(extracted);
    Command::new(install.join(exe))
        .args([WAIT_FOR, &std::process::id().to_string()])
        .spawn()
        .map(drop)
}

/// The archive in an empty `folder`, by the `tar` of Windows, which reads zip files and
/// refuses paths that leave the folder.
fn extract(archive: &Path, folder: &Path) -> io::Result<()> {
    if folder.exists() {
        std::fs::remove_dir_all(folder)?;
    }
    std::fs::create_dir_all(folder)?;
    crate::extract::run_tar(archive, folder)
}

/// Puts what is in `new` into `install`. A replaced file (the running program too) is renamed
/// aside; when a step fails, all of them come back. Names with a dot in front stay as they
/// are: the data folder and `.portable` of a portable app.
fn replace_files(new: &Path, install: &Path) -> io::Result<()> {
    let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let mut step = |entry: io::Result<std::fs::DirEntry>| -> io::Result<()> {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            return Ok(());
        }
        let target = install.join(&name);
        let mut aside = None;
        if target.exists() {
            let mut old = target.clone().into_os_string();
            old.push(OLD);
            let old = PathBuf::from(old);
            remove_any(&old)?;
            std::fs::rename(&target, &old)?;
            aside = Some(old);
        }
        done.push((target.clone(), aside));
        copy_any(&entry.path(), &target)
    };
    let result = std::fs::read_dir(new)?.try_for_each(&mut step);
    if result.is_err() {
        for (target, aside) in done.iter().rev() {
            let _ = remove_any(target);
            if let Some(old) = aside {
                let _ = std::fs::rename(old, target);
            }
        }
    }
    result
}

fn remove_any(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else if path.exists() {
        std::fs::remove_file(path)
    } else {
        Ok(())
    }
}

fn copy_any(from: &Path, to: &Path) -> io::Result<()> {
    if !from.is_dir() {
        return std::fs::copy(from, to).map(drop);
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        copy_any(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

/// Deletes what `replace_files` renamed aside.
fn remove_old_files(install: &Path) {
    for entry in std::fs::read_dir(install).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().ends_with(OLD) {
            let _ = remove_any(&entry.path());
        }
    }
}

/// The start after an update: waits up to a minute for the end of the old app, whose data and
/// single instance lock the new one takes over. First thing in `main`.
pub fn wait_for_old_app(args: &[String]) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    let Some(pid) = args
        .iter()
        .position(|a| a == WAIT_FOR)
        .and_then(|i| args.get(i + 1)?.parse::<u32>().ok())
    else {
        return;
    };
    // SAFETY: the handle is checked and closed once.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            WaitForSingleObject(process, 60_000);
            CloseHandle(process);
        }
    }
}

fn paths_of(config_dir: &Path) -> Paths {
    Paths {
        data: config_dir.parent().unwrap_or(config_dir).to_path_buf(),
    }
}

/// `PreviousVersion.boot`: remembers this version in `system/.version`; true when an older one
/// ran before (`AppVersionTracker.isUpgraded`).
fn boot_version(system: &Path, current: &Version) -> bool {
    let file = system.join(".version");
    let previous = std::fs::read_to_string(&file)
        .ok()
        .and_then(|v| Version::parse(v.trim()).ok());
    if previous.as_ref() != Some(current) {
        let _ = std::fs::create_dir_all(system);
        let _ = std::fs::write(&file, current.to_string());
    }
    previous.is_some_and(|p| p < *current)
}

/// Before the first window.
pub fn boot(config_dir: &Path) {
    UPGRADED.set(boot_version(
        &paths_of(config_dir).system(),
        &current_version(),
    ));
}

/// `HomeComponent`'s first visit: after an update its files are deleted and the user is told,
/// a second after the home window opens.
pub fn home_opened() {
    if !UPGRADED.replace(false) {
        return;
    }
    slint::Timer::single_shot(Duration::from_secs(1), || {
        if let Some(shared) = crate::add::shared() {
            let folder = paths_of(&shared.config_dir).update_downloads();
            let engine = shared.engine.clone();
            shared
                .runtime
                .spawn(async move { clean(&engine, &folder).await });
        }
        crate::notifications::send(
            TAG,
            crate::tr::t("update_updater"),
            &crate::tr::tf(
                "update_app_updated_to_version_n",
                &[("version", crate::about::version())],
            ),
            Notice::Success,
        );
    });
}

/// `cleanDownloadedFiles`, and the replaced files of the old version.
async fn clean(engine: &Engine, folder: &Path) {
    for s in engine.list().into_iter().filter(|s| s.folder == folder) {
        engine.remove(s.id, true).await;
    }
    if let Some(install) = install_folder() {
        remove_old_files(&install);
    }
}

#[cfg(test)]
#[path = "updater_tests.rs"]
mod tests;
