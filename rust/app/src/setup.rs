//! The window of the installer and the uninstaller. The installer (`package/installer`) unpacks
//! this program to a temporary folder and runs it as `--setup <installer> <bytes>`; the window asks
//! for the folder and runs the same installer silently, which does the work. The uninstaller runs a
//! copy of the installed program as `--setup-remove <folder>` the same way.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::ComponentHandle;

use crate::ui::{SetupPage, SetupWindow};

/// The folder of the app in a folder the user picks, and the name of its program. The installer
/// clears its own files from the folder first, so it always gets one of its own.
const NAME: &str = "AtlasDownloadManager";
/// `REG_APP_KEY` of the installer script.
const APP_KEY: &str = r"Software\AtlasDownloadManager";

/// Runs the window when the arguments ask for it.
pub fn run(args: &[String]) -> bool {
    let shown = match args {
        [mode, installer, bytes] if mode == "--setup" => {
            install(Path::new(installer), bytes.parse().unwrap_or(0))
        }
        [mode, folder] if mode == "--setup-remove" => remove(Path::new(folder)),
        _ => return false,
    };
    if let Err(e) = shown {
        eprintln!("the setup window could not open: {e}");
        // The installer script shows a plain message for this code.
        std::process::exit(9);
    }
    true
}

/// The folder the app goes in for a folder the user chose: the chosen one when it has the app's
/// name, else the app's folder in it.
fn app_folder(chosen: &str) -> PathBuf {
    let chosen = Path::new(chosen.trim());
    let own = chosen
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(NAME));
    if own {
        chosen.to_owned()
    } else {
        chosen.join(NAME)
    }
}

/// Only a full path on a drive that exists: the installer takes nothing else.
fn usable(chosen: &str) -> bool {
    let path = Path::new(chosen.trim());
    path.is_absolute() && !chosen.contains('"') && crate::add::can_use_as_folder(path)
}

/// Where an earlier installation is.
fn installed() -> Option<PathBuf> {
    let folder = PathBuf::from(crate::shell::registry_text(APP_KEY, "InstallPath")?);
    folder.join("uninstall.exe").is_file().then_some(folder)
}

fn suggested() -> PathBuf {
    installed().unwrap_or_else(|| {
        std::env::var_os("LOCALAPPDATA")
            .map_or_else(crate::paths::home, PathBuf::from)
            .join(NAME)
    })
}

/// The arguments of the silent installer. `/D` is the last one and takes no quotes (NSIS).
fn install_arguments(folder: &Path, desktop: bool, start_menu: bool) -> String {
    format!(
        "/S /SETUP{}{} /D={}",
        if desktop { "" } else { " /NODESKTOP" },
        if start_menu { "" } else { " /NOSTARTMENU" },
        folder.display()
    )
}

fn folder_size(folder: &Path) -> u64 {
    std::fs::read_dir(folder).map_or(0, |files| {
        files
            .flatten()
            .map(|f| match f.metadata() {
                Ok(m) if m.is_dir() => folder_size(&f.path()),
                Ok(m) => m.len(),
                Err(_) => 0,
            })
            .sum()
    })
}

/// Free space of the drive of a folder that may not exist yet.
fn free_space(folder: &Path) -> Option<u64> {
    let existing = folder.ancestors().find(|p| p.exists())?;
    u64::try_from(atlas_engine::free_space(existing)).ok()
}

fn size(bytes: u64) -> slint::SharedString {
    crate::size_units::size_text(i64::try_from(bytes).unwrap_or(i64::MAX)).into()
}

fn window() -> Result<SetupWindow, slint::PlatformError> {
    crate::tr::set_language(None);
    let w = SetupWindow::new()?;
    crate::ui::translate(&w);
    let weak = w.as_weak();
    w.on_drag(move || {
        if let Some(w) = weak.upgrade() {
            crate::add::drag(w.window());
        }
    });
    let weak = w.as_weak();
    w.on_minimize(move || {
        if let Some(w) = weak.upgrade() {
            w.window().set_minimized(true);
        }
    });
    let weak = w.as_weak();
    w.on_dismiss(move || {
        if let Some(w) = weak.upgrade() {
            let _ = w.hide();
        }
    });
    // Alt+F4 while the installer writes would leave it alone behind a closed window.
    let weak = w.as_weak();
    w.window().on_close_requested(move || {
        let busy = weak.upgrade().is_some_and(|w| {
            matches!(w.get_page(), SetupPage::Installing | SetupPage::Removing)
        });
        if busy {
            slint::CloseRequestResponse::KeepWindowShown
        } else {
            slint::CloseRequestResponse::HideWindow
        }
    });
    Ok(w)
}

/// Runs the commands one after another on a thread; `progress` is asked ten times a second.
fn work(
    w: &SetupWindow,
    steps: Vec<Command>,
    progress: impl Fn(Duration) -> f32 + Send + 'static,
    finished: impl FnOnce(&SetupWindow, bool) + Send + 'static,
) {
    let weak = w.as_weak();
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut ok = true;
        for mut step in steps {
            let done = step.spawn().and_then(|mut child| loop {
                if let Some(status) = child.try_wait()? {
                    break Ok(status.success());
                }
                let share = progress(started.elapsed()).clamp(0.0, 0.99);
                let _ = weak.upgrade_in_event_loop(move |w| w.set_progress(share));
                std::thread::sleep(Duration::from_millis(100));
            });
            ok = done.unwrap_or(false);
            if !ok {
                break;
            }
        }
        let _ = weak.upgrade_in_event_loop(move |w| {
            w.set_progress(1.0);
            finished(&w, ok);
        });
    });
}

fn install(installer: &Path, bytes: u64) -> Result<(), slint::PlatformError> {
    let w = window()?;
    w.set_required(size(bytes));
    w.set_folder(suggested().display().to_string().into());
    let check = {
        let weak = w.as_weak();
        Rc::new(move || {
            let Some(w) = weak.upgrade() else { return };
            let folder = w.get_folder();
            let free = free_space(&app_folder(&folder));
            w.set_free(free.map_or_else(|| "-".into(), size));
            let fits = free.is_none_or(|free| free >= bytes);
            w.set_folder_error(if usable(&folder) && fits {
                "".into()
            } else if fits {
                crate::tr::t("cant_write_to_this_folder").into()
            } else {
                crate::tr::tf("setup_required", &[("size", size(bytes).as_str())]).into()
            });
        })
    };
    check();
    w.on_folder_edited({
        let check = check.clone();
        move || check()
    });
    w.on_browse({
        let weak = w.as_weak();
        move || {
            let Some(folder) = crate::shell::pick_folder(crate::tr::t("setup_location")) else {
                return;
            };
            if let Some(w) = weak.upgrade() {
                w.set_folder(app_folder(&folder).display().to_string().into());
                check();
            }
        }
    });
    w.on_install({
        let weak = w.as_weak();
        let installer = installer.to_owned();
        move || {
            let Some(w) = weak.upgrade() else { return };
            if !w.get_folder_error().is_empty() {
                return;
            }
            let folder = app_folder(&w.get_folder());
            w.set_folder(folder.display().to_string().into());
            w.set_progress(0.0);
            w.set_page(SetupPage::Installing);
            let mut steps = Vec::new();
            // An installation in another folder goes first: both share shortcuts and registry keys.
            // `_?=` makes the uninstaller work in place, so that it can be waited for.
            if let Some(old) = installed().filter(|old| !crate::add::same_path(old, &folder)) {
                let mut step = Command::new(old.join("uninstall.exe"));
                step.raw_arg(format!("/S _?={}", old.display()));
                steps.push(step);
            }
            let mut step = Command::new(&installer);
            step.raw_arg(install_arguments(
                &folder,
                w.get_desktop(),
                w.get_start_menu(),
            ));
            steps.push(step);
            let size_of = folder.clone();
            work(
                &w,
                steps,
                // The installer unpacks for seconds before it writes the first file: until the
                // folder grows, the bar moves with the time.
                move |elapsed| {
                    let written = folder_size(&size_of) as f32 / bytes.max(1) as f32;
                    written.max(0.9 * (1.0 - (-elapsed.as_secs_f32() / 4.0).exp()))
                },
                move |w, ok| {
                    let there = folder.join(format!("{NAME}.exe")).is_file();
                    w.set_page(if ok && there {
                        SetupPage::Done
                    } else {
                        SetupPage::Failed
                    });
                },
            );
        }
    });
    w.on_launch({
        let weak = w.as_weak();
        move || {
            let Some(w) = weak.upgrade() else { return };
            let folder = app_folder(&w.get_folder());
            let _ = Command::new(folder.join(format!("{NAME}.exe")))
                .current_dir(&folder)
                .spawn();
            let _ = w.hide();
        }
    });
    show(&w)
}

fn remove(folder: &Path) -> Result<(), slint::PlatformError> {
    let w = window()?;
    w.set_page(SetupPage::Remove);
    w.on_remove({
        let weak = w.as_weak();
        let folder = folder.to_owned();
        move || {
            let Some(w) = weak.upgrade() else { return };
            w.set_page(SetupPage::Removing);
            let mut step = Command::new(folder.join("uninstall.exe"));
            step.raw_arg(format!(
                "/S{} _?={}",
                if w.get_data() { " /DATA" } else { "" },
                folder.display()
            ));
            let folder = folder.clone();
            work(
                &w,
                vec![step],
                |elapsed| elapsed.as_secs_f32() / 4.0,
                move |w, ok| {
                    // Run in place, the uninstaller could not delete itself.
                    let _ = std::fs::remove_file(folder.join("uninstall.exe"));
                    let _ = std::fs::remove_dir(&folder);
                    w.set_page(if ok {
                        SetupPage::Removed
                    } else {
                        SetupPage::Failed
                    });
                },
            );
        }
    });
    show(&w)
}

fn show(w: &SetupWindow) -> Result<(), slint::PlatformError> {
    w.show()?;
    crate::add::center(w, 640.0, 420.0);
    slint::run_event_loop()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_gets_a_folder_of_its_own() {
        assert_eq!(app_folder(r"D:\Programs"), Path::new(r"D:\Programs\AtlasDownloadManager"));
        assert_eq!(app_folder(r"D:\"), Path::new(r"D:\AtlasDownloadManager"));
        assert_eq!(
            app_folder(r" D:\Programs\atlasdownloadmanager "),
            Path::new(r"D:\Programs\atlasdownloadmanager")
        );
    }

    #[test]
    fn the_folder_is_the_last_argument_without_quotes() {
        let folder = Path::new(r"D:\My Programs\AtlasDownloadManager");
        assert_eq!(
            install_arguments(folder, true, true),
            r"/S /SETUP /D=D:\My Programs\AtlasDownloadManager"
        );
        assert_eq!(
            install_arguments(folder, false, false),
            r"/S /SETUP /NODESKTOP /NOSTARTMENU /D=D:\My Programs\AtlasDownloadManager"
        );
    }

    #[test]
    fn only_a_full_path_on_a_drive_can_be_chosen() {
        let temp = std::env::temp_dir().display().to_string();
        assert!(usable(&format!(r"{temp}\not there\yet")));
        assert!(!usable("Atlas"));
        assert!(!usable(""));
        let file = std::env::current_exe().unwrap().display().to_string();
        assert!(!usable(&format!(r"{file}\folder")));
    }

    #[test]
    fn other_arguments_open_no_setup() {
        assert!(!run(&[]));
        assert!(!run(&["--background".into()]));
        assert!(!run(&["--setup".into()]));
    }
}
