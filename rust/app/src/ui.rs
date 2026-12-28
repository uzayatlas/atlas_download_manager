//! The Slint UI (ADR-003): new code drawn after the Kotlin window, not a port of the Compose
//! code. Layout, colors and icons follow `rust/app/ui/main.slint` (the Kotlin dark theme,
//! icons of `ui/icons`, converted from the Compose ones);
//! texts are the Turkish ones of `tr_TR.properties`, as the Kotlin window shows them here.
//! Behavior is checked against the Kotlin app by hand.
//!
//! The home window: side bar (all downloads by category, finished, unfinished, queues), the
//! toolbar, the list (read from the engine once a second) and the footer. Resume and pause go
//! through `ManualDownloadQueue`; remove takes the download out of its category too.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use atlas_engine::manual::ManualQueue;
use atlas_engine::queue::{MAIN_QUEUE_ID, QueueManager};
use atlas_engine::{Engine, ItemStatus, JobStatus, Snapshot};
use slint::{ComponentHandle, Image, ModelRc, VecModel};

use crate::categories::CategoryManager;

slint::slint! {
    #[edition = "1.19"]
    export { MainWindow, DownloadRow, SideItem, MenuEntry } from "ui/main.slint";
    export { AddDownloadWindow, EnterUrlWindow, SolutionsWindow, Choice } from "ui/add.slint";
    export { AddMultiWindow, MultiRow } from "ui/multi.slint";
    export { ExtraConfigWindow } from "ui/extra.slint";
    export { ErrorWindow } from "ui/error.slint";
    export { MessageWindow } from "ui/message.slint";
    export { SetupWindow, SetupPage } from "ui/setup.slint";
    export { CategoryWindow } from "ui/category.slint";
    export { LocationWindow } from "ui/location.slint";
    export { ProgressWindow, CompletedWindow, InfoLine, PartLine } from "ui/progress.slint";
    export { UpdateWindow, ChangeLine } from "ui/update.slint";
    export { PowerWindow } from "ui/power.slint";
    export { QueuesWindow, NewQueueWindow, QueueLine, QueueItemLine } from "ui/queues.slint";
    export { SettingsWindow, SettingGroup, SettingRow } from "ui/settings.slint";
    export { PerHostWindow, HostLine } from "ui/per_host.slint";
    export { AboutWindow } from "ui/about.slint";
    export { BatchWindow } from "ui/batch.slint";
    export { EditDownloadWindow } from "ui/edit.slint";
    export { ChecksumWindow, ChecksumRow } from "ui/checksum.slint";
    export { QrWindow } from "ui/qr.slint";
    export { TranslatorsWindow, LibrariesWindow, LanguageLine, Translator, LibraryLine, LinkPart } from "ui/credits.slint";
    export { Columns, Column } from "ui/table.slint";
    export { T, Theme } from "ui/widgets.slint";
}

/// Sets a window's `T.rev`, `T.font`, `T.rtl` and its `Theme`; false once the window is gone.
type RevSetter = Box<dyn Fn(&Look) -> bool>;

/// What every window takes from the settings: the text revision, font family and theme (the
/// scale is `UI_SCALE`, applied by `apply_ui_scale`).
#[derive(Clone, Default)]
struct Look {
    rev: i32,
    font: slint::SharedString,
    /// `theme`, `defaultDarkTheme`, `defaultLightTheme`.
    theme: [slint::SharedString; 3],
}

fn look() -> Look {
    Look {
        rev: TEXT_REV.get(),
        font: FONT.with(|f| f.borrow().clone()),
        theme: THEME.with(|t| t.borrow().clone()),
    }
}

fn set_look<C>(c: &C, look: &Look)
where
    C: ComponentHandle,
    for<'a> T<'a>: slint::Global<'a, C>,
    for<'a> Theme<'a>: slint::Global<'a, C>,
{
    let g = c.global::<T>();
    g.set_rev(look.rev);
    g.set_font(look.font.clone());
    g.set_rtl(crate::tr::is_rtl());
    let t = c.global::<Theme>();
    t.set_chosen(look.theme[0].clone());
    t.set_dark_id(look.theme[1].clone());
    t.set_light_id(look.theme[2].clone());
    apply_ui_scale(c.window());
}

/// `uiScale` (`UiScaledContent`): a window's Slint scale factor becomes the system's times the
/// setting, as Compose multiplies its density, and the window grows by the same ratio, so its
/// logical size stays (`applyUiScale` on the window sizes). Does nothing before the native
/// window exists: `ui_scale_filter` applies it then.
pub(crate) fn apply_ui_scale(window: &slint::Window) {
    use slint::winit_030::WinitWindowAccessor;
    let ui = UI_SCALE.get();
    window.with_winit_window(|w| {
        let target = w.scale_factor() as f32 * ui;
        let current = window.scale_factor();
        if (target - current).abs() < 0.001 {
            return;
        }
        let ratio = target / current;
        let size = w.inner_size();
        window.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
            scale_factor: target,
        });
        if !w.is_maximized() && w.fullscreen().is_none() {
            let grow = |v: u32| ((v as f32 * ratio).round() as u32).max(1);
            let _ = w.request_inner_size(slint::winit_030::winit::dpi::PhysicalSize::new(
                grow(size.width),
                grow(size.height),
            ));
        }
    });
}

/// The winit events of every window: the first ones apply `uiScale` to the new native window,
/// and a move to a screen of another scale keeps it (winit announces the system's factor).
pub(crate) fn ui_scale_filter(
    window: &slint::Window,
    event: &slint::winit_030::winit::event::WindowEvent,
) -> slint::winit_030::EventResult {
    use slint::winit_030::EventResult;
    use slint::winit_030::winit::event::WindowEvent;
    match event {
        WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
            // winit keeps the logical size at the system's factor, which is the size at ours.
            window.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                scale_factor: *scale_factor as f32 * UI_SCALE.get(),
            });
            EventResult::PreventDefault
        }
        _ => {
            apply_ui_scale(window);
            EventResult::Propagate
        }
    }
}

/// `ui_scale_filter` for a window with a title bar; the first event, which comes when the native
/// window exists, gives it its frame.
fn window_filter(
    blurred: impl Fn(bool),
) -> impl FnMut(
    &slint::Window,
    &slint::winit_030::winit::event::WindowEvent,
) -> slint::winit_030::EventResult {
    #[cfg(windows)]
    let mut framed = false;
    move |window, event| {
        #[cfg(windows)]
        if !std::mem::replace(&mut framed, true) {
            round_corners(window);
            blurred(blur_behind(window));
        }
        ui_scale_filter(window, event)
    }
}

thread_local! {
    /// The windows that show texts of the locale files, to tell them of a new language.
    static TRANSLATED: RefCell<Vec<RevSetter>> = RefCell::default();
    static TEXT_REV: Cell<i32> = const { Cell::new(0) };
    /// The family of the `font` setting; empty for Slint's default.
    static FONT: RefCell<slint::SharedString> = RefCell::default();
    /// `theme`, `defaultDarkTheme`, `defaultLightTheme` (Kotlin's defaults until read).
    static THEME: RefCell<[slint::SharedString; 3]> =
        RefCell::new(["glass".into(), "glass".into(), "light".into()]);
    /// `uiScale`, 1 for the system's (`DEFAULT_UI_SCALE`).
    static UI_SCALE: Cell<f32> = const { Cell::new(1.0) };
    /// What Rust shows of the locale files outside `T.s` and sets again on a new language.
    static LANGUAGE_LISTENERS: RefCell<Vec<Box<dyn Fn()>>> = RefCell::default();
}

/// Runs `f` after each language change.
pub(crate) fn on_language(f: Box<dyn Fn()>) {
    LANGUAGE_LISTENERS.with(|l| l.borrow_mut().push(f));
}

/// The frame Kotlin's windows have from Windows 11 (`WindowDecoration.SystemDefault` with a title
/// bar of their own): rounded corners with the system's border and shadow. A window without a
/// frame gets them only when it asks. Older systems ignore it.
#[cfg(windows)]
fn round_corners(window: &slint::Window) {
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::platform::windows::{CornerPreference, WindowExtWindows};
    window.with_winit_window(|w| w.set_corner_preference(CornerPreference::Round));
}

/// Windows draws what is behind the window blurred under it (acrylic, Windows 11 22H2 and later):
/// the compositor does the work, so the glass theme costs the app neither memory nor a graphics
/// card. False where Windows does not know it; the theme is opaque then.
#[cfg(windows)]
fn blur_behind(window: &slint::Window) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DwmSetWindowAttribute,
    };
    let Some(hwnd) = crate::dnd::native_window(window) else {
        return false;
    };
    let set = |attribute: i32, value: i32| {
        // SAFETY: a live window of this process; the value is the four bytes the call is told.
        unsafe {
            DwmSetWindowAttribute(hwnd.0, attribute as u32, (&raw const value).cast(), 4) >= 0
        }
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    // Without `DwmExtendFrameIntoClientArea`: Windows would draw its own title buttons there too.
    set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW)
}

/// `translate` for the option windows at the pointer (`BaseOptionDialog`), which draw their own
/// corners on a transparent window.
pub(crate) fn translate_options<C>(c: &C)
where
    C: ComponentHandle + 'static,
    for<'a> T<'a>: slint::Global<'a, C>,
    for<'a> Theme<'a>: slint::Global<'a, C>,
{
    use slint::winit_030::WinitWindowAccessor;
    translate(c);
    c.window().on_winit_window_event(ui_scale_filter);
}

/// Gives a window the texts of the chosen language (`T.s`) and keeps it for later changes.
pub(crate) fn translate<C>(c: &C)
where
    C: ComponentHandle + 'static,
    for<'a> T<'a>: slint::Global<'a, C>,
    for<'a> Theme<'a>: slint::Global<'a, C>,
{
    let g = c.global::<T>();
    g.on_lookup(|key, _| crate::tr::t_owned(&key).into());
    g.on_lookup_with(|key, value, _| crate::tr::with_value(&key, &value).into());
    set_look(c, &look());
    {
        use slint::winit_030::WinitWindowAccessor;
        let weak = c.as_weak();
        c.window()
            .on_winit_window_event(window_filter(move |blur| {
                if let Some(c) = weak.upgrade() {
                    c.global::<Theme>().set_blur(blur);
                }
            }));
    }
    let weak = c.as_weak();
    // The window opens in its colors, those of the system's mode too, which the native window
    // tells; later changes fade (`animatedColors`).
    slint::Timer::single_shot(Duration::from_secs(1), {
        let weak = weak.clone();
        move || {
            if let Some(c) = weak.upgrade() {
                c.global::<Theme>().invoke_start_fading();
            }
        }
    });
    TRANSLATED.with(|l| {
        l.borrow_mut()
            .push(Box::new(move |look| match weak.upgrade() {
                Some(c) => {
                    set_look(&c, look);
                    true
                }
                None => false,
            }));
    });
}

/// Tells every open window of a changed language, font or theme.
fn refresh_windows() {
    let look = look();
    TRANSLATED.with(|l| l.borrow_mut().retain(|f| f(&look)));
}

/// `language` changed: every open window reads its texts again (`updateAllTranslations`).
pub(crate) fn language_changed(chosen: Option<&str>) {
    crate::tr::set_language(chosen);
    TEXT_REV.set(TEXT_REV.get() + 1);
    refresh_windows();
    LANGUAGE_LISTENERS.with(|l| l.borrow().iter().for_each(|f| f()));
}

/// `font` changed (`FontManager.setFont`): every open window draws its texts with the family of
/// the font id; an unknown id is the default font.
pub(crate) fn font_changed(id: &str) {
    set_font(id);
    refresh_windows();
}

/// `theme`, `defaultDarkTheme` or `defaultLightTheme` changed (`ThemeManager`): every open
/// window draws with the new colors. The windows pick the system's mode themselves.
pub(crate) fn theme_changed(config_dir: &std::path::Path) {
    set_theme(config_dir);
    refresh_windows();
}

/// `uiScale` changed: every open window takes the new scale at once (`LocalUiScale`).
pub(crate) fn ui_scale_changed(config_dir: &std::path::Path) {
    UI_SCALE.set(crate::settings::ui_scale_at(config_dir));
    refresh_windows();
}

fn set_theme(config_dir: &std::path::Path) {
    let read = |key: &str| crate::settings::text_at(config_dir, key);
    let theme = [
        read("theme"),
        read("defaultDarkTheme"),
        read("defaultLightTheme"),
    ];
    THEME.with(|t| *t.borrow_mut() = theme.map(Into::into));
}

fn set_font(id: &str) {
    let family = if id.is_empty() {
        ""
    } else {
        crate::fonts::family(id)
    };
    FONT.with(|f| *f.borrow_mut() = family.into());
}

/// `convertPositiveBytesToHumanReadable` as the list shows it: binary units, up to two
/// decimals (`292.97 KiB`, `1.91 MiB`, `0 B`); `Bilinmiyor` when unknown.
pub fn human_size(bytes: i64) -> String {
    crate::size_units::size_text(bytes)
}

/// A speed in the `speedUnit` of the settings (`convertPositiveSpeedToHumanReadable`).
pub fn human_speed(bytes_per_second: i64) -> String {
    crate::size_units::speed_text(bytes_per_second)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn running(s: &Snapshot) -> bool {
    matches!(
        s.job_status,
        JobStatus::Resuming
            | JobStatus::Downloading
            | JobStatus::Retrying
            | JobStatus::PreparingFile
    )
}

/// `isWaiting`: the user started it, and it waits for a free place (`maxConcurrentDownloads`).
fn waiting(id: u64) -> bool {
    crate::add::shared().is_some_and(|s| s.manual.is_waiting(id))
}

/// `canBePaused`.
pub(crate) fn pausable(s: &Snapshot) -> bool {
    running(s) || waiting(s.id)
}

/// `StatusCell`: the text with its color (`kind` 0 plain, 1 green, 2 red) and the bar under it
/// (0 none, 1 primary, 2 warning, 3 error, 4 info) with its share.
#[derive(Debug, PartialEq)]
struct Status {
    kind: i32,
    text: String,
    bar: i32,
    progress: f32,
}

fn status(s: &Snapshot, waiting: bool) -> Status {
    use crate::tr::t;
    if s.status == ItemStatus::Completed {
        return Status {
            kind: 1,
            text: t("finished").into(),
            bar: 0,
            progress: 0.0,
        };
    }
    let started = s.downloaded > 0;
    let mut percent = s.percent();
    let (kind, mut name, bar) = match &s.job_status {
        JobStatus::Downloading => (0, t("downloading").to_string(), 1),
        JobStatus::Resuming => (0, t("resuming").to_string(), 4),
        JobStatus::Retrying => (0, t("retrying").to_string(), 3),
        JobStatus::PreparingFile => {
            percent = s.prepare_percent;
            (0, t("preparing_file").to_string(), 4)
        }
        // A failed one that waits for its next try shows that it waits.
        _ if s.status == ItemStatus::Error && !waiting => {
            let reason = s.error.as_ref().and_then(crate::errors::reason);
            let title = reason.map_or_else(|| t("error").to_string(), |r| r.title);
            (2, title, 3)
        }
        _ if started => (0, t("paused").to_string(), 2),
        _ => (0, t("added").to_string(), 0),
    };
    if waiting {
        name = t("waiting").to_string();
    }
    let text = match percent {
        _ if !started => name,
        Some(p) => format!("{p}% {name}"),
        None => format!(".% {name}"),
    };
    Status {
        kind,
        text,
        bar,
        progress: percent.map_or(0.0, |p| (p as f32 / 100.0).clamp(0.0, 1.0)),
    }
}

pub(crate) fn icon(name: &str) -> Image {
    thread_local! {
        /// Read once: the same icon stays the same image, so a set one is not drawn again.
        static READ: RefCell<HashMap<String, Image>> = RefCell::default();
    }
    READ.with_borrow_mut(|read| {
        if let Some(image) = read.get(name) {
            return image.clone();
        }
        let image = ICONS
            .binary_search_by(|(known, _)| (*known).cmp(name))
            .ok()
            .and_then(|at| Image::load_from_svg_data(ICONS[at].1).ok())
            .unwrap_or_default();
        read.insert(name.to_string(), image.clone());
        image
    })
}

// `ICONS`: the files of `ui/icons`, in the exe (`build.rs`).
include!(concat!(env!("OUT_DIR"), "/icons.rs"));

/// `CategoryIcon`'s choices in their order: the `MyIcons` name (`icon:<name>`) and its file.
pub(crate) const CATEGORY_ICONS: [(&str, &str); 38] = [
    ("pictureFile", "FilePicture"),
    ("musicFile", "FileMusic"),
    ("zipFile", "FileZip"),
    ("videoFile", "FileVideo"),
    ("applicationFile", "FileApplication"),
    ("documentFile", "FileDocument"),
    ("otherFile", "FileUnknown"),
    ("file", "File"),
    ("folder", "Folder"),
    ("browserIntegration", "Earth"),
    ("appearance", "Colors"),
    ("settings", "Settings"),
    ("search", "Search"),
    ("info", "Info"),
    ("check", "Check"),
    ("link", "AddLink"),
    ("download", "DownSpeed"),
    ("speaker", "Speaker"),
    ("group", "Group"),
    ("activeCount", "List"),
    ("speed", "DownSpeed"),
    ("resume", "Resume"),
    ("pause", "Pause"),
    ("stop", "Stop"),
    ("queue", "Queue"),
    ("remove", "Delete"),
    ("clear", "Clear"),
    ("add", "Plus"),
    ("paste", "Clipboard"),
    ("copy", "Copy"),
    ("refresh", "Refresh"),
    ("share", "Share"),
    ("lock", "Lock"),
    ("question", "QuestionMark"),
    ("verticalDirection", "VerticalDirection"),
    ("downloadEngine", "DownSpeed"),
    ("network", "Network"),
    ("externalLink", "ExternalLink"),
];

/// `IIconResolver.resolve` of a category icon (`icon:zipFile` and so on).
pub(crate) fn category_icon(uri: &str) -> Image {
    let name = uri.strip_prefix("icon:").unwrap_or(uri);
    icon(
        CATEGORY_ICONS
            .iter()
            .find(|(n, _)| *n == name)
            .map_or("Folder", |(_, file)| file),
    )
}

fn side(key: &str, title: &str, image: Image, count: &str) -> SideItem {
    SideItem {
        key: key.into(),
        title: title.into(),
        icon: image,
        count: count.into(),
    }
}

fn entry(id: &str, title: &str, image: Option<(&str, bool)>, shortcut: &str) -> MenuEntry {
    MenuEntry {
        id: id.into(),
        title: title.into(),
        has_icon: image.is_some(),
        icon: image.map(|(name, _)| icon(name)).unwrap_or_default(),
        tint: image.is_some_and(|(_, tint)| tint),
        shortcut: shortcut.into(),
        enabled: true,
        separator: false,
        submenu: false,
    }
}

fn submenu(id: &str, title: &str, image: Option<(&str, bool)>) -> MenuEntry {
    MenuEntry {
        submenu: true,
        ..entry(id, title, image, "")
    }
}

fn separator() -> MenuEntry {
    MenuEntry {
        separator: true,
        ..entry("", "", None, "")
    }
}

/// `HomeComponent.menu` (release build: no debug items; Windows: no desktop entry). Shortcuts
/// as `DesktopShortcutManager` prints them (`KeyEvent.getKeyText`).
fn top_menu(index: i32, can_stop_all: bool) -> Vec<MenuEntry> {
    match index {
        0 => vec![
            entry(
                "new-download",
                crate::tr::t("new_download"),
                Some(("Plus", true)),
                "Ctrl+N",
            ),
            entry(
                "import-clipboard",
                crate::tr::t("import_from_clipboard"),
                Some(("Clipboard", true)),
                "Ctrl+V",
            ),
            entry(
                "batch-download",
                crate::tr::t("batch_download"),
                Some(("DownSpeed", true)),
                "",
            ),
            separator(),
            entry("exit", crate::tr::t("exit"), Some(("Exit", true)), "Ctrl+Q"),
        ],
        1 => vec![
            submenu(
                "start-queue",
                crate::tr::t("start_queue"),
                Some(("QueueStart", true)),
            ),
            submenu(
                "stop-queue",
                crate::tr::t("stop_queue"),
                Some(("QueueStop", true)),
            ),
            separator(),
            MenuEntry {
                enabled: can_stop_all,
                ..entry(
                    "stop-all",
                    crate::tr::t("stop_all"),
                    Some(("Stop", true)),
                    "",
                )
            },
            separator(),
            submenu("delete", crate::tr::t("delete"), Some(("Delete", true))),
        ],
        2 => vec![
            submenu(
                "browser-integrations",
                crate::tr::t("download_browser_integration"),
                Some(("DownSpeed", true)),
            ),
            separator(),
            entry(
                "per-host-settings",
                crate::tr::t("settings_per_host_settings"),
                Some(("Earth", true)),
                "",
            ),
            entry(
                "settings",
                crate::tr::t("settings"),
                Some(("Settings", true)),
                "Ctrl+Alt+S",
            ),
        ],
        3 => vec![
            submenu(
                "support",
                crate::tr::t("support_and_community"),
                Some(("Group", true)),
            ),
            separator(),
            entry(
                "licenses",
                crate::tr::t("view_the_open_source_licenses"),
                Some(("OpenSource", true)),
                "",
            ),
            entry(
                "translators",
                crate::tr::t("meet_the_translators"),
                Some(("Language", true)),
                "",
            ),
            separator(),
            MenuEntry {
                enabled: crate::updater::supported(),
                ..entry(
                    "check-update",
                    crate::tr::t("update_check_for_update"),
                    Some(("Refresh", true)),
                    "",
                )
            },
            entry("about", crate::tr::t("about"), Some(("Info", true)), ""),
        ],
        _ => Vec::new(),
    }
}

/// The lines of a sub menu: the queues that can start (`inactiveQueuesFlow`) or stop
/// (`activeQueuesFlow`), in the queue list's order.
fn sub_menu(id: &str, queues: &QueueManager, categories: &CategoryManager) -> Vec<MenuEntry> {
    let queue_lines = |active: bool, prefix: &str| {
        queues
            .models()
            .into_iter()
            .filter(|m| queues.get(m.id).is_ok_and(|q| q.is_active() == active))
            .map(|m| entry(&format!("{prefix}:{}", m.id), &m.name, None, ""))
            .collect()
    };
    let copy_as = |name: &str| crate::tr::tf("copy_as_x", &[("name", name)]);
    match id {
        "start-queue" => queue_lines(false, "queue-start"),
        "stop-queue" => queue_lines(true, "queue-stop"),
        "delete" => vec![
            entry(
                "delete-missing",
                crate::tr::t("all_missing_files"),
                None,
                "",
            ),
            entry("delete-finished", crate::tr::t("all_finished"), None, ""),
            entry(
                "delete-unfinished",
                crate::tr::t("all_unfinished"),
                None,
                "",
            ),
            entry("delete-all", crate::tr::t("entire_list"), None, ""),
        ],
        // `SharedConstants.browserIntegrations`
        "browser-integrations" => vec![
            entry(
                "browser:firefox",
                "Mozilla Firefox",
                Some(("BrowserMozillaFirefox", false)),
                "",
            ),
            entry(
                "browser:chrome",
                "Google Chrome",
                Some(("BrowserGoogleChrome", false)),
                "",
            ),
            entry(
                "browser:edge",
                "Microsoft Edge",
                Some(("BrowserMicrosoftEdge", false)),
                "",
            ),
            entry("browser:opera", "Opera", Some(("BrowserOpera", false)), ""),
        ],
        "support" => vec![
            entry(
                "website",
                crate::tr::t("website"),
                Some(("AppIcon", false)),
                "",
            ),
            entry(
                "source-code",
                crate::tr::t("source_code"),
                Some(("OpenSource", true)),
                "",
            ),
        ],
        // The download options: `moveToQueueItems`, `moveToCategoryAction`, the copy group.
        "move-queue" => queues
            .models()
            .into_iter()
            .map(|m| entry(&format!("move-queue:{}", m.id), &m.name, None, ""))
            .collect(),
        "move-category" => categories
            .all()
            .into_iter()
            .map(|c| entry(&format!("move-category:{}", c.id), &c.name, None, ""))
            .collect(),
        "copy" => vec![
            entry(
                "copy-link",
                crate::tr::t("copy_link"),
                Some(("Copy", true)),
                "Ctrl+C",
            ),
            entry("copy-json", &copy_as("json"), Some(("Copy", true)), ""),
            entry("copy-curl", &copy_as("cURL"), Some(("Copy", true)), ""),
            entry(
                "copy-qr",
                &copy_as("QR Code"),
                Some(("FileApplication", true)),
                "",
            ),
        ],
        _ => Vec::new(),
    }
}

/// `SubMenu.isEnabled`: a sub menu with no lines is disabled.
fn with_enabled_submenus(
    lines: Vec<MenuEntry>,
    queues: &QueueManager,
    categories: &CategoryManager,
) -> Vec<MenuEntry> {
    lines
        .into_iter()
        .map(|line| {
            if line.submenu {
                MenuEntry {
                    enabled: !sub_menu(&line.id, queues, categories).is_empty(),
                    ..line
                }
            } else {
                line
            }
        })
        .collect()
}

/// `DesktopDownloadActions.menu` for the selected downloads; `main` is the one right-clicked
/// (`defaultItem`).
fn download_options(main: &Snapshot, selected: &[&Snapshot]) -> Vec<MenuEntry> {
    let finished = main.status == ItemStatus::Completed;
    let with = |enabled: bool, line: MenuEntry| MenuEntry { enabled, ..line };
    vec![
        with(
            finished,
            entry(
                "ctx-open",
                crate::tr::t("open"),
                Some(("File", true)),
                "Ctrl+O",
            ),
        ),
        with(
            finished,
            entry(
                "ctx-open-with",
                crate::tr::t("open_with"),
                Some(("File", true)),
                "",
            ),
        ),
        entry(
            "ctx-open-folder",
            crate::tr::t("open_folder"),
            Some(("Folder", true)),
            "Ctrl+F",
        ),
        with(
            selected.iter().any(|s| resumable(s)),
            entry(
                "ctx-resume",
                crate::tr::t("resume"),
                Some(("Resume", true)),
                "Ctrl+R",
            ),
        ),
        with(
            selected.iter().any(|s| pausable(s)),
            entry(
                "ctx-pause",
                crate::tr::t("pause"),
                Some(("Pause", true)),
                "Ctrl+P",
            ),
        ),
        separator(),
        with(
            !selected.is_empty(),
            entry(
                "ctx-delete",
                crate::tr::t("delete"),
                Some(("Delete", true)),
                "Delete",
            ),
        ),
        entry(
            "ctx-restart",
            crate::tr::t("restart_download"),
            Some(("Refresh", true)),
            "",
        ),
        separator(),
        submenu("move-queue", crate::tr::t("move_to_queue"), None),
        submenu("move-category", crate::tr::t("move_to_category"), None),
        separator(),
        submenu("copy", crate::tr::t("copy"), Some(("Copy", true))),
        // Not while it runs.
        with(
            !pausable(main),
            entry(
                "ctx-edit",
                crate::tr::t("edit"),
                Some(("Edit", true)),
                "Ctrl+E",
            ),
        ),
        with(
            selected.iter().any(|s| s.status == ItemStatus::Completed),
            entry(
                "ctx-checksum",
                crate::tr::t("download_item_settings_file_checksum"),
                Some(("Info", true)),
                "",
            ),
        ),
        entry(
            "ctx-properties",
            crate::tr::t("show_properties"),
            Some(("Info", true)),
            "Ctrl+I",
        ),
    ]
}

/// `canBeResumed`: not running, not waiting and not finished.
fn resumable(s: &Snapshot) -> bool {
    !pausable(s) && s.status != ItemStatus::Completed
}

thread_local! {
    static MAIN: RefCell<Option<slint::Weak<MainWindow>>> = const { RefCell::new(None) };
}

/// `mergeTopBarWithTitleBar` changed in the settings window: the home window follows at once.
pub(crate) fn set_merge_top_bar(on: bool) {
    MAIN.with(|m| {
        if let Some(w) = m.borrow().as_ref().and_then(slint::Weak::upgrade) {
            w.set_merge_top_bar(on);
        }
    });
}

/// `showIconLabels` changed in the settings window: the toolbar follows at once.
pub(crate) fn set_icon_labels(on: bool) {
    MAIN.with(|m| {
        if let Some(w) = m.borrow().as_ref().and_then(slint::Weak::upgrade) {
            w.set_show_icon_labels(on);
        }
    });
}

fn main_window() -> Option<MainWindow> {
    MAIN.with(|m| m.borrow().as_ref().and_then(slint::Weak::upgrade))
}

/// `openHome`: the home window, brought to the front when it is open. UI thread.
pub(crate) fn open_home() {
    use slint::winit_030::WinitWindowAccessor;
    let Some(w) = main_window() else {
        return;
    };
    if w.show().is_err() {
        return;
    }
    w.window().set_minimized(false);
    crate::updater::home_opened();
    // The native window of a closed one exists only once the event loop has run.
    let weak = w.as_weak();
    slint::Timer::single_shot(Duration::from_millis(30), move || {
        if let Some(w) = weak.upgrade() {
            w.window().with_winit_window(|w| w.focus_window());
            #[cfg(windows)]
            crate::dnd::register(&w);
        }
    });
}

/// `open_home` for the single instance service; false while there is no Slint window.
pub(crate) fn open_home_from_any_thread() -> bool {
    crate::add::ui_ready() && slint::invoke_from_event_loop(open_home).is_ok()
}

/// An action of the menu bar, for the tray.
pub(crate) fn menu_action(id: &str) {
    if let Some(w) = main_window() {
        w.invoke_menu_action(id.into());
    }
}

/// `useSystemTray` changed: without the icon a closed home window could not be opened again.
pub(crate) fn tray_changed() {
    if !tray_shown() && main_window().is_some_and(|w| !w.window().is_visible()) {
        open_home();
    }
}

fn tray_shown() -> bool {
    #[cfg(windows)]
    return crate::tray::shown();
    #[cfg(not(windows))]
    return false;
}

/// `stopAllAction`'s `checkEnable`: a download or a queue runs.
pub(crate) fn can_stop_all(engine: &Engine, queues: &QueueManager) -> bool {
    queues.all().iter().any(|q| q.is_active()) || engine.list().iter().any(running)
}

/// `stopAnything`: every queue stops (or it would start its next download), the user's line is
/// cleared, every running download stops.
pub(crate) async fn stop_anything(engine: &Engine, manual: &ManualQueue, queues: &QueueManager) {
    for queue in queues.all() {
        queue.stop(engine).await;
    }
    manual.clear();
    for s in engine.list().into_iter().filter(running) {
        engine.pause(s.id).await;
    }
}

/// Runs the app until it is told to exit; `background` opens no window. Call it on the main thread, outside async code
/// (`block_in_place`); `runtime` runs the actions that need tokio.
pub fn run(
    engine: Engine,
    manual: Arc<ManualQueue>,
    queues: Arc<QueueManager>,
    categories: Arc<CategoryManager>,
    runtime: tokio::runtime::Handle,
    config_dir: std::path::PathBuf,
    background: bool,
) -> Result<(), slint::PlatformError> {
    crate::tr::set_language(Some(&crate::settings::text_at(&config_dir, "language")));
    set_font(&crate::settings::text_at(&config_dir, "font"));
    set_theme(&config_dir);
    UI_SCALE.set(crate::settings::ui_scale_at(&config_dir));
    crate::settings::apply_units(&config_dir);
    crate::settings::apply_average_speed(&config_dir);
    crate::settings::apply_relative_dates(&config_dir);
    let window = MainWindow::new()?;
    translate(&window);
    crate::add::install(Rc::new(crate::add::Shared {
        engine: engine.clone(),
        queues: queues.clone(),
        categories: categories.clone(),
        manual: manual.clone(),
        runtime: runtime.clone(),
        config_dir: config_dir.clone(),
    }));
    crate::updater::boot(&config_dir);
    if let Some(shared) = crate::add::shared() {
        crate::settings::apply_disk_tracker(&shared);
    }
    {
        let notifications = Rc::new(VecModel::<NotificationRow>::default());
        window.set_notifications(ModelRc::from(notifications.clone()));
        crate::notifications::attach(notifications);
    }
    // The status rows of the side bar, again after a language change.
    let status_rows = |window: &MainWindow| {
        window.set_all_item(side("all", crate::tr::t("all"), icon("Folder"), ""));
        window.set_finished_item(side(
            "finished",
            crate::tr::t("finished"),
            icon("FolderFinished"),
            "",
        ));
        window.set_unfinished_item(side(
            "unfinished",
            crate::tr::t("Unfinished"),
            icon("FolderUnfinished"),
            "",
        ));
        window.set_queues_item(side("", crate::tr::t("queues"), icon("Queue"), ""));
    };
    status_rows(&window);
    {
        let weak = window.as_weak();
        on_language(Box::new(move || {
            if let Some(w) = weak.upgrade() {
                status_rows(&w);
            }
        }));
    }
    let folder_icon = icon("Folder");
    // Kept over a refresh: a new model makes new rows, and a row dragged by its grip would be
    // gone.
    let side_categories = Rc::new(VecModel::<SideItem>::default());
    let side_queues = Rc::new(VecModel::<SideItem>::default());
    window.set_categories(ModelRc::from(side_categories.clone()));
    window.set_queues(ModelRc::from(side_queues.clone()));

    let checked: Rc<RefCell<HashSet<i64>>> = Rc::default();
    let rows: Rc<VecModel<DownloadRow>> = Rc::new(VecModel::default());
    // The ids of the list as shown, for Shift ranges and Ctrl+A; the last row pressed.
    let shown_ids: Rc<RefCell<Vec<i64>>> = Rc::default();
    let last_selected: Rc<Cell<Option<i64>>> = Rc::default();
    window.set_rows(ModelRc::from(rows.clone()));
    // The columns and the sort of the list, kept in `pageStatesStorage.json`.
    let table = Rc::new(RefCell::new(crate::table::TableState::downloads(
        &config_dir,
    )));

    let refresh = {
        let (engine, queues, categories) = (engine.clone(), queues.clone(), categories.clone());
        let (checked, rows) = (checked.clone(), rows.clone());
        let (shown_ids, table) = (shown_ids.clone(), table.clone());
        let weak = window.as_weak();
        move || {
            let Some(window) = weak.upgrade() else {
                return;
            };
            let mut list = engine.list();
            list.sort_by_key(|a| std::cmp::Reverse(a.id));
            // `getSpeedOf`: the meter's speed of an active download, 0 for the others.
            let speed: HashMap<u64, i64> = crate::speed_meter::speeds()
                .into_iter()
                .filter(|(id, _)| list.iter().any(|s| s.id == *id && running(s)))
                .map(|(id, v)| (id, v.max(0)))
                .collect();
            let all_categories = categories.all();
            let queue_models = queues.models();
            let group_of = |id: u64| {
                all_categories
                    .iter()
                    .find(|c| c.items.contains(&(id as i64)))
                    .map_or_else(|| crate::tr::t("general").to_string(), |c| c.name.clone())
            };
            // Side bar
            let cat_items: Vec<SideItem> = all_categories
                .iter()
                .map(|c| {
                    side(
                        &format!("cat:{}", c.id),
                        &c.name,
                        category_icon(&c.icon),
                        "",
                    )
                })
                .collect();
            sync_rows(&side_categories, cat_items);
            let queue_items: Vec<SideItem> = queue_models
                .iter()
                .map(|q| {
                    side(
                        &format!("queue:{}", q.id),
                        &q.name,
                        folder_icon.clone(),
                        &q.queue_items.len().to_string(),
                    )
                })
                .collect();
            sync_rows(&side_queues, queue_items);
            // Filter and search
            let filter = window.get_filter().to_string();
            let search = window.get_search().to_lowercase();
            let mut shown: Vec<&Snapshot> = list
                .iter()
                .filter(|s| match filter.as_str() {
                    "finished" => s.status == ItemStatus::Completed,
                    "unfinished" => s.status != ItemStatus::Completed,
                    f if f.starts_with("cat:") => all_categories
                        .iter()
                        .find(|c| format!("cat:{}", c.id) == f)
                        .is_some_and(|c| c.items.contains(&(s.id as i64))),
                    f if f.starts_with("queue:") => queue_models
                        .iter()
                        .find(|q| format!("queue:{}", q.id) == f)
                        .is_some_and(|q| q.queue_items.contains(&(s.id as i64))),
                    _ => true,
                })
                .filter(|s| search.is_empty() || s.name.to_lowercase().contains(&search))
                .collect();
            crate::sort::sort(&mut shown, table.borrow().sort.as_ref(), &speed);
            let now = now_ms();
            let checked_now = checked.borrow();
            let new_rows: Vec<DownloadRow> = shown
                .iter()
                .map(|s| {
                    let status = status(s, waiting(s.id));
                    let bps = speed.get(&s.id).copied().unwrap_or(0);
                    let left = s
                        .remaining(bps)
                        .map_or_else(String::new, crate::progress::time_remaining);
                    let speed_text = if s.job_status == JobStatus::Downloading {
                        human_speed(bps)
                    } else {
                        String::new()
                    };
                    DownloadRow {
                        id: s.id as i32,
                        name: s.name.as_str().into(),
                        group: group_of(s.id).into(),
                        size: human_size(s.content_length).into(),
                        kind: status.kind,
                        status: status.text.into(),
                        bar: status.bar,
                        progress: status.progress,
                        speed: speed_text.into(),
                        time_left: left.into(),
                        date: crate::dates::cell(now, s.date_added).into(),
                        started: crate::dates::cell(now, s.start_time.unwrap_or(0)).into(),
                        finished: crate::dates::cell(now, s.complete_time.unwrap_or(0)).into(),
                        location: s.folder.to_string_lossy().as_ref().into(),
                        checked: checked_now.contains(&(s.id as i64)),
                    }
                })
                .collect();
            sync_rows(&rows, new_rows);
            *shown_ids.borrow_mut() = shown.iter().map(|s| s.id as i64).collect();
            // Footer: the selection of the list and its size (unknown sizes count as 0).
            let selected_shown: Vec<&&Snapshot> = shown
                .iter()
                .filter(|s| checked_now.contains(&(s.id as i64)))
                .collect();
            window.set_all_selected(!shown.is_empty() && selected_shown.len() == shown.len());
            window.set_total_count(shown.len() as i32);
            let selection: Vec<&Snapshot> = list
                .iter()
                .filter(|s| checked_now.contains(&(s.id as i64)))
                .collect();
            window.set_selection_count(selection.len() as i32);
            let (size, unit) = split_size(selection.iter().map(|s| s.content_length.max(0)).sum());
            window.set_selection_size(size.into());
            window.set_selection_unit(unit.into());
            // Toolbar and footer
            let targets = targets_of(&checked_now);
            let by_id: HashMap<u64, &Snapshot> = list.iter().map(|s| (s.id, s)).collect();
            let picked: Vec<&Snapshot> = targets
                .iter()
                .filter_map(|id| by_id.get(&(*id as u64)).copied())
                .collect();
            window.set_can_resume(picked.iter().any(|s| resumable(s)));
            window.set_can_pause(picked.iter().any(|s| pausable(s)));
            window.set_can_remove(!picked.is_empty());
            let active = list.iter().filter(|s| running(s)).count();
            window.set_can_stop_all(active > 0 || queues.all().iter().any(|q| q.is_active()));
            window.set_active_count(active.to_string().into());
            let total: i64 = speed.values().sum();
            // `globalSpeedFlow` in the speed unit.
            let (value, unit) =
                crate::size_units::split(total.max(0), crate::size_units::speed_unit())
                    .unwrap_or_default();
            window.set_total_speed(value.into());
            window.set_speed_unit(format!("{unit}/s").into());
            window.set_queue_active(queues.get(MAIN_QUEUE_ID).is_ok_and(|q| q.is_active()));
        }
    };
    refresh();
    // `onNewDownloadEvent`: the download windows that open by themselves.
    {
        let mut events = engine.subscribe();
        runtime.spawn(async move {
            loop {
                match events.recv().await {
                    Ok(event) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            crate::progress::on_event(event);
                        });
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
    // `QueueEvent`s: the power action of a queue.
    {
        let mut events = queues.subscribe();
        runtime.spawn(async move {
            loop {
                match events.recv().await {
                    Ok(event) => {
                        let _ = slint::invoke_from_event_loop(move || {
                            crate::queues::on_queue_event(event);
                        });
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }
    window.on_open_queues(|| crate::queues::open(None));
    // `startSpeedMeter`: a sample a second, then the list with the new speeds. The other
    // refreshes (search, filter) read the meter without a sample.
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, Duration::from_secs(1), {
        let (engine, refresh) = (engine.clone(), refresh.clone());
        move || {
            crate::speed_meter::sample(engine.list().iter().map(|s| (s.id, s.downloaded)));
            refresh();
        }
    });

    window.on_filter_changed({
        let refresh = refresh.clone();
        move || refresh()
    });
    window.on_search_edited({
        let refresh = refresh.clone();
        move || refresh()
    });
    window.on_toggle_check({
        let (checked, refresh, last_selected) =
            (checked.clone(), refresh.clone(), last_selected.clone());
        move |id, on| {
            if on {
                checked.borrow_mut().insert(i64::from(id));
                last_selected.set(Some(i64::from(id)));
            } else {
                checked.borrow_mut().remove(&i64::from(id));
            }
            refresh();
        }
    });
    // A press on a row (`DownloadList`'s `onClick`): Shift selects the range from the last
    // pressed row, Ctrl toggles the row, else the row alone is selected.
    // `shouldWaitForSecondClick`: a second plain press on the row within `DOUBLE_CLICK_DELAY`
    // (500 ms) opens it. Slint's own double click is lost: the press rebuilds the rows.
    let last_press: Rc<Cell<Option<(i64, std::time::Instant)>>> = Rc::default();
    window.on_row_pressed({
        let (checked, refresh) = (checked.clone(), refresh.clone());
        let (shown_ids, last_selected) = (shown_ids.clone(), last_selected.clone());
        let weak = window.as_weak();
        move |id, ctrl, shift| {
            let id = i64::from(id);
            if !ctrl && !shift {
                let now = std::time::Instant::now();
                let second = last_press.get().is_some_and(|(last, at)| {
                    last == id && now.duration_since(at) < Duration::from_millis(500)
                });
                if second {
                    last_press.set(None);
                    if let Some(w) = weak.upgrade() {
                        w.invoke_row_double_clicked(id as i32);
                    }
                    return;
                }
                last_press.set(Some((id, now)));
            }
            let shown = shown_ids.borrow().clone();
            let range = last_selected.get().and_then(|from| {
                let a = shown.iter().position(|x| *x == from)?;
                let b = shown.iter().position(|x| *x == id)?;
                Some(shown[a.min(b)..=a.max(b)].to_vec())
            });
            match (shift, range) {
                (true, Some(range)) => *checked.borrow_mut() = range.into_iter().collect(),
                _ if ctrl => {
                    let mut c = checked.borrow_mut();
                    if !c.remove(&id) {
                        c.insert(id);
                    }
                    last_selected.set(Some(id));
                }
                _ => {
                    *checked.borrow_mut() = HashSet::from([id]);
                    last_selected.set(Some(id));
                }
            }
            refresh();
        }
    });
    // `dragAndDropSource` of the list: the selected rows, in its order.
    #[cfg(windows)]
    window.on_rows_dragged({
        let (checked, shown_ids) = (checked.clone(), shown_ids.clone());
        let (weak, engine) = (window.as_weak(), engine.clone());
        move || {
            let ids: Vec<i64> = {
                let checked = checked.borrow();
                let shown = shown_ids.borrow();
                shown
                    .iter()
                    .copied()
                    .filter(|id| checked.contains(id))
                    .collect()
            };
            if let Some(w) = weak.upgrade() {
                crate::dnd::start(&w, &engine, ids);
            }
        }
    });
    // `onItemsDroppedInCategory`, `onItemsDroppedInQueue`.
    #[cfg(windows)]
    window.on_items_dropped({
        let (refresh, queues, categories) = (refresh.clone(), queues.clone(), categories.clone());
        move |key| {
            drop_items(&key, &crate::dnd::dragged(), &queues, &categories);
            refresh();
        }
    });
    // `onCategoryReorderRequest`.
    window.on_category_moved({
        let (refresh, categories) = (refresh.clone(), categories.clone());
        move |from, to| {
            if let (Ok(from), Ok(to)) = (usize::try_from(from), usize::try_from(to)) {
                categories.reorder(from, to);
                refresh();
            }
        }
    });
    // `categoriesWidth` of `HomePageStateToPersist`.
    window.set_side_width(side_width(&config_dir));
    window.on_side_resized({
        let (weak, config_dir) = (window.as_weak(), config_dir.clone());
        move || {
            if let Some(w) = weak.upgrade() {
                save_side_width(&config_dir, w.get_side_width());
            }
        }
    });
    // `tableState.onPropChange`: the header and its menu.
    crate::table::attach(&window, &table, {
        let (table, refresh, config_dir) = (table.clone(), refresh.clone(), config_dir.clone());
        move || {
            table.borrow().save_downloads(&config_dir);
            refresh();
        }
    });
    // `changeAllSelection`: the header check box, Ctrl+A, Escape, a click on the empty list.
    window.on_select_all({
        let (checked, refresh, shown_ids) = (checked.clone(), refresh.clone(), shown_ids.clone());
        move |on| {
            *checked.borrow_mut() = if on {
                shown_ids.borrow().iter().copied().collect()
            } else {
                HashSet::new()
            };
            refresh();
        }
    });
    // `openFileOrShowProperties`: a finished download opens, an unfinished one shows its
    // progress (`openDownloadDialog`).
    window.on_row_double_clicked({
        let engine = engine.clone();
        move |id| {
            let Some(s) = engine.snapshot(id as u64) else {
                return;
            };
            if s.status == ItemStatus::Completed {
                crate::opener::open_file(&s);
            } else {
                crate::progress::open(id as u64);
            }
        }
    });
    // `shortcutManager` of the home window.
    window.on_shortcut({
        let weak = window.as_weak();
        move |key| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            match key.as_str() {
                "delete" => w.invoke_remove(),
                "escape" => w.invoke_select_all(false),
                "ctrl+a" => w.invoke_select_all(true),
                "ctrl+n" => crate::add::new_download(),
                "ctrl+v" => crate::add::new_download_from_clipboard(),
                "ctrl+c" => w.invoke_menu_action("copy-link".into()),
                "ctrl+q" => w.invoke_menu_action("exit".into()),
                "ctrl+o" => w.invoke_menu_action("ctx-open".into()),
                "ctrl+f" => w.invoke_menu_action("ctx-open-folder".into()),
                "ctrl+e" => w.invoke_menu_action("ctx-edit".into()),
                "ctrl+p" => w.invoke_pause(),
                "ctrl+r" => w.invoke_resume(),
                "ctrl+i" => w.invoke_menu_action("ctx-properties".into()),
                "ctrl+alt+s" => w.invoke_menu_action("settings".into()),
                _ => {}
            }
        }
    });
    let targets = {
        let checked = checked.clone();
        move || targets_of(&checked.borrow())
    };
    window.on_resume({
        let (targets, manual, runtime) = (targets.clone(), manual.clone(), runtime.clone());
        move || {
            for id in targets() {
                let manual = manual.clone();
                runtime.spawn(async move { manual.resume(id as u64) });
            }
        }
    });
    window.on_pause({
        let (targets, manual, runtime) = (targets.clone(), manual.clone(), runtime.clone());
        move || {
            for id in targets() {
                let manual = manual.clone();
                runtime.spawn(async move { manual.pause(id as u64).await });
            }
        }
    });
    // `requestDelete`: the prompt counts the finished and unfinished downloads; the ids wait
    // for its answer.
    let to_delete: Rc<RefCell<Vec<i64>>> = Rc::default();
    // Görevler > Sil: the ids of the line instead of the selection.
    let delete_request: Rc<RefCell<Option<Vec<i64>>>> = Rc::default();
    // The category of the open delete category prompt (`CategoryDeletePromptState`).
    let category_to_delete: Rc<std::cell::Cell<i64>> = Rc::new(std::cell::Cell::new(-1));
    window.on_side_context({
        let (weak, categories, queues) = (window.as_weak(), categories.clone(), queues.clone());
        move |key| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let folder = crate::add::shared()
                .map(|s| s.settings().default_download_folder)
                .unwrap_or_default();
            let (title, lines) = side_options(&key, &categories, &queues, &folder);
            w.set_ctx_title(title.into());
            w.set_ctx_items(ModelRc::from(Rc::new(VecModel::from(lines))));
        }
    });
    window.on_remove({
        let (targets, engine, weak) = (targets.clone(), engine.clone(), window.as_weak());
        let (to_delete, delete_request) = (to_delete.clone(), delete_request.clone());
        move || {
            let ids = delete_request.borrow_mut().take().unwrap_or_else(&targets);
            let Some(w) = weak.upgrade() else {
                return;
            };
            let list = engine.list();
            let finished = list
                .iter()
                .filter(|s| ids.contains(&(s.id as i64)) && s.status == ItemStatus::Completed)
                .count();
            let unfinished = list
                .iter()
                .filter(|s| ids.contains(&(s.id as i64)) && s.status != ItemStatus::Completed)
                .count();
            if finished + unfinished == 0 {
                return;
            }
            let (text, check) = delete_prompt_text(finished, unfinished);
            *to_delete.borrow_mut() = ids;
            show_prompt(
                &w,
                "delete",
                crate::tr::t("confirm_delete_download_items_title"),
                &text,
                check,
                crate::tr::t("delete"),
                true,
            );
        }
    });
    window.on_prompt_confirmed({
        let (engine, runtime, categories) = (engine.clone(), runtime.clone(), categories.clone());
        let (checked, to_delete) = (checked.clone(), to_delete.clone());
        let category_to_delete = category_to_delete.clone();
        move |kind, also_file| {
            let downloads = || -> Vec<crate::categories::CategoryItem> {
                engine
                    .list()
                    .into_iter()
                    .map(|s| crate::categories::CategoryItem {
                        id: i64::try_from(s.id).unwrap_or(i64::MAX),
                        file_name: s.name,
                        url: s.link,
                    })
                    .collect()
            };
            match kind.as_str() {
                // `ShowDeleteCategoryPrompt`: the category goes, its downloads stay.
                "delete-category" => categories.delete(category_to_delete.replace(-1)),
                // `onConfirmAutoCategorize`: the downloads in no category.
                "auto-categorize" => {
                    let placed: HashSet<i64> = categories
                        .all()
                        .iter()
                        .flat_map(|c| c.items.iter().copied())
                        .collect();
                    let loose: Vec<_> = downloads()
                        .into_iter()
                        .filter(|d| !placed.contains(&d.id))
                        .collect();
                    categories.auto_add(&loose);
                }
                // `onConfirmResetCategories`.
                "reset-categories" => {
                    let folder = crate::add::shared()
                        .map(|s| s.settings().default_download_folder)
                        .unwrap_or_default();
                    categories.reset(&folder, &downloads());
                }
                // `confirmDelete`: `removeDownload` with the check box for finished files.
                "delete" => {
                    for id in std::mem::take(&mut *to_delete.borrow_mut()) {
                        let engine = engine.clone();
                        runtime.spawn(async move { engine.remove(id as u64, also_file).await });
                        // `DownloadSystem.removeDownload`: out of its category too.
                        categories.remove_items(&[id]);
                    }
                    checked.borrow_mut().clear();
                }
                "exit" => {
                    let _ = slint::quit_event_loop();
                }
                _ => {}
            }
        }
    });
    window.on_stop_all({
        let (engine, manual, queues, runtime) = (
            engine.clone(),
            manual.clone(),
            queues.clone(),
            runtime.clone(),
        );
        move || {
            let (engine, manual, queues) = (engine.clone(), manual.clone(), queues.clone());
            runtime.spawn(async move { stop_anything(&engine, &manual, &queues).await });
        }
    });
    window.on_start_queue({
        let (queues, runtime) = (queues.clone(), runtime.clone());
        move || {
            let queues = queues.clone();
            runtime.spawn(async move { queues.start_queue(MAIN_QUEUE_ID) });
        }
    });
    window.on_stop_queue({
        let (queues, runtime) = (queues.clone(), runtime.clone());
        move || {
            let queues = queues.clone();
            runtime.spawn(async move { queues.stop_queue(MAIN_QUEUE_ID).await });
        }
    });

    // The custom title bar (no system frame, as the Kotlin window).
    window.on_drag_window({
        let weak = window.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                use slint::winit_030::WinitWindowAccessor;
                w.window().with_winit_window(|winit| {
                    let _ = winit.drag_window();
                });
            }
        }
    });
    window.on_minimize_window({
        let weak = window.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                w.window().set_minimized(true);
            }
        }
    });
    window.on_maximize_window({
        let weak = window.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                let maximized = !w.window().is_maximized();
                w.window().set_maximized(maximized);
                w.set_window_maximized(maximized);
            }
        }
    });
    // `closeHome`: the app goes on in the tray. Without the icon Kotlin goes on unseen; here it
    // exits, after asking when downloads run.
    window.on_close_window({
        let weak = window.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                if tray_shown() {
                    let _ = w.hide();
                } else {
                    w.invoke_menu_action("exit".into());
                }
            }
        }
    });
    // Alt+F4 and the task bar close it the same way.
    window.window().on_close_requested({
        let weak = window.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                w.invoke_close_window();
            }
            slint::CloseRequestResponse::KeepWindowShown
        }
    });
    // `isWindowFocused` and the maximized state (also after a snap) as winit reports them.
    {
        use slint::winit_030::winit::event::WindowEvent;
        use slint::winit_030::{EventResult, WinitWindowAccessor};
        let weak = window.as_weak();
        let mut filter = window_filter({
            let weak = window.as_weak();
            move |blur| {
                if let Some(w) = weak.upgrade() {
                    w.global::<Theme>().set_blur(blur);
                }
            }
        });
        window.window().on_winit_window_event(move |w, e| {
            // One filter per window: this one replaces the one of `translate`.
            if let EventResult::PreventDefault = filter(w, e) {
                return EventResult::PreventDefault;
            }
            if let Some(main) = weak.upgrade() {
                match e {
                    WindowEvent::Focused(on) => main.set_window_active(*on),
                    WindowEvent::Resized(size) => {
                        main.set_window_maximized(w.is_maximized());
                        // No `Focused` comes while the window never had the focus.
                        main.set_window_active(
                            w.with_winit_window(|ww| ww.has_focus()).unwrap_or(true),
                        );
                        // `shouldMergeTopBarWithTitleBar`: wider than 700 dp.
                        main.set_wide(f64::from(size.width) / f64::from(w.scale_factor()) > 700.0);
                    }
                    _ => {}
                }
            }
            EventResult::Propagate
        });
    }
    window.set_merge_top_bar(crate::settings::flag_at(
        &config_dir,
        "mergeTopBarWithTitleBar",
    ));
    window.set_show_icon_labels(crate::settings::flag_at(&config_dir, "showIconLabels"));
    MAIN.with(|m| *m.borrow_mut() = Some(window.as_weak()));

    // The menu bar.
    window.on_fill_menu({
        let (weak, queues, categories) = (window.as_weak(), queues.clone(), categories.clone());
        move |index| {
            if let Some(w) = weak.upgrade() {
                let lines = with_enabled_submenus(
                    top_menu(index, w.get_can_stop_all()),
                    &queues,
                    &categories,
                );
                w.set_menu1(ModelRc::from(Rc::new(VecModel::from(lines))));
            }
        }
    });
    window.on_open_submenu({
        let (weak, queues, categories) = (window.as_weak(), queues.clone(), categories.clone());
        move |level, id| {
            if let Some(w) = weak.upgrade() {
                let lines = ModelRc::from(Rc::new(VecModel::from(with_enabled_submenus(
                    sub_menu(&id, &queues, &categories),
                    &queues,
                    &categories,
                ))));
                if level == 1 {
                    w.set_menu2(lines);
                } else {
                    w.set_menu3(lines);
                }
            }
        }
    });
    // The download options of a right click: the row joins the selection unless it is in it
    // already (`onRequestOpenDownloadItemOption`).
    let context_main: Rc<Cell<i64>> = Rc::new(Cell::new(-1));
    window.on_row_context({
        let (weak, engine, checked, main) = (
            window.as_weak(),
            engine.clone(),
            checked.clone(),
            context_main.clone(),
        );
        let (queues, categories, refresh) = (queues.clone(), categories.clone(), refresh.clone());
        let last_selected = last_selected.clone();
        move |id| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let id = i64::from(id);
            if !checked.borrow().contains(&id) {
                *checked.borrow_mut() = HashSet::from([id]);
                last_selected.set(Some(id));
            }
            main.set(id);
            let list = engine.list();
            let targets = targets_of(&checked.borrow());
            let selected: Vec<&Snapshot> = list
                .iter()
                .filter(|s| targets.contains(&(s.id as i64)))
                .collect();
            let Some(main_item) = list.iter().find(|s| s.id as i64 == id) else {
                return;
            };
            let title = if selected.len() == 1 {
                main_item.name.clone()
            } else {
                crate::tr::tf(
                    "n_items_selected",
                    &[("count", &selected.len().to_string())],
                )
            };
            let lines =
                with_enabled_submenus(download_options(main_item, &selected), &queues, &categories);
            w.set_ctx_title(title.into());
            w.set_ctx_items(ModelRc::from(Rc::new(VecModel::from(lines))));
            refresh();
        }
    });

    window.on_menu_action({
        let (weak, engine, queues, runtime) = (
            window.as_weak(),
            engine.clone(),
            queues.clone(),
            runtime.clone(),
        );
        let (manual, categories, checked, main) = (
            manual.clone(),
            categories.clone(),
            checked.clone(),
            context_main.clone(),
        );
        let delete_request = delete_request.clone();
        let category_to_delete = category_to_delete.clone();
        move |id| {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let targets = targets_of(&checked.borrow());
            let list = engine.list();
            let picked: Vec<&Snapshot> = list
                .iter()
                .filter(|s| targets.contains(&(s.id as i64)))
                .collect();
            // `defaultItem`: the row of the right click, else the first of the selection.
            let main_item = list
                .iter()
                .find(|s| s.id as i64 == main.get() && targets.contains(&main.get()))
                .or_else(|| {
                    list.iter()
                        .find(|s| targets.first() == Some(&(s.id as i64)))
                });
            match id.as_str() {
                "ctx-open" => {
                    if let Some(s) = main_item {
                        crate::opener::open_finished_file(s);
                    }
                }
                "ctx-open-with" => {
                    if let Some(s) = main_item {
                        crate::opener::open_finished_with(s);
                    }
                }
                "ctx-open-folder" => {
                    if let Some(s) = main_item {
                        crate::opener::open_folder(s);
                    }
                }
                "ctx-resume" => {
                    for s in picked.iter().filter(|s| resumable(s)) {
                        let (manual, id) = (manual.clone(), s.id);
                        runtime.spawn(async move { manual.resume(id) });
                    }
                }
                "ctx-pause" => {
                    for s in picked.iter().filter(|s| pausable(s)) {
                        let (manual, id) = (manual.clone(), s.id);
                        runtime.spawn(async move { manual.pause(id).await });
                    }
                }
                "ctx-delete" => w.invoke_remove(),
                // `editDownloadAction`: not while it runs.
                "ctx-edit" => {
                    if let Some(s) = main_item.filter(|s| !pausable(s)) {
                        crate::edit::open(s.id);
                    }
                }
                // `fileChecksumAction`: when one of the selection is finished.
                "ctx-checksum" => {
                    if picked.iter().any(|s| s.status == ItemStatus::Completed) {
                        crate::checksum::open(picked.iter().map(|s| s.id).collect());
                    }
                }
                // `openDownloadDialogAction`.
                "ctx-properties" => {
                    if let Some(s) = main_item {
                        crate::progress::open(s.id);
                    }
                }
                // `restartDownloadAction`: reset, then resume as the user.
                "ctx-restart" => {
                    for s in &picked {
                        let (engine, manual, id) = (engine.clone(), manual.clone(), s.id);
                        runtime.spawn(async move {
                            engine.reset(id).await;
                            manual.resume(id);
                        });
                    }
                }
                #[cfg(windows)]
                "copy-link" => {
                    let links: Vec<&str> = picked.iter().map(|s| s.link.as_str()).collect();
                    crate::shell::copy_text(&links.join("\r\n"));
                }
                // `copyDownloadCredentialsAsJsonAction` and `...AsCurlAction`.
                #[cfg(windows)]
                "copy-json" | "copy-curl" => {
                    let ids: Vec<u64> = picked.iter().map(|s| s.id).collect();
                    let items = crate::share::credentials_of(&engine, &ids);
                    crate::shell::copy_text(&if id.as_str() == "copy-json" {
                        crate::share::credentials_json(&items)
                    } else {
                        crate::share::curl_commands(&items)
                    });
                }
                "copy-qr" => {
                    let ids: Vec<u64> = picked.iter().map(|s| s.id).collect();
                    crate::share::open_qr(&engine, &ids);
                }
                _ => {}
            }
            if let Some(queue) = id
                .strip_prefix("move-queue:")
                .and_then(|q| q.parse::<i64>().ok())
            {
                for s in &picked {
                    let _ = queues.add_to_queue(queue, s.id);
                }
            } else if let Some(category) = id
                .strip_prefix("move-category:")
                .and_then(|c| c.parse::<i64>().ok())
            {
                categories.add_items(category, &targets);
            } else if let Some(queue) = id
                .strip_prefix("queue-start:")
                .and_then(|q| q.parse::<i64>().ok())
            {
                let queues = queues.clone();
                runtime.spawn(async move { queues.start_queue(queue) });
            } else if let Some(queue) = id
                .strip_prefix("queue-stop:")
                .and_then(|q| q.parse::<i64>().ok())
            {
                let queues = queues.clone();
                runtime.spawn(async move { queues.stop_queue(queue).await });
            } else if id == "new-download" {
                crate::add::new_download();
            } else if id == "settings" {
                crate::settings::open();
            } else if id == "batch-download" {
                crate::batch::open();
            } else if id == "check-update" {
                crate::updater::check();
            } else if id == "about" {
                crate::about::open();
            } else if id == "licenses" {
                crate::credits::open_libraries();
            } else if id == "translators" {
                crate::credits::open_translators();
            } else if let Some(url) = crate::about::links::for_menu(&id) {
                crate::shell::open_url(url);
            } else if id == "per-host-settings" {
                crate::per_host_window::open();
            } else if id == "import-clipboard" {
                crate::add::new_download_from_clipboard();
            } else if let Some(action) = id.strip_prefix("side-") {
                side_action(
                    &w,
                    action,
                    &categories,
                    &queues,
                    &runtime,
                    &category_to_delete,
                );
            } else if let Some(ids) = delete_ids(&id, &list, &engine) {
                // Görevler > Sil: `requestDelete` of the line's downloads.
                if !ids.is_empty() {
                    *delete_request.borrow_mut() = Some(ids);
                    w.invoke_remove();
                }
            } else if id == "stop-all" {
                w.invoke_stop_all();
            } else if id == "exit" {
                // `requestExitApp`: with downloads running, the user confirms first.
                if engine.list().iter().any(running) {
                    // The question is in the home window.
                    open_home();
                    show_prompt(
                        &w,
                        "exit",
                        crate::tr::t("confirm_exit"),
                        crate::tr::t("confirm_exit_description"),
                        "",
                        crate::tr::t("ok"),
                        false,
                    );
                } else {
                    let _ = slint::quit_event_loop();
                }
            }
        }
    });
    // A server that failed before there was a UI to tell it.
    slint::Timer::single_shot(Duration::ZERO, crate::api_server::show_failures);
    #[cfg(windows)]
    if let Some(shared) = crate::add::shared() {
        crate::tray::apply(&shared);
    }
    if !background || !tray_shown() {
        // A start with the system has no icon to open the window with: it waits minimized.
        window.window().set_minimized(background);
        window.show()?;
        // The native window exists only once the event loop has run.
        #[cfg(windows)]
        slint::Timer::single_shot(Duration::from_millis(30), || {
            if let Some(w) = main_window() {
                crate::dnd::register(&w);
            }
        });
        if !background {
            crate::updater::home_opened();
        }
    }
    slint::run_event_loop_until_quit()?;
    #[cfg(windows)]
    crate::tray::remove();
    window.hide()
}

/// Downloads dropped on a row of the side bar, by its key.
fn drop_items(key: &str, ids: &[i64], queues: &QueueManager, categories: &CategoryManager) {
    if let Some(category) = key.strip_prefix("cat:").and_then(|c| c.parse().ok()) {
        categories.add_items(category, ids);
    } else if let Some(queue) = key.strip_prefix("queue:").and_then(|q| q.parse().ok()) {
        for id in ids.iter().filter_map(|id| u64::try_from(*id).ok()) {
            let _ = queues.add_to_queue(queue, id);
        }
    }
}

/// A line of the side bar options (`side_options`), without its `side-` prefix.
fn side_action(
    w: &MainWindow,
    action: &str,
    categories: &CategoryManager,
    queues: &Arc<QueueManager>,
    runtime: &tokio::runtime::Handle,
    category_to_delete: &std::cell::Cell<i64>,
) {
    let (name, id) = action
        .split_once(':')
        .map_or((action, -1), |(n, i)| (n, i.parse::<i64>().unwrap_or(-1)));
    match name {
        "cat-edit" => {
            if let Some(shared) = crate::add::shared() {
                crate::category_window::open(shared, id);
            }
        }
        "cat-open" => {
            if let Some(path) = categories
                .get(id)
                .and_then(|c| c.download_path().map(str::to_string))
            {
                #[cfg(windows)]
                let _ = crate::shell::open_folder(std::path::Path::new(&path));
                #[cfg(not(windows))]
                let _ = path;
            }
        }
        "cat-delete" => {
            if let Some(c) = categories.get(id) {
                category_to_delete.set(id);
                show_prompt(
                    w,
                    "delete-category",
                    &crate::tr::tf("confirm_delete_category_item_title", &[("name", &c.name)]),
                    &format!(
                        "{}\n\n{}",
                        crate::tr::tf(
                            "confirm_delete_category_item_description",
                            &[("value", &c.name)]
                        ),
                        crate::tr::t("your_download_will_not_be_deleted")
                    ),
                    "",
                    crate::tr::t("delete"),
                    true,
                );
            }
        }
        "cat-add" => {
            if let Some(shared) = crate::add::shared() {
                crate::category_window::open_new(shared);
            }
        }
        "cat-auto" => show_prompt(
            w,
            "auto-categorize",
            crate::tr::t("confirm_auto_categorize_downloads_title"),
            crate::tr::t("confirm_auto_categorize_downloads_description"),
            "",
            crate::tr::t("ok"),
            false,
        ),
        "cat-reset" => show_prompt(
            w,
            "reset-categories",
            crate::tr::t("confirm_reset_to_default_categories_title"),
            crate::tr::t("confirm_reset_to_default_categories_description"),
            "",
            crate::tr::t("ok"),
            false,
        ),
        "queue-start" => {
            let queues = queues.clone();
            runtime.spawn(async move { queues.start_queue(id) });
        }
        "queue-stop" => {
            let queues = queues.clone();
            runtime.spawn(async move { queues.stop_queue(id).await });
        }
        "queue-edit" => crate::queues::open(Some(id)),
        // `deleteQueue`: no prompt in Kotlin.
        "queue-delete" => queues.delete_queue(id),
        "queue-clear" => {
            if let Ok(q) = queues.get(id) {
                q.clear();
            }
        }
        "queue-add" => crate::queues::open_new_queue(),
        _ => {}
    }
}

/// `CategoryActions.menu` and `QueueActions.menu` of a side bar row: the title and the lines.
fn side_options(
    key: &str,
    categories: &CategoryManager,
    queues: &QueueManager,
    download_folder: &std::path::Path,
) -> (String, Vec<MenuEntry>) {
    let with = |enabled: bool, line: MenuEntry| MenuEntry { enabled, ..line };
    if key == "queues" || key.starts_with("queue:") {
        let queue = key
            .strip_prefix("queue:")
            .and_then(|q| q.parse::<i64>().ok())
            .and_then(|id| queues.get(id).ok());
        let id = queue.as_ref().map_or(-1, |q| q.id);
        let active = queue.as_ref().is_some_and(|q| q.is_active());
        let title = queue
            .as_ref()
            .map_or_else(|| crate::tr::t("queues").to_string(), |q| q.model().name);
        let lines = vec![
            with(
                queue.is_some() && !active,
                entry(
                    &format!("side-queue-start:{id}"),
                    crate::tr::t("start_queue"),
                    Some(("QueueStart", true)),
                    "",
                ),
            ),
            with(
                active,
                entry(
                    &format!("side-queue-stop:{id}"),
                    crate::tr::t("stop_queue"),
                    Some(("QueueStop", true)),
                    "",
                ),
            ),
            separator(),
            with(
                queue.is_some(),
                entry(
                    &format!("side-queue-edit:{id}"),
                    crate::tr::t("edit"),
                    Some(("Settings", true)),
                    "",
                ),
            ),
            with(
                queue.is_some() && id != MAIN_QUEUE_ID,
                entry(
                    &format!("side-queue-delete:{id}"),
                    crate::tr::t("delete"),
                    Some(("Delete", true)),
                    "",
                ),
            ),
            with(
                queue.is_some(),
                entry(
                    &format!("side-queue-clear:{id}"),
                    crate::tr::t("clear_queue_items"),
                    Some(("Clear", true)),
                    "",
                ),
            ),
            separator(),
            entry(
                "side-queue-add",
                crate::tr::t("add_new_queue"),
                Some(("Plus", true)),
                "",
            ),
        ];
        return (title, lines);
    }
    let category = key
        .strip_prefix("cat:")
        .and_then(|c| c.parse::<i64>().ok())
        .and_then(|id| categories.get(id));
    let id = category.as_ref().map_or(-1, |c| c.id);
    let title = category.as_ref().map_or_else(
        || crate::tr::t("categories").to_string(),
        |c| c.name.clone(),
    );
    let lines = vec![
        with(
            category.is_some(),
            entry(
                &format!("side-cat-edit:{id}"),
                crate::tr::t("edit_category"),
                Some(("Settings", true)),
                "",
            ),
        ),
        with(
            category.as_ref().is_some_and(|c| c.use_path),
            entry(
                &format!("side-cat-open:{id}"),
                crate::tr::t("open_folder"),
                Some(("Folder", true)),
                "",
            ),
        ),
        with(
            category.is_some(),
            entry(
                &format!("side-cat-delete:{id}"),
                crate::tr::t("delete_category"),
                Some(("Delete", true)),
                "",
            ),
        ),
        separator(),
        entry(
            "side-cat-add",
            crate::tr::t("add_category"),
            Some(("Plus", true)),
            "",
        ),
        separator(),
        entry(
            "side-cat-auto",
            crate::tr::t("auto_categorize_downloads"),
            Some(("Refresh", true)),
            "",
        ),
        with(
            !categories.is_default(download_folder),
            entry(
                "side-cat-reset",
                crate::tr::t("restore_defaults"),
                Some(("Undo", true)),
                "",
            ),
        ),
    ];
    (title, lines)
}

/// The downloads of a line of Görevler > Sil (`HomeComponent`): `None` for another menu id.
fn delete_ids(id: &str, list: &[Snapshot], engine: &Engine) -> Option<Vec<i64>> {
    let finished = |s: &&Snapshot| s.status == ItemStatus::Completed;
    let picked: Vec<&Snapshot> = match id {
        // `getListOfDownloadThatMissingFileOrHaveNotProgress`: a finished download, or an
        // unfinished one with progress, whose file is not there. Kotlin looks only at the
        // output file, which an unfinished download does not have yet (it writes the
        // `.part` file or HLS segments), so every started download counted as missing; the
        // port looks at those too.
        "delete-missing" => list
            .iter()
            .filter(|s| {
                let output = s.output_file();
                if finished(s) {
                    !output.exists()
                } else {
                    s.downloaded > 0 && !output.exists() && !engine.has_partial_data(s.id)
                }
            })
            .collect(),
        "delete-finished" => list.iter().filter(finished).collect(),
        "delete-unfinished" => list.iter().filter(|s| !finished(s)).collect(),
        // `getAllDownloadIds`: the unfinished first, then the finished.
        "delete-all" => list
            .iter()
            .filter(|s| !finished(s))
            .chain(list.iter().filter(finished))
            .collect(),
        _ => return None,
    };
    Some(picked.iter().map(|s| s.id as i64).collect())
}

/// The texts of `ShowDeletePrompts`: the description and, with finished downloads, the check
/// box to delete their files too.
fn delete_prompt_text(finished: usize, unfinished: usize) -> (String, &'static str) {
    let text = if finished > 0 && unfinished > 0 {
        crate::tr::tf(
            "confirm_delete_download_finished_and_unfinished_items_description",
            &[
                ("finishedCount", &finished.to_string()),
                ("unfinishedCount", &unfinished.to_string()),
            ],
        )
    } else if unfinished > 0 {
        crate::tr::tf(
            "confirm_delete_download_unfinished_items_description",
            &[("count", &unfinished.to_string())],
        )
    } else {
        crate::tr::tf(
            "confirm_delete_download_items_description",
            &[("count", &finished.to_string())],
        )
    };
    let check = if finished > 0 {
        crate::tr::t("also_delete_file_from_disk")
    } else {
        ""
    };
    (text, check)
}

/// Opens the prompt of `kind`; `prompt-confirmed` gets the kind and the check box.
fn show_prompt(
    w: &MainWindow,
    kind: &str,
    title: &str,
    text: &str,
    check: &str,
    confirm: &str,
    danger: bool,
) {
    w.set_prompt_kind(kind.into());
    w.set_prompt_title(title.into());
    w.set_prompt_text(text.into());
    w.set_prompt_check_text(check.into());
    w.set_prompt_checked(false);
    w.set_prompt_confirm(confirm.into());
    w.set_prompt_danger(danger);
    w.set_prompt_open(true);
}

/// `HomePageStateToPersist.categoriesWidth` within `CATEGORIES_SIZE_RANGE`.
fn side_width(config: &std::path::Path) -> f32 {
    crate::add::page_states(config)
        .get("home")
        .and_then(|h| h.get("categoriesWidth")?.as_f64())
        .map_or(185.0, |w| (w as f32).clamp(0.0, 500.0))
}

fn save_side_width(config: &std::path::Path, width: f32) {
    crate::add::edit_home_state(config, |home| {
        home["categoriesWidth"] = crate::add::float_json(width);
    });
}

/// Writes the changed rows of a model of the same length, else all of them.
pub(crate) fn sync_rows<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    use slint::Model;
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (i, row) in rows.into_iter().enumerate() {
        if model.row_data(i).as_ref() != Some(&row) {
            model.set_row_data(i, row);
        }
    }
}

/// What the toolbar acts on: the selection (`selectionList`).
fn targets_of(checked: &HashSet<i64>) -> Vec<i64> {
    let mut ids: Vec<i64> = checked.iter().copied().collect();
    ids.sort_unstable();
    ids
}

/// The size of the footer as value and unit (`FooterItem`): `1.91`, `MiB`.
fn split_size(bytes: i64) -> (String, String) {
    let text = human_size(bytes.max(0));
    match text.rsplit_once(' ') {
        Some((v, u)) => (v.to_string(), u.to_string()),
        None => (text, String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every icon is in the exe and draws; an installed app has no `ui/icons` folder.
    #[test]
    fn icons_are_in_the_exe() {
        assert!(ICONS.is_sorted_by_key(|(name, _)| *name));
        for (name, _) in ICONS {
            assert!(icon(name).size().width > 0, "{name}");
        }
        for (_, file) in CATEGORY_ICONS {
            assert!(icon(file).size().width > 0, "{file}");
        }
        assert_eq!(icon("Folder"), icon("Folder"));
        assert_eq!(icon("no such icon").size().width, 0);
    }

    #[test]
    fn status_cells_show_the_percent_and_their_bar() {
        use crate::sort::tests::item;
        use atlas_engine::DownloadError;
        let cell = |status, job, downloaded, waits| {
            let s = item(1, "a", status, job, 200, downloaded);
            let c = super::status(&s, waits);
            (c.text, c.kind, c.bar, c.progress)
        };
        let row = |text: &str, kind, bar, progress| (text.to_string(), kind, bar, progress);
        use ItemStatus as I;
        use JobStatus as J;
        assert_eq!(cell(I::Added, J::Idle, 0, false), row("Eklendi", 0, 0, 0.0));
        assert_eq!(
            cell(I::Added, J::Idle, 0, true),
            row("Bekleniyor", 0, 0, 0.0)
        );
        assert_eq!(
            cell(I::Paused, J::Idle, 100, false),
            row("50% Duraklatıldı", 0, 2, 0.5)
        );
        assert_eq!(
            cell(I::Paused, J::Canceled(DownloadError::Cancelled), 100, true),
            row("50% Bekleniyor", 0, 2, 0.5)
        );
        assert_eq!(
            cell(I::Downloading, J::Downloading, 101, false),
            row("50% İndiriliyor", 0, 1, 0.5)
        );
        assert_eq!(cell(I::Error, J::Idle, 0, false), row("Hata", 2, 3, 0.0));
        let mut s = item(1, "a", I::Downloading, J::PreparingFile, 200, 0);
        s.prepare_percent = Some(30);
        let c = super::status(&s, false);
        assert_eq!((c.bar, c.progress), (4, 0.3));
        s.downloaded = 10;
        s.prepare_percent = None;
        assert!(super::status(&s, false).text.starts_with(".% "));
        assert_eq!(cell(I::Completed, J::Finished, 200, false).2, 0);
    }

    /// `stopAnything` with a running queue: its next download must not start.
    #[test]
    fn stop_anything_stops_the_queues_too() {
        use std::io::{Read, Write};
        // Every answer stalls after its first bytes.
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for mut s in listener.incoming().flatten() {
                let _ = s.read(&mut [0u8; 4096]);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1048576\r\n\r\nfirst");
                open.push(s);
            }
        });
        let work = std::env::temp_dir().join(format!("atlas-stop-all-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let _inside = rt.enter();
        let engine = Engine::new(atlas_engine::Settings::new(work.join("data")));
        let queues = QueueManager::boot(engine.clone(), &work.join("db"));
        let manual = ManualQueue::boot(engine.clone(), 3);
        let queue = queues.get(MAIN_QUEUE_ID).unwrap();
        queue.set_max_concurrent(&engine, 1);
        for name in ["a.bin", "b.bin", "c.bin"] {
            let id = engine
                .add(atlas_engine::NewDownload {
                    kind: atlas_engine::Kind::Http,
                    credentials: atlas_engine::Credentials::new(format!(
                        "http://127.0.0.1:{port}/{name}"
                    )),
                    folder: work.join("out"),
                    name: Some(name.into()),
                })
                .unwrap();
            queues.add_to_queue(MAIN_QUEUE_ID, id).unwrap();
        }
        assert!(!can_stop_all(&engine, &queues));
        queues.start_queue(MAIN_QUEUE_ID).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !engine.list().iter().any(running) {
            assert!(std::time::Instant::now() < deadline, "nothing started");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(can_stop_all(&engine, &queues));
        rt.block_on(stop_anything(&engine, &manual, &queues));
        std::thread::sleep(Duration::from_millis(500));
        assert!(!queue.is_active());
        assert!(!engine.list().iter().any(running));
        assert!(!can_stop_all(&engine, &queues));
        rt.block_on(engine.shutdown());
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(300_000), "292.97 KiB");
        assert_eq!(human_size(2_000_000), "1.91 MiB");
        assert_eq!(human_size(65_536), "64 KiB");
        assert_eq!(human_size(1_000_000), "976.56 KiB");
        assert_eq!(human_size(-1), "Bilinmiyor");
    }

    #[test]
    fn the_side_bar_width_is_saved_beside_the_list() {
        let dir = std::env::temp_dir().join(format!("atlas-side-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("pageStatesStorage.json");
        let _ = std::fs::remove_file(&file);
        assert_eq!(side_width(&dir), 185.0);
        crate::table::TableState::downloads(&dir).save_downloads(&dir);
        save_side_width(&dir, 240.3);
        assert_eq!(side_width(&dir), 240.3);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"categoriesWidth\": 240.3"), "{text}");
        assert!(text.contains("\"visibleCells\""), "{text}");
        std::fs::write(&file, r#"{"home":{"categoriesWidth":9000}}"#).unwrap();
        assert_eq!(side_width(&dir), 500.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
