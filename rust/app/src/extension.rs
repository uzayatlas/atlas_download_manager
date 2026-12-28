//! Adding the browser extension, which comes with the app in `extension` next to the exe. Browsers
//! let no program add an extension outside their store, so the window leads through the few steps
//! that are left: it opens the browser, copies the address to paste and shows the folder to drag.
//! The home window offers it until the extension was here once or the user closes the offer.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::ui::{BrowserLine, ExtensionWindow, MainWindow};

/// The folders `package/package.mjs` makes.
const CHROMIUM_FOLDER: &str = "Atlas-Chrome";
const FIREFOX_FOLDER: &str = "Atlas-Firefox";
/// Written when the extension talks to the app; its time is that of the last contact.
const SEEN: &str = "extension.seen";
/// The setting of a closed offer.
const HIDDEN: &str = "extensionOfferHidden";

#[derive(Debug, Clone, PartialEq)]
pub struct Browser {
    pub name: String,
    pub exe: PathBuf,
}

impl Browser {
    /// Firefox and the browsers made from it; the others here are made from Chromium.
    fn is_firefox(&self) -> bool {
        let stem = self.exe.file_stem().unwrap_or_default().to_string_lossy();
        ["firefox", "librewolf", "waterfox", "floorp", "zen"]
            .iter()
            .any(|f| stem.eq_ignore_ascii_case(f))
    }

    fn page(&self) -> &'static str {
        if self.is_firefox() {
            "about:debugging#/runtime/this-firefox"
        } else {
            "chrome://extensions"
        }
    }

    /// The name of its icon, and whether it takes the text color.
    pub fn icon(&self) -> (&'static str, bool) {
        let name = self.name.to_lowercase();
        let known = [
            ("firefox", "BrowserMozillaFirefox"),
            ("google chrome", "BrowserGoogleChrome"),
            ("edge", "BrowserMicrosoftEdge"),
            ("opera", "BrowserOpera"),
        ];
        known
            .iter()
            .find(|(part, _)| name.contains(part))
            .map_or(("Earth", true), |(_, icon)| (icon, false))
    }
}

/// The program of a `shell\open\command`: quoted, or up to its `.exe`.
fn program(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let path = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next()?,
        None => &command[..command.to_ascii_lowercase().find(".exe")? + 4],
    };
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// The browsers of this computer, each once. Internet Explorer takes no extension.
pub fn browsers() -> Vec<Browser> {
    listed(crate::shell::registered_browsers(), Path::is_file)
}

fn listed(registered: Vec<(String, String)>, there: impl Fn(&Path) -> bool) -> Vec<Browser> {
    let mut list: Vec<Browser> = Vec::new();
    for (name, command) in registered {
        let Some(exe) = program(&command) else {
            continue;
        };
        let explorer = exe
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("iexplore.exe"));
        let known = list
            .iter()
            .any(|b| b.exe.as_os_str().eq_ignore_ascii_case(&exe));
        if !explorer && !known && there(&exe) {
            list.push(Browser { name, exe });
        }
    }
    list
}

/// The folder with both extensions; none in a build that is not a package.
fn folder() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.join("extension");
    folder
        .join(CHROMIUM_FOLDER)
        .join("manifest.json")
        .is_file()
        .then_some(folder)
}

/// The extension talked to the app or its native messaging host.
pub fn mark_seen(config: &Path) {
    let _ = std::fs::create_dir_all(config);
    let _ = std::fs::write(config.join(SEEN), "");
}

fn last_seen(config: &Path) -> Option<SystemTime> {
    std::fs::metadata(config.join(SEEN)).ok()?.modified().ok()
}

/// The `Origin` a browser gives the requests of an extension; a page cannot set it.
pub fn is_extension_origin(origin: &[u8]) -> bool {
    origin.starts_with(b"chrome-extension://") || origin.starts_with(b"moz-extension://")
}

fn wants_offer(config: &Path) -> bool {
    last_seen(config).is_none() && crate::settings::text_at(config, HIDDEN) != "true"
}

thread_local! {
    static OPEN: RefCell<Option<(ExtensionWindow, slint::Timer)>> = const { RefCell::new(None) };
    static OFFER: slint::Timer = slint::Timer::default();
}

/// The offer over the list of the home window.
pub fn attach(main: &MainWindow, config: &Path) {
    main.on_add_extension(|| open(None));
    main.on_hide_extension_offer({
        let weak = main.as_weak();
        move || {
            crate::settings::change(HIDDEN, true.into());
            OFFER.with(slint::Timer::stop);
            if let Some(w) = weak.upgrade() {
                w.set_extension_offer(false);
            }
        }
    });
    if folder().is_none() || browsers().is_empty() || !wants_offer(config) {
        return;
    }
    main.set_extension_offer(true);
    let (weak, config) = (main.as_weak(), config.to_path_buf());
    OFFER.with(|timer| {
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_secs(2),
            move || {
                if last_seen(&config).is_some() {
                    OFFER.with(slint::Timer::stop);
                    if let Some(w) = weak.upgrade() {
                        w.set_extension_offer(false);
                    }
                }
            },
        );
    });
}

/// The window, for the browser with this program or the first one.
pub fn open(exe: Option<&str>) {
    close();
    let browsers = browsers();
    let (Some(folder), false, Some(shared)) = (folder(), browsers.is_empty(), crate::add::shared())
    else {
        crate::shell::open_url(crate::about::links::RELEASE);
        return;
    };
    let Ok(w) = ExtensionWindow::new() else {
        return;
    };
    crate::ui::translate(&w);
    let chosen = exe
        .and_then(|exe| browsers.iter().position(|b| b.exe == Path::new(exe)))
        .unwrap_or(0);
    fill(&w, &browsers);
    choose(&w, &browsers, chosen);
    w.on_drag({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                crate::add::drag(w.window());
            }
        }
    });
    w.on_dismiss(close);
    w.on_choose({
        let (weak, browsers) = (w.as_weak(), browsers.clone());
        move |i| {
            if let Some(w) = weak.upgrade() {
                choose(&w, &browsers, usize::try_from(i).unwrap_or(0));
            }
        }
    });
    w.on_open_browser({
        let (weak, browsers) = (w.as_weak(), browsers.clone());
        move || {
            let chosen = weak.upgrade().map_or(0, |w| w.get_chosen());
            if let Some(b) = browsers.get(usize::try_from(chosen).unwrap_or(0)) {
                crate::shell::copy_text(b.page());
                if let Err(e) = Command::new(&b.exe).spawn() {
                    crate::message_dialog::show_error(&b.name, &e.to_string());
                }
            }
        }
    });
    w.on_show_folder({
        let folder = folder.clone();
        move || {
            let _ = crate::shell::open_folder_of_file(&folder.join(CHROMIUM_FOLDER));
        }
    });
    w.on_copy_path(move || {
        let manifest = folder.join(FIREFOX_FOLDER).join("manifest.json");
        crate::shell::copy_text(&manifest.display().to_string());
    });
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), {
        let (weak, config, opened) = (w.as_weak(), shared.config_dir.clone(), SystemTime::now());
        move || {
            if let Some(w) = weak.upgrade() {
                w.set_connected(last_seen(&config).is_some_and(|seen| seen >= opened));
            }
        }
    });
    if w.show().is_ok() {
        crate::add::center(&w, 600.0, 440.0);
    }
    OPEN.with(|o| *o.borrow_mut() = Some((w, timer)));
}

fn fill(w: &ExtensionWindow, browsers: &[Browser]) {
    let lines: Vec<BrowserLine> = browsers
        .iter()
        .map(|b| {
            let (icon, tint) = b.icon();
            BrowserLine {
                name: b.name.as_str().into(),
                icon: crate::ui::icon(icon),
                tint,
            }
        })
        .collect();
    w.set_browsers(ModelRc::new(VecModel::from(lines)));
}

fn choose(w: &ExtensionWindow, browsers: &[Browser], chosen: usize) {
    if let Some(b) = browsers.get(chosen) {
        w.set_chosen(i32::try_from(chosen).unwrap_or(0));
        w.set_firefox(b.is_firefox());
        w.set_address(b.page().into());
        w.set_folder(CHROMIUM_FOLDER.into());
    }
}

fn close() {
    if let Some((w, timer)) = OPEN.with(|o| o.borrow_mut().take()) {
        timer.stop();
        let _ = w.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browsers_come_from_their_commands() {
        let of = |name: &str, command: &str| (name.to_string(), command.to_string());
        let list = listed(
            vec![
                of(
                    "Internet Explorer",
                    r"C:\Program Files\Internet Explorer\iexplore.exe",
                ),
                of("Microsoft Edge", r#""C:\Edge\msedge.exe""#),
                of("Helium", r#""C:\Helium\chrome.exe" --flag"#),
                of("Firefox", r"C:\Mozilla Firefox\firefox.exe -osint"),
                of("Microsoft Edge", r#""c:\edge\MSEDGE.EXE""#),
                of("Gone", r#""C:\gone.exe""#),
                of("Broken", ""),
            ],
            |exe| !exe.ends_with("gone.exe"),
        );
        let names: Vec<&str> = list.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["Microsoft Edge", "Helium", "Firefox"]);
        assert_eq!(list[2].exe, Path::new(r"C:\Mozilla Firefox\firefox.exe"));
        assert_eq!(list[0].page(), "chrome://extensions");
        assert!(list[2].is_firefox() && !list[1].is_firefox());
        assert_eq!(list[0].icon(), ("BrowserMicrosoftEdge", false));
        assert_eq!(list[1].icon(), ("Earth", true));
    }

    #[test]
    fn the_offer_goes_after_the_first_contact_or_when_closed() {
        let config = std::env::temp_dir().join(format!("atlas-extension-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&config);
        assert!(wants_offer(&config));
        mark_seen(&config);
        assert!(!wants_offer(&config));
        std::fs::remove_file(config.join(SEEN)).unwrap();
        assert!(wants_offer(&config));
        std::fs::write(
            config.join("appSettings.json"),
            format!("{{\"{HIDDEN}\": true}}"),
        )
        .unwrap();
        assert!(!wants_offer(&config));
        std::fs::remove_dir_all(&config).unwrap();
    }

    #[test]
    fn only_extensions_count() {
        assert!(is_extension_origin(
            b"chrome-extension://hmepbjgogegkpkiigeomlimppidelmmp"
        ));
        assert!(is_extension_origin(b"moz-extension://1234"));
        assert!(!is_extension_origin(b"https://example.com"));
    }
}
