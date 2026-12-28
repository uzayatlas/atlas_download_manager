//! The new download windows of the Slint UI (ADR-003): `EnterNewURLPage` (Yeni İndirme) and
//! `AddDownloadPage` for one HTTP download (`BaseAddSingleDownloadComponent`,
//! `NewDownloadUiChecker`, `HttpLinkChecker`). New code drawn after the Kotlin windows, checked
//! against them by hand.
//!
//! The windows live on the UI thread; the link check runs on the tokio runtime and comes back
//! through `slint::invoke_from_event_loop`, found again by the dialog's number.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use atlas_engine::http::{Credentials, ResponseInfo};
use atlas_engine::manual::ManualQueue;
use atlas_engine::queue::QueueManager;
use atlas_engine::{DownloadError, Engine, ItemStatus, names};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::categories::{Category, CategoryManager};
use crate::integration;
use crate::ui::{AddDownloadWindow, Choice, EnterUrlWindow, ExtraConfigWindow, SolutionsWindow};

/// What the windows need from the app.
pub struct Shared {
    pub engine: Engine,
    pub queues: Arc<QueueManager>,
    pub categories: Arc<CategoryManager>,
    pub manual: Arc<ManualQueue>,
    pub runtime: tokio::runtime::Handle,
    pub config_dir: PathBuf,
}

impl Shared {
    /// `config/appSettings.json` as it is now: the settings window writes it while windows
    /// stay open.
    pub fn settings(&self) -> integration::Settings {
        integration::Settings::load(&self.config_dir)
    }

    /// `appRepository.saveLocation`.
    pub fn save_location(&self) -> PathBuf {
        integration::save_location(&self.settings().default_download_folder)
    }
}

/// A download to add, as the browser or the link window gives it.
#[derive(Debug, Clone, Default)]
pub struct Source {
    pub link: String,
    pub headers: BTreeMap<String, String>,
    pub download_page: Option<String>,
    pub suggested_name: Option<String>,
    /// `HLSDownloadCredentials`: the link is a playlist (`HLSDownloaderInUi`).
    pub hls: bool,
    /// The credentials of the extra settings (`username`, `password`, `userAgent`).
    pub username: Option<String>,
    pub password: Option<String>,
    pub user_agent: Option<String>,
}

impl Source {
    /// The user name, password, user agent and download page of the extra settings.
    pub fn texts(&self) -> [Option<&str>; 4] {
        [
            self.username.as_deref(),
            self.password.as_deref(),
            self.user_agent.as_deref(),
            self.download_page.as_deref(),
        ]
    }

    /// One of the `texts`, by its place, as the extra settings change it.
    pub fn set_text(&mut self, which: i32, text: String) {
        match which {
            0 => self.username = Some(text).filter(|t| !t.trim().is_empty()),
            1 => self.password = Some(text).filter(|t| !t.trim().is_empty()),
            2 => self.user_agent = Some(text).filter(|t| !t.is_empty()),
            _ => self.download_page = Some(text).filter(|t| !t.is_empty()),
        }
    }

    /// What the link check sends.
    pub fn credentials(&self) -> Credentials {
        let mut credentials = Credentials::new(self.link.clone());
        credentials.headers = self.headers.clone().into_iter().collect();
        credentials.download_page = self.download_page.clone();
        credentials.username = self.username.clone();
        credentials.password = self.password.clone();
        credentials.user_agent = self.user_agent.clone();
        credentials
    }
}

/// `CanAddResult`; `None` while it is computed again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanAdd {
    InvalidUrl,
    InvalidFileName,
    Exists(u64),
    CantWrite,
    Yes,
}

/// `OnDuplicateStrategy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Strategy {
    AddNumbered,
    Override,
}

/// `HttpUrlUtils.isValidUrl` as OkHttp's `HttpUrl` sees it: an http or https URL with a host.
pub fn is_valid_url(link: &str) -> bool {
    url::Url::parse(link.trim()).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| !h.is_empty())
    })
}

/// `FileUtilsBase.canUseThisAsFolder`: the nearest existing folder up the path is a folder.
pub fn can_use_as_folder(folder: &Path) -> bool {
    if folder.as_os_str().is_empty() {
        return false;
    }
    let mut current = Some(folder);
    while let Some(path) = current {
        if path.exists() {
            return path.is_dir();
        }
        current = path.parent();
    }
    false
}

/// `java.io.File.equals` on Windows: the paths compared without case.
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    let (a, b) = (a.to_string_lossy(), b.to_string_lossy());
    if cfg!(windows) {
        a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}

/// `NewDownloadChecker.validate`: the link, the name, a download with the same file, then the
/// folder. `downloads` are the existing ids with their files.
pub fn validate(link: &str, name: &str, folder: &str, downloads: &[(u64, PathBuf)]) -> CanAdd {
    if !is_valid_url(link) {
        return CanAdd::InvalidUrl;
    }
    if !names::is_valid_file_name(name) {
        return CanAdd::InvalidFileName;
    }
    let file = Path::new(folder).join(name);
    if let Some((id, _)) = downloads.iter().find(|(_, f)| same_path(f, &file)) {
        return CanAdd::Exists(*id);
    }
    if !can_use_as_folder(Path::new(folder)) {
        return CanAdd::CantWrite;
    }
    CanAdd::Yes
}

/// `FilenameFixer.fix` on Windows: the characters a file name cannot hold become `_`.
pub fn fix_file_name(name: &str) -> String {
    name.chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect()
}

/// The name a link check suggests (`HttpLinkChecker.updateNameAndLength`): the server's name,
/// else the link's. Kotlin fixes only the link's (`?.let(FilenameFixer::fix)` binds to it), so
/// a `Content-Disposition` name with `:` gave an invalid name; both are fixed here.
pub fn suggested_name(info: Option<&ResponseInfo>, link: &str) -> Option<String> {
    info.and_then(ResponseInfo::file_name)
        .or_else(|| names::extract_name_from_link(link))
        .map(|n| fix_file_name(&n))
}

/// The name after a link check (`infoUpdated`). Kotlin's `HLSLinkChecker` keeps its name in a
/// flow the window never reads: a stream keeps the name it came with (the browser extension's,
/// from the title of the page), and Kotlin left it empty without one. Here it then gets the
/// link's name, as HTTP does.
pub fn checked_name(info: Option<&ResponseInfo>, source: &Source) -> Option<String> {
    let given = source.suggested_name.as_deref().filter(|n| !n.is_empty());
    match given {
        Some(name) if source.hls => Some(fix_file_name(name)),
        _ => suggested_name(info, &source.link),
    }
}

/// `StringUrlExtractor.extract` for the clipboard: the http(s) links in the text.
pub fn links_in(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| w.trim_matches(|c: char| matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | ',')))
        .filter(|w| (w.starts_with("http://") || w.starts_with("https://")) && is_valid_url(w))
        .map(str::to_string)
        .collect()
}

/// `convertDurationToHumanReadable`: whole seconds as `mm:ss`, or `hh:mm:ss` from an hour.
pub fn duration_text(seconds: f64) -> String {
    let total = seconds.round() as i64;
    let (hours, minutes, seconds) = (total / 3600, (total / 60) % 60, total % 60);
    if hours > 0 {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// `toSingleLine`: line breaks dropped.
fn single_line(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, '\r' | '\n')).collect()
}

fn image(name: &str) -> slint::Image {
    crate::ui::icon(name)
}

/// `FileIconProviderUsingCategoryIcons`: the icon of the first category that takes the name,
/// else the plain file.
pub(crate) fn file_icon(categories: &[Category], name: &str) -> slint::Image {
    categories
        .iter()
        .find(|c| !c.accepted_file_types.is_empty() && c.accept_file_name(name))
        .map_or_else(|| image("File"), |c| crate::ui::category_icon(&c.icon))
}

/// `pageStatesStorage.json` → `global.lastSavedLocations`.
pub(crate) fn last_locations(config: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(config.join("pageStatesStorage.json")).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("global")?
                .get("lastSavedLocations")?
                .as_array()
                .cloned()
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

pub(crate) fn save_last_locations(config: &Path, locations: &[String]) {
    edit_page_states(config, |root| {
        if !root.get("global").is_some_and(serde_json::Value::is_object) {
            root["global"] = serde_json::json!({});
        }
        root["global"]["lastSavedLocations"] = serde_json::json!(locations);
    });
}

/// Changes `pageStatesStorage.json` in place, keeping the keys `edit` does not touch.
pub(crate) fn edit_page_states(config: &Path, edit: impl FnOnce(&mut serde_json::Value)) {
    let path = config.join("pageStatesStorage.json");
    let mut root = page_states(config);
    edit(&mut root);
    if let Ok(text) = serde_json::to_string_pretty(&root) {
        let _ = std::fs::write(path, text);
    }
}

/// `pageStatesStorage.json`, an empty object without a readable one.
pub(crate) fn page_states(config: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(config.join("pageStatesStorage.json")).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}))
}

/// Changes the `home` object (`HomePageStateToPersist`) of `pageStatesStorage.json`.
pub(crate) fn edit_home_state(config: &Path, edit: impl FnOnce(&mut serde_json::Value)) {
    edit_page_states(config, |root| {
        if !root.get("home").is_some_and(serde_json::Value::is_object) {
            root["home"] = serde_json::json!({});
        }
        edit(&mut root["home"]);
    });
}

/// A Kotlin `Float` as its JSON writes it: `185.3`, not the digits of the `f64` next to it.
pub(crate) fn float_json(value: f32) -> serde_json::Value {
    value
        .to_string()
        .parse::<f64>()
        .map_or(serde_json::Value::Null, Into::into)
}

/// `addToLastUsedLocations`: in front, no repeats, four at most (`lastLocationsCacheSize`).
pub fn with_location(list: &[String], folder: &str) -> Vec<String> {
    let mut out = vec![folder.to_string()];
    for l in list {
        if !out.contains(l) {
            out.push(l.clone());
        }
    }
    out.truncate(4);
    out
}

/// `pages/selectQueue.json` (`SelectQueueSettings`): the queue (main by default; `null` for
/// none) and whether to start it.
pub(crate) fn select_queue_settings(config: &Path) -> (Option<i64>, bool) {
    let text = std::fs::read_to_string(config.join("pages/selectQueue.json")).unwrap_or_default();
    let value = serde_json::from_str::<serde_json::Value>(&text).ok();
    let queue = match value.as_ref().and_then(|v| v.get("queue")) {
        Some(serde_json::Value::Null) => None,
        Some(q) => q.as_i64().or(Some(0)),
        None => Some(0),
    };
    let start = value
        .as_ref()
        .and_then(|v| v.get("startQueue")?.as_bool())
        .unwrap_or(false);
    (queue, start)
}

pub(crate) fn save_select_queue_settings(config: &Path, queue: Option<i64>, start: bool) {
    let dir = config.join("pages");
    let _ = std::fs::create_dir_all(&dir);
    let text = serde_json::json!({ "queue": queue, "startQueue": start }).to_string();
    let _ = std::fs::write(dir.join("selectQueue.json"), text);
}

/// The categories of a category list.
pub(crate) fn category_choices(categories: &[Category]) -> Vec<Choice> {
    categories
        .iter()
        .map(|c| Choice {
            id: i32::try_from(c.id).unwrap_or(-1),
            name: c.name.clone().into(),
            icon: crate::ui::category_icon(&c.icon),
        })
        .collect()
}

/// `SelectQueue`'s list (Kuyruksuz, then the queues), the row of the last choice and whether
/// to start the queue (`pages/selectQueue.json`).
pub(crate) fn queue_choices(shared: &Shared) -> (Vec<Choice>, i32, bool) {
    let mut queues = vec![Choice {
        id: -1,
        name: crate::tr::t("without_queue").into(),
        icon: slint::Image::default(),
    }];
    queues.extend(shared.queues.models().into_iter().map(|q| Choice {
        id: i32::try_from(q.id).unwrap_or(-1),
        name: q.name.into(),
        icon: slint::Image::default(),
    }));
    let (last_queue, start) = select_queue_settings(&shared.config_dir);
    // `loadQueueFromStorage`: a queue that is gone falls back to the main one.
    let queue_index = match last_queue {
        None => 0,
        Some(q) => queues
            .iter()
            .position(|c| i64::from(c.id) == q && c.id >= 0)
            .or_else(|| queues.iter().position(|c| c.id == 0))
            .unwrap_or(0),
    };
    (queues, i32::try_from(queue_index).unwrap_or(0), start)
}

/// Puts a window in the middle of the screen it is on, and in front
/// (`AlignedToScreenAvailableBounds(Center)`, `PlatformAppActivator.active`).
pub(crate) fn center<C: ComponentHandle + 'static>(component: &C, width: f32, height: f32) {
    // The native window exists only once the event loop has run after `show`.
    let weak = component.as_weak();
    slint::Timer::single_shot(Duration::from_millis(30), move || {
        if let Some(c) = weak.upgrade() {
            center_now(c.window(), width, height);
        }
    });
}

fn center_now(window: &slint::Window, width: f32, height: f32) {
    use slint::winit_030::WinitWindowAccessor;
    crate::ui::apply_ui_scale(window);
    window.with_winit_window(|w| {
        if let Some(monitor) = w.current_monitor().or_else(|| w.primary_monitor()) {
            // The window's factor: the screen's times `uiScale`.
            let scale = window.scale_factor();
            let size = monitor.size();
            let pos = monitor.position();
            let x = pos.x as f32 + (size.width as f32 - width * scale) / 2.0;
            let y = pos.y as f32 + (size.height as f32 - height * scale) / 2.0;
            window.set_position(slint::PhysicalPosition::new(x as i32, y as i32));
        }
        w.focus_window();
    });
}

/// `moveSafe(pointer)`: the window's corner at the pointer, kept on the screen.
pub(crate) fn at_pointer<C: ComponentHandle + 'static>(component: &C) {
    let weak = component.as_weak();
    slint::Timer::single_shot(Duration::from_millis(30), move || {
        use slint::winit_030::WinitWindowAccessor;
        let Some(c) = weak.upgrade() else {
            return;
        };
        #[cfg(windows)]
        let pointer = crate::shell::cursor_position();
        #[cfg(not(windows))]
        let pointer: Option<(i32, i32)> = None;
        let Some((px, py)) = pointer else {
            return;
        };
        let size = c.window().size();
        c.window().with_winit_window(|w| {
            let screens: Vec<Screen> = w
                .available_monitors()
                .map(|m| Screen {
                    at: (m.position().x, m.position().y),
                    size: (m.size().width as i32, m.size().height as i32),
                    scale: m.scale_factor(),
                })
                .collect();
            // The new window is on another screen than the pointer, maybe with another scale.
            let scale = w.current_monitor().map_or(1.0, |m| m.scale_factor());
            let (x, y) = beside(
                (px, py),
                (size.width as i32, size.height as i32),
                scale,
                &screens,
            );
            c.window().set_position(slint::PhysicalPosition::new(x, y));
            w.focus_window();
        });
    });
}

struct Screen {
    at: (i32, i32),
    size: (i32, i32),
    scale: f64,
}

/// The corner of a window of `size` (on a screen with `scale`) at the pointer, kept on the
/// pointer's screen.
fn beside(pointer: (i32, i32), size: (i32, i32), scale: f64, screens: &[Screen]) -> (i32, i32) {
    let holds = |at: i32, length: i32, p: i32| (at..at + length).contains(&p);
    let Some(s) = screens
        .iter()
        .find(|s| holds(s.at.0, s.size.0, pointer.0) && holds(s.at.1, s.size.1, pointer.1))
    else {
        return pointer;
    };
    let there = |length: i32| (f64::from(length) * s.scale / scale).ceil() as i32;
    let keep = |p: i32, at: i32, room: i32, length: i32| p.min(at + room - there(length)).max(at);
    (
        keep(pointer.0, s.at.0, s.size.0, size.0),
        keep(pointer.1, s.at.1, s.size.1, size.1),
    )
}

pub(crate) fn drag(window: &slint::Window) {
    use slint::winit_030::WinitWindowAccessor;
    window.with_winit_window(|w| {
        let _ = w.drag_window();
    });
}

/// The Slint UI as `post("/add")` meets it. The API server runs before the window does.
enum Ui {
    /// The Kotlin app is the window.
    Kotlin,
    /// The window is on its way: what comes until then waits here.
    Starting(Vec<Request>),
    Running,
}

static UI: std::sync::Mutex<Ui> = std::sync::Mutex::new(Ui::Kotlin);

fn ui() -> std::sync::MutexGuard<'static, Ui> {
    UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The downloads of one `post("/add")`.
pub enum Request {
    /// One download; `Some(silentStart)` for a silent add, whose window stays hidden.
    One(Source, Option<bool>),
    /// Several: the multi-item window (`AddMultiItemPage`).
    Many(Vec<Source>),
}

/// What became of a `Request`.
#[derive(Debug, PartialEq, Eq)]
pub enum Taken {
    /// Its window opens, now or once the UI runs.
    Yes,
    /// The Slint UI is not the window: the request belongs to the Kotlin app.
    NotOurs,
    /// The UI has ended.
    Closing,
}

thread_local! {
    static SHARED: RefCell<Option<Rc<Shared>>> = const { RefCell::new(None) };
    static DIALOGS: RefCell<HashMap<u64, Rc<AddDialog>>> = RefCell::new(HashMap::new());
    static ENTER_URL: RefCell<Option<EnterUrlWindow>> = const { RefCell::new(None) };
    static NEXT_ID: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static ERROR_WINDOW: RefCell<Option<crate::ui::ErrorWindow>> = const { RefCell::new(None) };
}

/// `openDownloadErrorDialog`: one error window at a time (`downloadErrorDialogSlot`), a new
/// reason replaces the open one.
pub fn show_error_window(link: &str, reason: &crate::errors::Reason) {
    close_error_window();
    let Ok(w) = crate::ui::ErrorWindow::new() else {
        return;
    };
    crate::ui::translate(&w);
    w.set_reason_title(reason.title.clone().into());
    w.set_link(link.into());
    w.set_description(reason.description.clone().into());
    w.set_suggestion(reason.suggestion.clone().into());
    w.on_dismiss(close_error_window);
    w.on_copy({
        let text = crate::errors::clipboard_text(link, reason);
        move || {
            #[cfg(windows)]
            crate::shell::copy_text(&text);
            #[cfg(not(windows))]
            let _ = &text;
        }
    });
    w.on_drag({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                drag(w.window());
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
                let max = w.window().is_maximized();
                w.window().set_maximized(!max);
            }
        }
    });
    if w.show().is_ok() {
        center(&w, 400.0, 300.0);
        ERROR_WINDOW.with(|e| *e.borrow_mut() = Some(w));
    }
}

fn close_error_window() {
    ERROR_WINDOW.with(|e| {
        if let Some(w) = e.borrow_mut().take() {
            let _ = w.hide();
        }
    });
}

/// Whether the Slint UI runs.
pub fn ui_ready() -> bool {
    matches!(*ui(), Ui::Running)
}

/// The Slint UI will be the window. Called before the API server starts, so that a request
/// that comes before the window is kept.
pub fn expect_ui() {
    *ui() = Ui::Starting(Vec::new());
}

/// Called by the UI thread once the Slint window runs: `/add` opens the Rust windows from now on.
pub fn install(shared: Rc<Shared>) {
    SHARED.with(|s| *s.borrow_mut() = Some(shared));
    let waiting = std::mem::replace(&mut *ui(), Ui::Running);
    if let Ui::Starting(requests) = waiting {
        for request in requests {
            let _ = slint::invoke_from_event_loop(move || open_request(request));
        }
    }
}

/// `post("/add")` with downloads: their window opens on the UI thread.
pub fn request(request: Request) -> Taken {
    match &mut *ui() {
        Ui::Kotlin => return Taken::NotOurs,
        Ui::Starting(waiting) => {
            waiting.push(request);
            return Taken::Yes;
        }
        Ui::Running => {}
    }
    match slint::invoke_from_event_loop(move || open_request(request)) {
        Ok(()) => Taken::Yes,
        Err(_) => Taken::Closing,
    }
}

/// Takes what waits for the UI, and leaves the state as it starts.
#[cfg(test)]
pub fn waiting() -> Vec<Request> {
    match std::mem::replace(&mut *ui(), Ui::Kotlin) {
        Ui::Starting(requests) => requests,
        _ => Vec::new(),
    }
}

fn open_request(request: Request) {
    // `externalCredentialComingIntoApp`: an open edit window takes the credentials.
    let first = match &request {
        Request::One(source, _) => Some(source),
        Request::Many(sources) => sources.first(),
    };
    if first.is_some_and(crate::edit::import) {
        return;
    }
    let Some(shared) = shared() else {
        return;
    };
    match request {
        Request::One(source, silent) => open_add(shared, source, silent),
        Request::Many(sources) => crate::multi::open(shared, sources),
    }
}

/// The app's parts, once the Slint UI runs.
pub(crate) fn shared() -> Option<Rc<Shared>> {
    SHARED.with(|s| s.borrow().clone())
}

/// Yeni İndirme from the menu or the toolbar.
pub fn new_download() {
    if let Some(shared) = SHARED.with(|s| s.borrow().clone()) {
        open_enter_url(shared);
    }
}

/// `createDownloadFromClipboardAction` (Ctrl+V of the home window): the links of the
/// clipboard open the add window, or the multi-item one for several.
/// `createImportFromClipboardAction`: json, cURL or links (`DefaultDownloadCredentialsExtractor`).
pub fn new_download_from_clipboard() {
    #[cfg(windows)]
    open_sources(crate::share::sources_in(
        &crate::shell::read_text().unwrap_or_default(),
    ));
}

/// `openAddDownloadDialog` with links (the clipboard, the batch window): duplicates dropped
/// (`distinctBy`), one link in the add window, more in the multi add window.
pub fn open_links(links: Vec<String>) {
    open_sources(
        links
            .into_iter()
            .map(|link| Source {
                link,
                ..Source::default()
            })
            .collect(),
    );
}

/// `openAddDownloadDialog` with downloads: duplicate links dropped, one in the add window,
/// more in the multi add window.
pub fn open_sources(mut sources: Vec<Source>) {
    let Some(shared) = SHARED.with(|s| s.borrow().clone()) else {
        return;
    };
    let mut seen = std::collections::HashSet::new();
    sources.retain(|s| seen.insert(s.link.clone()));
    match sources.len() {
        0 => {}
        1 => open_add(shared, sources.remove(0), None),
        _ => crate::multi::open(shared, sources),
    }
}

/// Yeni İndirme: the link window, or the open one brought to the front.
pub fn open_enter_url(shared: Rc<Shared>) {
    let open = ENTER_URL.with(|w| w.borrow().as_ref().map(|w| w.as_weak()));
    if let Some(weak) = open
        && let Some(w) = weak.upgrade()
    {
        center(&w, 400.0, 150.0);
        return;
    }
    let Ok(window) = EnterUrlWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    // 0: Otomatik (`bestMatchForThisLink`: HTTP, the first that takes a valid link), 1: HTTP,
    // 2: HLS.
    let choice = Rc::new(std::cell::Cell::new(0));
    let update = {
        let (weak, choice) = (window.as_weak(), choice.clone());
        move || {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let valid = is_valid_url(&w.get_link());
            let auto = if valid {
                format!("{} (HTTP)", crate::tr::t("auto"))
            } else {
                crate::tr::t("auto").to_string()
            };
            // `canAdd`: a link and a downloader for it.
            w.set_can_add(!w.get_link().trim().is_empty() && valid);
            w.set_downloader_text(
                match choice.get() {
                    1 => "HTTP",
                    2 => "HLS",
                    _ => auto.as_str(),
                }
                .into(),
            );
            let names = [auto.as_str(), "HTTP", "HLS"];
            w.set_downloaders(ModelRc::new(VecModel::from(
                names
                    .iter()
                    .map(|n| Choice {
                        id: 0,
                        name: (*n).into(),
                        icon: slint::Image::default(),
                    })
                    .collect::<Vec<_>>(),
            )));
        }
    };
    window.on_downloader_picked({
        let (choice, update) = (choice.clone(), update.clone());
        move |i| {
            choice.set(i);
            update();
        }
    });
    // `fillLinkIfThereIsALinkInClipboard`: exactly one link on the clipboard fills the field.
    #[cfg(windows)]
    if let Some(text) = crate::shell::read_text() {
        let links = links_in(&text);
        if links.len() == 1 {
            window.set_link(links[0].clone().into());
        }
    }
    update();
    window.on_link_edited({
        let update = update.clone();
        move |_| update()
    });
    window.on_paste({
        let (weak, update) = (window.as_weak(), update.clone());
        move || {
            #[cfg(windows)]
            if let Some(w) = weak.upgrade() {
                w.set_link(crate::shell::read_text().unwrap_or_default().into());
                update();
            }
        }
    });
    let close = || {
        ENTER_URL.with(|w| {
            if let Some(w) = w.borrow_mut().take() {
                let _ = w.hide();
            }
        });
    };
    window.on_cancel(close);
    window.on_ok({
        let (weak, shared, choice) = (window.as_weak(), shared.clone(), choice.clone());
        move || {
            let Some(w) = weak.upgrade() else {
                return;
            };
            let link = w.get_link().to_string();
            close();
            open_add(
                shared.clone(),
                Source {
                    link,
                    hls: choice.get() == 2,
                    ..Source::default()
                },
                None,
            );
        }
    });
    window.on_drag({
        let weak = window.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                drag(w.window());
            }
        }
    });
    window.on_minimize({
        let weak = window.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                w.window().set_minimized(true);
            }
        }
    });
    if window.show().is_ok() {
        center(&window, 400.0, 150.0);
        ENTER_URL.with(|w| *w.borrow_mut() = Some(window));
    }
}

/// One add window and what it shows.
struct AddDialog {
    id: u64,
    window: AddDownloadWindow,
    solutions: RefCell<Option<SolutionsWindow>>,
    extra: RefCell<Option<ExtraConfigWindow>>,
    /// Closes the extra settings when they lose the focus (`BaseOptionDialog`).
    extra_timer: slint::Timer,
    shared: Rc<Shared>,
    state: RefCell<State>,
}

struct State {
    source: Source,
    categories: Vec<Category>,
    category: Option<i64>,
    use_category: bool,
    /// The last check: `None` before one ends, else the answer or the failure.
    response: Option<Result<ResponseInfo, DownloadError>>,
    /// `HLSLinkChecker.duration` of the last check, seconds.
    duration: Option<f64>,
    loading: bool,
    /// Bumped by every change of the link, so an older check is dropped.
    generation: u64,
    can_add: Option<CanAdd>,
    strategy: Option<Strategy>,
    locations: Vec<String>,
    silent: Option<Silent>,
    /// `rememberFolderAsDefault`.
    remember: bool,
    /// The extra settings (`ExtraConfig`).
    extra: crate::extra::Extra,
}

/// `handleSilentImport`: the window stays hidden while the download can be added by itself.
#[derive(Clone, Copy)]
struct Silent {
    /// `silentDownload`: start it, else put it in the last chosen queue (`fastConfirm`).
    download: bool,
    /// When the link, the folder and the name were all set; `None` before.
    ready: Option<Instant>,
}

/// `post("/add")` with one HTTP download, and Tamam of the link window. `silent` is
/// `Some(silentStart)` for a silent add: the window shows only when the download needs the user.
pub fn open_add(shared: Rc<Shared>, source: Source, silent: Option<bool>) {
    let Ok(window) = AddDownloadWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    let id = NEXT_ID.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    let categories = shared.categories.all();
    let locations = last_locations(&shared.config_dir);
    window.set_link(source.link.clone().into());
    window.set_folder(shared.save_location().to_string_lossy().into_owned().into());
    // `getAndFixSuggestedName`.
    window.set_name(
        source
            .suggested_name
            .as_deref()
            .map(fix_file_name)
            .unwrap_or_default()
            .into(),
    );
    let dialog = Rc::new(AddDialog {
        id,
        window,
        solutions: RefCell::new(None),
        extra: RefCell::new(None),
        extra_timer: slint::Timer::default(),
        shared: shared.clone(),
        state: RefCell::new(State {
            source,
            category: categories.first().map(|c| c.id),
            categories,
            use_category: false,
            response: None,
            duration: None,
            loading: false,
            generation: 0,
            can_add: None,
            strategy: None,
            locations,
            silent: None,
            extra: crate::extra::Extra::default(),
            remember: false,
        }),
    });
    dialog.wire();
    dialog.fill_lists();
    dialog.suggest_category();
    // In the list before the first check, so a silent add that is done at once can close it.
    DIALOGS.with(|d| d.borrow_mut().insert(id, dialog.clone()));
    match silent {
        Some(download) => {
            dialog.state.borrow_mut().silent = Some(Silent {
                download,
                ready: None,
            });
            // Link, folder and name must be there within 2 seconds. Kotlin then closes the
            // window and the download is lost without a word; the window shows instead.
            slint::Timer::single_shot(Duration::from_secs(2), move || {
                with_dialog(id, |d| {
                    if d.state.borrow().silent.is_some_and(|s| s.ready.is_none()) {
                        d.stop_silent();
                    }
                });
            });
        }
        None => dialog.show_window(),
    }
    dialog.apply_host_settings();
    dialog.check_link(Duration::ZERO);
    dialog.revalidate();
}

/// The categories changed (a new one): every open add window shows them again.
pub fn categories_changed() {
    let dialogs: Vec<Rc<AddDialog>> = DIALOGS.with(|d| d.borrow().values().cloned().collect());
    for d in dialogs {
        d.state.borrow_mut().categories = d.shared.categories.all();
        d.fill_lists();
        d.revalidate();
    }
    crate::multi::categories_changed();
}

fn with_dialog(id: u64, f: impl FnOnce(&Rc<AddDialog>)) {
    let dialog = DIALOGS.with(|d| d.borrow().get(&id).cloned());
    if let Some(dialog) = dialog {
        f(&dialog);
    }
}

impl AddDialog {
    fn show_window(&self) {
        if self.window.show().is_ok() {
            center(&self.window, 500.0, 265.0);
        } else {
            DIALOGS.with(|d| d.borrow_mut().remove(&self.id));
        }
    }

    /// The silent add needs the user: the window shows as for any add.
    fn stop_silent(&self) {
        if self.state.borrow_mut().silent.take().is_some() {
            self.show_window();
        }
    }

    /// `handleSilentImport` after each change: wait for the link, the folder and the name, then
    /// add as soon as the download can be added; show the window on a duplicate, an unwritable
    /// folder, a link or name still invalid after a second, or no add within 10 seconds.
    fn silent_step(&self) {
        let Some(silent) = self.state.borrow().silent else {
            return;
        };
        let w = &self.window;
        let ready = match silent.ready {
            Some(at) => at,
            None => {
                let set = [w.get_link(), w.get_folder(), w.get_name()]
                    .iter()
                    .all(|v| !v.is_empty());
                if !set {
                    return;
                }
                let now = Instant::now();
                self.state.borrow_mut().silent = Some(Silent {
                    ready: Some(now),
                    ..silent
                });
                let id = self.id;
                slint::Timer::single_shot(Duration::from_secs(10), move || {
                    with_dialog(id, |d| d.stop_silent());
                });
                now
            }
        };
        let (can_add, result) = {
            let st = self.state.borrow();
            (self.can_add_now(&st), st.can_add)
        };
        if can_add {
            self.state.borrow_mut().silent = None;
            if silent.download {
                self.add(true, None, false);
            } else {
                let (queue, start) = select_queue_settings(&self.shared.config_dir);
                self.add(false, queue, start);
            }
            return;
        }
        let failed = match result {
            Some(CanAdd::Exists(_) | CanAdd::CantWrite) => true,
            Some(CanAdd::InvalidUrl | CanAdd::InvalidFileName) => {
                ready.elapsed() >= Duration::from_secs(1)
            }
            _ => false,
        };
        if failed {
            self.stop_silent();
        }
    }

    fn close(&self) {
        self.close_solutions();
        self.close_extra();
        let _ = self.window.hide();
        DIALOGS.with(|d| d.borrow_mut().remove(&self.id));
    }

    fn close_solutions(&self) {
        if let Some(w) = self.solutions.borrow_mut().take() {
            let _ = w.hide();
        }
    }

    /// `ShowSolutionsOnDuplicateDownload`: the four ways, in a window at the pointer.
    fn show_solutions(&self) {
        self.close_solutions();
        let Ok(window) = SolutionsWindow::new() else {
            return;
        };
        crate::ui::translate(&window);
        window.set_strategy(match self.state.borrow().strategy {
            Some(Strategy::AddNumbered) => 1,
            Some(Strategy::Override) => 2,
            None => 0,
        });
        let id = self.id;
        window.on_dismiss(move || with_dialog(id, |d| d.close_solutions()));
        window.on_strategy_picked(move |n| {
            with_dialog(id, |d| {
                d.close_solutions();
                match n {
                    1 | 2 => {
                        d.state.borrow_mut().strategy = Some(if n == 1 {
                            Strategy::AddNumbered
                        } else {
                            Strategy::Override
                        });
                        d.revalidate();
                    }
                    // Update the link of the existing download, show it: their windows are
                    // not drawn yet; Kotlin closes the add window after both.
                    _ => d.close(),
                }
            });
        });
        if window.show().is_ok() {
            at_pointer(&window);
            *self.solutions.borrow_mut() = Some(window);
        }
    }

    fn fill_lists(&self) {
        let st = self.state.borrow();
        let categories = category_choices(&st.categories);
        let index = st
            .category
            .and_then(|id| st.categories.iter().position(|c| c.id == id))
            .map_or(-1, |i| i32::try_from(i).unwrap_or(-1));
        let (queues, queue_index, start) = queue_choices(&self.shared);
        let w = &self.window;
        w.set_categories(ModelRc::new(VecModel::from(categories)));
        w.set_category_index(index);
        w.set_queues(ModelRc::new(VecModel::from(queues)));
        w.set_queue_index(queue_index);
        w.set_start_queue(start);
    }

    fn category(&self) -> Option<Category> {
        let st = self.state.borrow();
        st.category
            .and_then(|id| st.categories.iter().find(|c| c.id == id).cloned())
    }

    /// `useCategoryFolder`, else `useDefaultFolder`.
    fn set_folder_for_category(&self) {
        let use_category = self.state.borrow().use_category;
        let folder = self
            .category()
            .filter(|_| use_category)
            .and_then(|c| c.download_path().map(str::to_string))
            .unwrap_or_else(|| self.shared.save_location().to_string_lossy().into_owned());
        self.window.set_folder(folder.into());
        self.folder_changed();
    }

    fn set_use_category(&self, on: bool) {
        self.state.borrow_mut().use_category = on;
        self.window.set_use_category(on);
        self.set_folder_for_category();
    }

    fn set_category(&self, id: i64) {
        self.state.borrow_mut().category = Some(id);
        let index = {
            let st = self.state.borrow();
            st.categories.iter().position(|c| c.id == id)
        };
        self.window
            .set_category_index(index.map_or(-1, |i| i32::try_from(i).unwrap_or(-1)));
        if self.state.borrow().use_category {
            self.set_folder_for_category();
        }
    }

    /// The `combine(name, link)` of `init`: the category of the file is picked, and turned on
    /// or off when `useCategoryByDefault` is set.
    fn suggest_category(&self) {
        let found = self
            .shared
            .categories
            .category_of(&self.window.get_name(), &self.window.get_link());
        let suggested = match found {
            Some(c) => {
                self.set_category(c.id);
                true
            }
            None => false,
        };
        if self.shared.settings().use_category_by_default {
            self.set_use_category(suggested);
        }
    }

    /// A change of the link: no strategy, a check in 500 ms (`scheduleRefreshResponseInfo`).
    fn link_changed(&self) {
        let changed = {
            let mut st = self.state.borrow_mut();
            let link = self.window.get_link().to_string();
            st.strategy = None;
            let changed = link != std::mem::replace(&mut st.source.link, link.clone());
            if changed {
                // It was the name of the other link.
                st.source.suggested_name = None;
            }
            changed
        };
        if changed {
            self.apply_host_settings();
        }
        self.check_link(Duration::from_millis(500));
        self.suggest_category();
        self.revalidate();
    }

    /// `applyHostSettingsToExtraConfig` with the per-host settings of the link
    /// (`getSettingsForURL`), before the link is checked with them.
    fn apply_host_settings(&self) {
        let Some(host) = crate::per_host::for_url(&self.shared.config_dir, &self.window.get_link())
        else {
            return;
        };
        {
            let mut st = self.state.borrow_mut();
            let st = &mut *st;
            host.apply(&mut st.source, &mut st.extra);
        }
        self.extra_changed(|_| None);
    }

    fn name_changed(&self) {
        let name = single_line(&self.window.get_name());
        if name != self.window.get_name().as_str() {
            self.window.set_name(name.into());
        }
        self.state.borrow_mut().strategy = None;
        self.suggest_category();
        self.revalidate();
    }

    fn folder_changed(&self) {
        self.state.borrow_mut().strategy = None;
        self.revalidate();
    }

    /// `LinkChecker.check`: nothing for a blank or invalid link; else `test` on the engine's
    /// client, whose answer gives the name and the size.
    fn check_link(&self, delay: Duration) {
        let generation = {
            let mut st = self.state.borrow_mut();
            st.generation += 1;
            st.response = None;
            st.duration = None;
            st.generation
        };
        let link = self.window.get_link().to_string();
        if link.trim().is_empty() || !is_valid_url(&link) {
            self.state.borrow_mut().loading = false;
            self.show_check();
            return;
        }
        let source = self.state.borrow().source.clone();
        let mut credentials = source.credentials();
        credentials.link = link.clone();
        let (engine, id) = (self.shared.engine.clone(), self.id);
        self.shared.runtime.spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let _ = slint::invoke_from_event_loop(move || {
                with_dialog(id, |d| {
                    if d.state.borrow().generation == generation {
                        d.state.borrow_mut().loading = true;
                        d.show_check();
                    }
                });
            });
            let (result, duration) = if source.hls {
                match engine.test_hls(&credentials).await {
                    Ok(info) => (Ok(info.response), info.duration),
                    Err(e) => (Err(e), None),
                }
            } else {
                let result = engine.test_link(&credentials).await;
                (result, None)
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_dialog(id, |d| d.checked(generation, result, duration));
            });
        });
        self.show_check();
    }

    fn checked(
        &self,
        generation: u64,
        result: Result<ResponseInfo, DownloadError>,
        duration: Option<f64>,
    ) {
        if self.state.borrow().generation != generation {
            return;
        }
        let name = checked_name(result.as_ref().ok(), &self.state.borrow().source);
        if let Some(name) = name {
            self.window.set_name(name.into());
        }
        {
            let mut st = self.state.borrow_mut();
            st.loading = false;
            st.response = Some(result);
            st.duration = duration;
        }
        self.suggest_category();
        self.revalidate();
    }

    fn show_check(&self) {
        let st = self.state.borrow();
        let w = &self.window;
        w.set_loading(st.loading);
        w.set_checked(st.response.is_some());
        let info = st.response.as_ref().and_then(|r| r.as_ref().ok());
        let length = info
            .filter(|i| i.is_successful())
            .and_then(ResponseInfo::total_length);
        // `DownloadSize.Duration` for HLS, `Bytes` for HTTP.
        let size = if st.source.hls {
            st.duration.map(duration_text)
        } else {
            length.map(|l| crate::ui::human_size(i64::try_from(l).unwrap_or(-1)))
        };
        w.set_size_text(
            size.unwrap_or_else(|| crate::tr::t("unknown").to_string())
                .into(),
        );
        w.set_file_icon(file_icon(&st.categories, &w.get_name()));
        w.set_needs_auth(info.is_some_and(ResponseInfo::require_basic_auth));
        w.set_has_error(match &st.response {
            Some(Ok(info)) => !info.is_successful(),
            Some(Err(_)) => true,
            None => false,
        });
        w.set_error_title(
            st.response
                .as_ref()
                .and_then(crate::errors::check_error_title)
                .unwrap_or_default()
                .into(),
        );
        let file_info = info.filter(|i| i.is_successful());
        w.set_resume(match file_info {
            // `HLSResponseInfo.resumeSupport` is always true.
            Some(i) if self.can_add_now(&st) => {
                if st.source.hls || i.resume_support() {
                    1
                } else {
                    2
                }
            }
            _ => 0,
        });
    }

    /// `canAddToDownloads`.
    fn can_add_now(&self, st: &State) -> bool {
        if st.loading && self.shared.settings().block_add_when_loading {
            return false;
        }
        match st.can_add {
            Some(CanAdd::Yes) => true,
            Some(CanAdd::Exists(_)) => st.strategy.is_some(),
            _ => false,
        }
    }

    /// `NewDownloadChecker.check`, and what the window shows of it.
    fn revalidate(&self) {
        let downloads: Vec<(u64, PathBuf)> = self
            .shared
            .engine
            .list()
            .into_iter()
            .map(|s| (s.id, s.folder.join(&s.name)))
            .collect();
        let (link, name, folder) = (
            self.window.get_link().to_string(),
            self.window.get_name().to_string(),
            self.window.get_folder().to_string(),
        );
        let result = validate(&link, &name, &folder, &downloads);
        self.state.borrow_mut().can_add = Some(result);
        let st = self.state.borrow();
        let w = &self.window;
        let duplicate = matches!(result, CanAdd::Exists(_)) && st.strategy.is_none();
        w.set_can_add(self.can_add_now(&st));
        w.set_duplicate(duplicate);
        w.set_strategy_chosen(st.strategy.is_some());
        w.set_strategy(match st.strategy {
            Some(Strategy::AddNumbered) => 1,
            Some(Strategy::Override) => 2,
            None => 0,
        });
        w.set_folder_error(
            if result == CanAdd::CantWrite {
                crate::tr::t("cant_write_to_this_folder")
            } else {
                ""
            }
            .into(),
        );
        let name_error = match result {
            CanAdd::Exists(_) if st.strategy.is_none() => crate::tr::t("download_already_exists"),
            CanAdd::InvalidFileName => crate::tr::t("invalid_file_name"),
            _ => "",
        };
        w.set_name_error(if name.is_empty() { "" } else { name_error }.into());
        // `shouldShowOpenFile`: the existing download is finished and its file is there.
        let open_file = match result {
            CanAdd::Exists(id) if st.strategy.is_none() => self
                .shared
                .engine
                .snapshot(id)
                .is_some_and(|s| s.status == ItemStatus::Completed && s.output_file().exists()),
            _ => false,
        };
        w.set_show_open_file(open_file);
        drop(st);
        self.show_check();
        self.silent_step();
    }

    /// `downloadSize` of the last check: the total length of a successful answer.
    fn known_length(&self) -> Option<i64> {
        let st = self.state.borrow();
        if st.source.hls {
            return None;
        }
        match &st.response {
            Some(Ok(info)) if info.is_successful() => {
                info.total_length().and_then(|l| i64::try_from(l).ok())
            }
            _ => None,
        }
    }

    /// `DownloadSize.Duration` of the last HLS check.
    fn known_duration(&self) -> Option<f64> {
        let st = self.state.borrow();
        st.source.hls.then_some(st.duration).flatten()
    }

    fn existing(&self) -> Option<u64> {
        match self.state.borrow().can_add {
            Some(CanAdd::Exists(id)) => Some(id),
            _ => None,
        }
    }

    /// `saveLocationIfNecessary` without the remember-as-default choice: the folder goes in
    /// front of the last ones, unless it is the category's own.
    fn remember_folder(&self, folder: &str) {
        let category = self.category().filter(|_| self.state.borrow().use_category);
        // `rememberFolderAsDefault` with a changed folder: `persistFolder`.
        if self.state.borrow().remember && self.folder_change().1 {
            match &category {
                Some(c) => self.shared.categories.set_folder(c.id, folder),
                None => {
                    let _ = integration::set_save_location(&self.shared.config_dir, folder);
                }
            }
            return;
        }
        let add = category.is_none_or(|c| c.download_path() != Some(folder));
        if add {
            let list = with_location(&self.state.borrow().locations, folder);
            save_last_locations(&self.shared.config_dir, &list);
        }
    }

    /// `isFolderChangedResult`: the category in use (if any) and whether the folder differs
    /// from its folder, or from the default one without a category.
    fn folder_change(&self) -> (Option<Category>, bool) {
        let category = self.category().filter(|_| self.state.borrow().use_category);
        let current = category
            .as_ref()
            .and_then(|c| c.download_path().map(PathBuf::from))
            .unwrap_or_else(|| self.shared.save_location());
        let folder = self.window.get_folder().to_string();
        let changed =
            current.to_string_lossy() != folder && !same_path(&current, Path::new(&folder));
        (category, changed)
    }

    /// The down mark of the folder field: `LocationOptionsDialog`.
    fn show_location_options(&self) {
        let id = self.id;
        let (category, changed) = self.folder_change();
        crate::location_window::open(crate::location_window::Options {
            locations: self.state.borrow().locations.clone(),
            remember_enabled: changed,
            remember: self.state.borrow().remember,
            category_name: category.map(|c| c.name),
            on_pick: Box::new(move |folder| {
                with_dialog(id, |d| {
                    d.window.set_folder(folder.into());
                    d.folder_changed();
                })
            }),
            on_remove: Box::new(move |folder| {
                with_dialog(id, |d| {
                    let list = {
                        let mut st = d.state.borrow_mut();
                        st.locations.retain(|l| *l != folder);
                        st.locations.clone()
                    };
                    save_last_locations(&d.shared.config_dir, &list);
                })
            }),
            on_remember: Box::new(move |on| {
                with_dialog(id, |d| d.state.borrow_mut().remember = on)
            }),
        });
    }

    /// `onRequestDownload` and `onRequestAddToQueue`: the download with the chosen strategy,
    /// into the category when it is on, started or put in a queue; then the window closes.
    fn add(&self, start: bool, queue: Option<i64>, start_queue: bool) {
        let folder = self.window.get_folder().to_string();
        let name = self.window.get_name().to_string();
        let extra = self.state.borrow().extra.clone();
        let (source, strategy, category) = {
            let st = self.state.borrow();
            (
                st.source.clone(),
                st.strategy,
                st.use_category.then_some(st.category).flatten(),
            )
        };
        let request = crate::ipc::AddRequest {
            kind: if source.hls { "hls" } else { "http" }.into(),
            link: self.window.get_link().to_string(),
            headers: source.headers.into_iter().collect(),
            folder: Some(folder.clone()),
            name: Some(name),
            start,
            download_page: source.download_page,
            queue,
            start_queue,
            category,
            length: self.known_length(),
            duration: self.known_duration(),
            connections: extra.connections(),
            checksum: extra.checksum_text(),
            speed_limit: extra.speed_limit,
            username: source.username.clone(),
            password: source.password.clone(),
            user_agent: source.user_agent.clone(),
        };
        self.remember_folder(&folder);
        let shared = self.shared.clone();
        let existing = self.existing();
        self.close();
        let (engine, queues, categories, manual, default_folder) = (
            shared.engine.clone(),
            shared.queues.clone(),
            shared.categories.clone(),
            shared.manual.clone(),
            shared.save_location(),
        );
        shared.runtime.spawn(async move {
            // `OverrideDownload`: the old download and its file go first.
            if strategy == Some(Strategy::Override)
                && let Some(id) = existing
            {
                engine.remove(id, true).await;
                categories.remove_items(&[i64::try_from(id).unwrap_or(-1)]);
            }
            if let Err(e) = crate::ipc::add_download(
                &engine,
                &queues,
                &categories,
                &manual,
                &default_folder,
                request,
            ) {
                eprintln!("adding the download failed: {e}");
            }
        });
    }

    /// The error mark: `openDownloadErrorDialog` with the reason of the last check.
    fn show_error(&self) {
        let reason = {
            let st = self.state.borrow();
            st.response
                .as_ref()
                .and_then(crate::errors::check_error)
                .and_then(|e| crate::errors::reason(&e))
        };
        if let Some(reason) = reason {
            show_error_window(&self.window.get_link(), &reason);
        }
    }

    /// The settings button: `ExtraConfig` at the pointer, or closed when it is open.
    fn toggle_extra(&self) {
        if self.extra.borrow().is_some() {
            self.close_extra();
        } else {
            self.show_extra();
        }
    }

    fn close_extra(&self) {
        self.extra_timer.stop();
        if let Some(w) = self.extra.borrow_mut().take() {
            let _ = w.hide();
        }
        self.window.set_settings_open(false);
    }

    /// A change of the extra settings, and the window shown again; `f` gives what a number
    /// field shows after it (`None` shows the value).
    fn extra_changed(
        &self,
        f: impl FnOnce(&mut crate::extra::Extra) -> Option<crate::extra::Shown>,
    ) {
        let shown = f(&mut self.state.borrow_mut().extra);
        let Some(w) = self
            .extra
            .borrow()
            .as_ref()
            .map(ComponentHandle::clone_strong)
        else {
            return;
        };
        let st = self.state.borrow();
        crate::extra::refill(&w, &st.extra, st.source.texts(), shown);
    }

    /// `setCredentials`: a credential of the extra settings, then the link is checked again.
    fn credential_changed(&self, which: i32, text: String) {
        self.state.borrow_mut().source.set_text(which, text);
        self.check_link(Duration::from_millis(500));
        self.revalidate();
    }

    fn show_extra(&self) {
        let Ok(w) = ExtraConfigWindow::new() else {
            return;
        };
        crate::ui::translate_options(&w);
        {
            let st = self.state.borrow();
            crate::extra::fill(&w, &st.extra, st.source.texts());
        }
        let id = self.id;
        crate::extra::wire(&w, move |change| {
            with_dialog(id, |d| match change {
                crate::extra::Change::Dismiss => d.close_extra(),
                crate::extra::Change::Text(i, t) => d.credential_changed(i, t),
                c => d.extra_changed(|e| e.apply(&c)),
            })
        });
        if w.show().is_err() {
            return;
        }
        at_pointer(&w);
        self.window.set_settings_open(true);
        crate::extra::close_on_blur(&self.extra_timer, &w, move || {
            with_dialog(id, |d| d.close_extra());
        });
        *self.extra.borrow_mut() = Some(w);
    }

    fn wire(self: &Rc<Self>) {
        let w = &self.window;
        let id = self.id;
        w.on_link_edited(move |_| with_dialog(id, |d| d.link_changed()));
        w.on_name_edited(move |_| with_dialog(id, |d| d.name_changed()));
        w.on_folder_edited(move |_| with_dialog(id, |d| d.folder_changed()));
        w.on_use_category_changed(move |on| with_dialog(id, |d| d.set_use_category(on)));
        w.on_category_picked(move |i| {
            with_dialog(id, |d| {
                let picked = d
                    .state
                    .borrow()
                    .categories
                    .get(usize::try_from(i).unwrap_or(usize::MAX))
                    .map(|c| c.id);
                if let Some(c) = picked {
                    d.set_category(c);
                }
            });
        });
        // `addNewCategory` opens the category window, which is not drawn yet.
        w.on_add_category(move || {
            with_dialog(id, |d| crate::category_window::open_new(d.shared.clone()))
        });
        w.on_pick_folder(move || {
            #[cfg(windows)]
            with_dialog(id, |d| {
                if let Some(folder) = crate::shell::pick_folder(crate::tr::t("location")) {
                    d.window.set_folder(folder.into());
                    d.folder_changed();
                }
            });
        });
        w.on_location_options(move || with_dialog(id, |d| d.show_location_options()));
        w.on_paste(move || {
            #[cfg(windows)]
            with_dialog(id, |d| {
                d.window
                    .set_link(crate::shell::read_text().unwrap_or_default().into());
                d.link_changed();
            });
        });
        w.on_refresh(move || with_dialog(id, |d| d.check_link(Duration::ZERO)));
        w.on_settings(move || with_dialog(id, |d| d.toggle_extra()));
        w.on_error_info(move || with_dialog(id, |d| d.show_error()));
        w.on_download(move || with_dialog(id, |d| d.add(true, None, false)));
        w.on_add(move || with_dialog(id, |d| d.add(false, None, false)));
        w.on_queue_confirmed(move |index, start, remember| {
            with_dialog(id, |d| {
                let queue = d
                    .window
                    .get_queues()
                    .row_data(usize::try_from(index).unwrap_or(0))
                    .map(|c| i64::from(c.id))
                    .filter(|q| *q >= 0);
                if remember {
                    save_select_queue_settings(&d.shared.config_dir, queue, start);
                }
                d.add(false, queue, start);
            });
        });
        w.on_cancel(move || with_dialog(id, |d| d.close()));
        w.on_open_file(move || {
            with_dialog(id, |d| {
                if let Some(s) = d.existing().and_then(|e| d.shared.engine.snapshot(e)) {
                    crate::opener::open_file(&s);
                }
                d.close();
            });
        });
        w.on_show_solutions(move || with_dialog(id, |d| d.show_solutions()));
        w.on_drag(move || with_dialog(id, |d| drag(d.window.window())));
        w.on_minimize(move || with_dialog(id, |d| d.window.window().set_minimized(true)));
        w.on_maximize(move || {
            with_dialog(id, |d| {
                let max = !d.window.window().is_maximized();
                d.window.window().set_maximized(max);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The options at the pointer open on its screen, not on the one a new window starts on.
    #[test]
    fn options_open_on_the_screen_of_the_pointer() {
        let screen = |at, size, scale| Screen { at, size, scale };
        let screens = [
            screen((0, 0), (2560, 1440), 1.0),
            screen((-1920, 86), (1920, 1080), 1.0),
            screen((2560, 0), (3000, 2000), 1.5),
        ];
        let at = |pointer| beside(pointer, (350, 250), 1.0, &screens);
        assert_eq!(at((100, 200)), (100, 200));
        assert_eq!(at((-1160, 527)), (-1160, 527));
        assert_eq!(at((-10, 1160)), (-350, 916));
        assert_eq!(at((2550, 1430)), (2210, 1190));
        assert_eq!(at((5550, 10)), (5035, 10));
        assert_eq!(at((9000, 9000)), (9000, 9000));
    }

    #[test]
    fn validation_order() {
        let tmp = std::env::temp_dir();
        let folder = tmp.to_string_lossy().into_owned();
        let downloads = vec![(7, tmp.join("taken.bin"))];
        assert_eq!(
            validate("ftp://x/y", "a", &folder, &downloads),
            CanAdd::InvalidUrl
        );
        assert_eq!(
            validate("http://h/a", "a?b", &folder, &downloads),
            CanAdd::InvalidFileName
        );
        assert_eq!(
            validate("http://h/a", "", &folder, &downloads),
            CanAdd::InvalidFileName
        );
        assert_eq!(
            validate("http://h/a", "TAKEN.bin", &folder, &downloads),
            if cfg!(windows) {
                CanAdd::Exists(7)
            } else {
                CanAdd::Yes
            }
        );
        assert_eq!(
            validate("http://h/a", "new.bin", &folder, &downloads),
            CanAdd::Yes
        );
        // A folder that does not exist yet is fine when its nearest parent is a folder.
        let deep = tmp.join("atlas-no-such").join("deeper");
        assert_eq!(
            validate("http://h/a", "n.bin", &deep.to_string_lossy(), &downloads),
            CanAdd::Yes
        );
        let file = tmp.join("atlas-validate-file.txt");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            validate("http://h/a", "n.bin", &file.to_string_lossy(), &downloads),
            CanAdd::CantWrite
        );
        let _ = std::fs::remove_file(file);
    }

    #[test]
    fn durations() {
        assert_eq!(duration_text(12.0), "00:12");
        assert_eq!(duration_text(59.5), "01:00");
        assert_eq!(duration_text(3599.4), "59:59");
        assert_eq!(duration_text(3723.0), "01:02:03");
    }

    #[test]
    fn suggested_names() {
        assert_eq!(
            suggested_name(None, "http://h/a/b%20c.bin").as_deref(),
            Some("b c.bin")
        );
        assert_eq!(
            suggested_name(None, "http://h/a?filename=x:y.txt").as_deref(),
            Some("x_y.txt")
        );
        assert_eq!(suggested_name(None, "not a link"), None);
    }

    #[test]
    fn a_stream_keeps_the_name_it_came_with() {
        let source = |hls, name: Option<&str>| Source {
            link: "http://h/v/index.m3u8".into(),
            suggested_name: name.map(str::to_string),
            hls,
            ..Source::default()
        };
        let name = |s: Source| checked_name(None, &s);
        assert_eq!(
            name(source(true, Some("A: film.ts"))).as_deref(),
            Some("A_ film.ts")
        );
        for s in [
            source(true, None),
            source(true, Some("")),
            source(false, Some("A.ts")),
        ] {
            assert_eq!(name(s).as_deref(), Some("index.m3u8"));
        }
    }

    #[test]
    fn clipboard_links_and_locations() {
        assert_eq!(
            links_in("see https://a.com/x.zip now"),
            vec!["https://a.com/x.zip"]
        );
        assert_eq!(links_in("http://a/1 http://b/2").len(), 2);
        assert!(links_in("no links").is_empty());
        let list: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(with_location(&list, "c"), vec!["c", "a", "b", "d"]);
        assert_eq!(with_location(&list, "e"), vec!["e", "a", "b", "c"]);
    }
}
