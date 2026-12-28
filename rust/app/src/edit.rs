//! The edit window (`EditDownloadPage`, `BaseEditDownloadComponent`, `EditDownloadInputs`,
//! `HttpEditDownloadChecker`, `HLSEditDownloadChecker`): one at a time
//! (`editDownloadSlot`), for a download that does not run.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use atlas_engine::http::{Credentials, ResponseInfo};
use atlas_engine::{DownloadError, Edit, Kind, names};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::add::{Shared, Source, at_pointer, center, drag, is_valid_url, same_path};
use crate::extra::{Change, Extra};
use crate::ui::{EditDownloadWindow, ExtraConfigWindow};

/// `CanEditDownloadResult`; `None` (Waiting) while it is computed again.
#[derive(Debug, Clone, PartialEq)]
pub enum CanEdit {
    NothingChanged,
    InvalidUrl,
    InvalidFileName,
    FileNameAlreadyExists,
    Yes(Vec<Warning>),
}

/// `CanEditWarnings`.
#[derive(Debug, Clone, PartialEq)]
pub enum Warning {
    /// `FileSizeNotMatch`: bytes, -1 when unknown.
    SizeNotMatch { current: i64, new: i64 },
    /// `DurationNotMatch`: seconds.
    DurationNotMatch {
        current: Option<f64>,
        new: Option<f64>,
    },
}

impl Warning {
    /// `edit_download_saved_download_item_size_not_match`.
    pub fn text(&self) -> String {
        let (current, new) = match self {
            Warning::SizeNotMatch { current, new } => (current.to_string(), new.to_string()),
            Warning::DurationNotMatch { current, new } => {
                let text = |d: &Option<f64>| {
                    d.map_or_else(
                        || crate::tr::t("unknown").to_string(),
                        crate::add::duration_text,
                    )
                };
                (text(current), text(new))
            }
        };
        crate::tr::tf(
            "edit_download_saved_download_item_size_not_match",
            &[("currentSize", &current), ("newSize", &new)],
        )
    }
}

/// What the saved download measures and what the last link check found: bytes for HTTP
/// (`downloadSize.bytes`), seconds for HLS (`duration`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Measure {
    Bytes {
        current: i64,
        new: Option<i64>,
    },
    Duration {
        current: Option<f64>,
        new: Option<f64>,
    },
}

/// `EditDownloadChecker.check`: nothing changed, the link, the name when it changed (valid, and
/// no file or download has it: `DownloadConflictDetector`), then the size warnings.
/// `registered` are the files of every download.
pub fn check(current: &Edit, edited: &Edit, registered: &[PathBuf], measure: Measure) -> CanEdit {
    if current == edited {
        return CanEdit::NothingChanged;
    }
    if !is_valid_url(&edited.credentials.link) {
        return CanEdit::InvalidUrl;
    }
    if edited.name != current.name {
        if !names::is_valid_file_name(&edited.name) {
            return CanEdit::InvalidFileName;
        }
        let file = edited.folder.join(&edited.name);
        if file.exists() || registered.iter().any(|r| same_path(r, &file)) {
            return CanEdit::FileNameAlreadyExists;
        }
    }
    let mut warnings = Vec::new();
    match measure {
        // Kotlin compares the saved length with `newLength` (null when unknown), so a download
        // of unknown length (-1) warned "-1 iken -1": compare the shown values.
        Measure::Bytes { current, new } => {
            let new = new.unwrap_or(-1);
            if current != new {
                warnings.push(Warning::SizeNotMatch { current, new });
            }
        }
        Measure::Duration { current, new } => {
            if current != new {
                warnings.push(Warning::DurationNotMatch { current, new });
            }
        }
    }
    CanEdit::Yes(warnings)
}

struct State {
    /// The saved download (`currentDownloadItem`).
    current: Edit,
    kind: Kind,
    length: i64,
    duration: Option<f64>,
    /// The credentials being edited; the link field holds the link.
    credentials: Credentials,
    extra: Extra,
    /// `extra` as it was opened, so an untouched checksum keeps its saved text.
    initial_extra: Extra,
    response: Option<Result<ResponseInfo, DownloadError>>,
    new_duration: Option<f64>,
    /// The playlist of the last check (`HLSDownloadJobExtraConfig`).
    playlist: Option<atlas_engine::Playlist>,
    loading: bool,
    link_generation: u64,
    check_generation: u64,
    can_edit: Option<CanEdit>,
    /// `credentialsImportedFromExternal`.
    imported: bool,
    /// The download runs: Değiştir stays off (`acceptEdit`).
    active: bool,
}

struct Dialog {
    id: u64,
    window: EditDownloadWindow,
    extra: RefCell<Option<ExtraConfigWindow>>,
    extra_timer: slint::Timer,
    active_timer: slint::Timer,
    shared: Rc<Shared>,
    state: RefCell<State>,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<Dialog>>> = const { RefCell::new(None) };
}

fn with_dialog(id: u64, f: impl FnOnce(&Rc<Dialog>)) {
    let dialog = OPEN.with(|o| o.borrow().clone()).filter(|d| d.id == id);
    if let Some(d) = dialog {
        f(&d);
    }
}

/// `openEditDownloadDialog`: the open window comes to the front when it edits this download,
/// else it gives way to a new one.
pub fn open(id: u64) {
    if let Some(d) = OPEN.with(|o| o.borrow().clone()) {
        if d.id == id {
            d.window.window().set_minimized(false);
            let _ = d.window.show();
            center(&d.window, 450.0, 230.0);
            return;
        }
        d.close();
    }
    let Some(shared) = crate::add::shared() else {
        return;
    };
    let (Some(current), Some(snapshot)) = (shared.engine.edit_of(id), shared.engine.snapshot(id))
    else {
        return;
    };
    let Ok(window) = EditDownloadWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    let extra = Extra::of_item(
        current.speed_limit,
        current.checksum.as_deref(),
        current.connections,
    );
    window.set_link(current.credentials.link.clone().into());
    window.set_name(current.name.clone().into());
    window.set_has_download_page(current.credentials.download_page.is_some());
    let dialog = Rc::new(Dialog {
        id,
        window,
        extra: RefCell::new(None),
        extra_timer: slint::Timer::default(),
        active_timer: slint::Timer::default(),
        shared,
        state: RefCell::new(State {
            credentials: current.credentials.clone(),
            current,
            kind: snapshot.kind,
            length: snapshot.content_length,
            duration: snapshot.duration,
            initial_extra: extra.clone(),
            extra,
            response: None,
            new_duration: None,
            playlist: None,
            loading: false,
            link_generation: 0,
            check_generation: 0,
            can_edit: None,
            imported: false,
            active: false,
        }),
    });
    dialog.wire();
    if dialog.window.show().is_err() {
        return;
    }
    center(&dialog.window, 450.0, 230.0);
    OPEN.with(|o| *o.borrow_mut() = Some(dialog.clone()));
    dialog.watch_active();
    dialog.check_link(Duration::from_millis(500));
    dialog.schedule_check();
}

/// `externalCredentialComingIntoApp`: with the edit window open, a download from the browser
/// gives it its credentials (`importCredential`) and the window comes to the front. `false`
/// when no edit window is open (or it edits another kind of download).
pub fn import(source: &Source) -> bool {
    let Some(d) = OPEN.with(|o| o.borrow().clone()) else {
        return false;
    };
    let hls = d.state.borrow().kind == Kind::Hls;
    if source.hls != hls {
        return false;
    }
    {
        let mut st = d.state.borrow_mut();
        st.credentials = Credentials {
            link: source.link.clone(),
            headers: source.headers.clone().into_iter().collect(),
            user_agent: source.user_agent.clone(),
            download_page: source.download_page.clone(),
            username: source.username.clone(),
            password: source.password.clone(),
        };
        st.imported = true;
    }
    d.window.set_link(source.link.clone().into());
    d.window.set_imported(true);
    d.refill_extra(None);
    d.credentials_changed();
    d.window.window().set_minimized(false);
    let _ = d.window.show();
    true
}

impl Dialog {
    fn close(&self) {
        self.close_extra();
        self.active_timer.stop();
        let _ = self.window.hide();
        OPEN.with(|o| {
            let mut o = o.borrow_mut();
            if o.as_ref().is_some_and(|d| d.id == self.id) {
                *o = None;
            }
        });
    }

    /// `isDownloadActiveFlow`, read every half second.
    fn watch_active(&self) {
        let id = self.id;
        let update = move || {
            with_dialog(id, |d| {
                let active = d
                    .shared
                    .engine
                    .snapshot(id)
                    .is_some_and(|s| s.status == atlas_engine::ItemStatus::Downloading);
                if active != d.state.borrow().active {
                    d.state.borrow_mut().active = active;
                    d.show();
                }
            });
        };
        update();
        self.active_timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(500),
            update,
        );
    }

    /// `editedDownloadItem`: the fields of the window with the saved values under them.
    fn edited(&self) -> Edit {
        let st = self.state.borrow();
        let mut credentials = st.credentials.clone();
        credentials.link = self.window.get_link().to_string();
        let checksum = if st.extra.checksum == st.initial_extra.checksum {
            st.current.checksum.clone()
        } else {
            st.extra.checksum_text()
        };
        Edit {
            credentials,
            folder: st.current.folder.clone(),
            name: self.window.get_name().to_string(),
            speed_limit: st.extra.speed_limit,
            connections: st.extra.connections(),
            checksum,
        }
    }

    /// Any change of the edited download: Waiting, and a check in 500 ms
    /// (`scheduleRecheckEditDownloadIsPossible`).
    fn schedule_check(&self) {
        let generation = {
            let mut st = self.state.borrow_mut();
            st.can_edit = None;
            st.check_generation += 1;
            st.check_generation
        };
        self.show();
        let id = self.id;
        slint::Timer::single_shot(Duration::from_millis(500), move || {
            with_dialog(id, |d| {
                if d.state.borrow().check_generation == generation {
                    d.check_now();
                }
            });
        });
    }

    fn check_now(&self) {
        let edited = self.edited();
        let registered: Vec<PathBuf> = self
            .shared
            .engine
            .list()
            .into_iter()
            .map(|s| s.output_file())
            .collect();
        let result = {
            let st = self.state.borrow();
            let measure = match st.kind {
                Kind::Http => Measure::Bytes {
                    current: st.length,
                    new: self.known_length(&st),
                },
                Kind::Hls => Measure::Duration {
                    current: st.duration,
                    new: st.new_duration,
                },
            };
            check(&st.current, &edited, &registered, measure)
        };
        self.state.borrow_mut().can_edit = Some(result);
        self.show();
    }

    /// `downloadSize` of the last check: the total length of a successful answer.
    fn known_length(&self, st: &State) -> Option<i64> {
        match &st.response {
            Some(Ok(info)) if info.is_successful() => {
                info.total_length().and_then(|l| i64::try_from(l).ok())
            }
            _ => None,
        }
    }

    fn can_edit(&self, st: &State) -> bool {
        matches!(st.can_edit, Some(CanEdit::Yes(_))) && !st.active
    }

    /// What the window shows of the state.
    fn show(&self) {
        let st = self.state.borrow();
        let w = &self.window;
        let link_error = match st.can_edit {
            Some(CanEdit::InvalidUrl) if !w.get_link().is_empty() => crate::tr::t("invalid_url"),
            _ => "",
        };
        w.set_link_error(link_error.into());
        let name_error = match st.can_edit {
            _ if w.get_name().is_empty() => "",
            Some(CanEdit::FileNameAlreadyExists) => crate::tr::t("file_name_already_exists"),
            Some(CanEdit::InvalidFileName) => crate::tr::t("invalid_file_name"),
            _ => "",
        };
        if w.get_name_error() != name_error && !w.get_edit_failed() {
            w.set_name_error(name_error.into());
        }
        w.set_loading(st.loading);
        let info = st.response.as_ref().and_then(|r| r.as_ref().ok());
        w.set_checked(info.is_some());
        let size = match st.kind {
            Kind::Hls => st.new_duration.map(crate::add::duration_text),
            Kind::Http => self.known_length(&st).map(crate::ui::human_size),
        };
        w.set_size_text(
            size.unwrap_or_else(|| crate::tr::t("unknown").to_string())
                .into(),
        );
        let categories = self.shared.categories.all();
        w.set_file_icon(crate::add::file_icon(&categories, &w.get_name()));
        w.set_needs_auth(info.is_some_and(ResponseInfo::require_basic_auth));
        let error_title = st
            .response
            .as_ref()
            .and_then(crate::errors::check_error_title);
        w.set_has_error(error_title.is_some());
        w.set_error_title(error_title.unwrap_or_default().into());
        let resumable = info
            .filter(|i| i.is_successful())
            .is_some_and(|i| st.kind == Kind::Hls || i.resume_support());
        w.set_resume(matches!(st.can_edit, Some(CanEdit::Yes(_))) && resumable);
        w.set_can_edit(self.can_edit(&st));
        let warnings: Vec<slint::SharedString> = match &st.can_edit {
            Some(CanEdit::Yes(w)) => w.iter().map(|w| w.text().into()).collect(),
            _ => Vec::new(),
        };
        w.set_warnings(ModelRc::new(VecModel::from(warnings)));
    }

    /// `LinkChecker.check` with the edited credentials, `test_hls` for HLS.
    fn check_link(&self, delay: Duration) {
        let generation = {
            let mut st = self.state.borrow_mut();
            st.link_generation += 1;
            st.link_generation
        };
        let id = self.id;
        if delay.is_zero() {
            self.run_check(generation);
        } else {
            slint::Timer::single_shot(delay, move || {
                with_dialog(id, |d| {
                    if d.state.borrow().link_generation == generation {
                        d.run_check(generation);
                    }
                });
            });
        }
    }

    fn run_check(&self, generation: u64) {
        let credentials = self.edited().credentials;
        if !is_valid_url(&credentials.link) {
            let mut st = self.state.borrow_mut();
            st.response = None;
            st.new_duration = None;
            st.playlist = None;
            st.loading = false;
            drop(st);
            self.show();
            return;
        }
        self.state.borrow_mut().loading = true;
        self.show();
        let hls = self.state.borrow().kind == Kind::Hls;
        let (engine, id) = (self.shared.engine.clone(), self.id);
        self.shared.runtime.spawn(async move {
            let (result, duration, playlist) = if hls {
                match engine.test_hls(&credentials).await {
                    Ok(info) => (Ok(info.response), info.duration, Some(info.playlist)),
                    Err(e) => (Err(e), None, None),
                }
            } else {
                (engine.test_link(&credentials).await, None, None)
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_dialog(id, |d| {
                    if d.state.borrow().link_generation != generation {
                        return;
                    }
                    {
                        let mut st = d.state.borrow_mut();
                        st.loading = false;
                        st.response = Some(result);
                        st.new_duration = duration;
                        st.playlist = playlist;
                    }
                    // `length.onEach { scheduleRefresh(alsoRecheckLink = false) }`.
                    d.schedule_check();
                });
            });
        });
    }

    /// `credentials.onEach`: the link is checked again in 500 ms, the edit too.
    fn credentials_changed(&self) {
        self.check_link(Duration::from_millis(500));
        self.schedule_check();
    }

    fn name_changed(&self) {
        let name: String = self
            .window
            .get_name()
            .chars()
            .filter(|c| !matches!(c, '\r' | '\n'))
            .collect();
        if name != self.window.get_name().as_str() {
            self.window.set_name(name.into());
        }
        self.window.set_edit_failed(false);
        self.schedule_check();
    }

    fn texts(st: &State) -> [Option<&str>; 4] {
        let c = &st.credentials;
        [
            c.username.as_deref(),
            c.password.as_deref(),
            c.user_agent.as_deref(),
            c.download_page.as_deref(),
        ]
    }

    fn refill_extra(&self, shown: Option<crate::extra::Shown>) {
        let Some(w) = self
            .extra
            .borrow()
            .as_ref()
            .map(ComponentHandle::clone_strong)
        else {
            return;
        };
        let st = self.state.borrow();
        crate::extra::refill(&w, &st.extra, Self::texts(&st), shown);
    }

    fn extra_change(&self, change: Change) {
        match change {
            Change::Dismiss => self.close_extra(),
            // `StringConfigurable`: an empty text is none.
            Change::Text(i, text) => {
                {
                    let mut st = self.state.borrow_mut();
                    let c = &mut st.credentials;
                    let value = Some(text).filter(|t| !t.is_empty());
                    match i {
                        0 => c.username = value,
                        1 => c.password = value,
                        2 => c.user_agent = value,
                        _ => c.download_page = value,
                    }
                }
                self.credentials_changed();
            }
            c => {
                let shown = self.state.borrow_mut().extra.apply(&c);
                self.refill_extra(shown);
                self.schedule_check();
            }
        }
    }

    fn toggle_extra(&self) {
        if self.extra.borrow().is_some() {
            self.close_extra();
            return;
        }
        let Ok(w) = ExtraConfigWindow::new() else {
            return;
        };
        crate::ui::translate_options(&w);
        {
            let st = self.state.borrow();
            crate::extra::fill(&w, &st.extra, Self::texts(&st));
        }
        let id = self.id;
        crate::extra::wire(&w, move |change| {
            with_dialog(id, |d| d.extra_change(change))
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

    fn close_extra(&self) {
        self.extra_timer.stop();
        if let Some(w) = self.extra.borrow_mut().take() {
            let _ = w.hide();
        }
        self.window.set_settings_open(false);
    }

    /// The error mark: `openDownloadErrorDialog` with the reason of the last check.
    fn show_error(&self) {
        let reason = self
            .state
            .borrow()
            .response
            .as_ref()
            .and_then(crate::errors::check_error)
            .and_then(|e| crate::errors::reason(&e));
        if let Some(reason) = reason {
            crate::add::show_error_window(&self.window.get_link(), &reason);
        }
    }

    /// `onRequestEdit`: the engine takes the edit, then the window closes. A failed move keeps
    /// the window open with the reason under the name (Kotlin drops the exception).
    fn accept(&self) {
        if !self.can_edit(&self.state.borrow()) {
            return;
        }
        let edit = self.edited();
        let playlist = self.state.borrow().playlist.clone();
        let (engine, id) = (self.shared.engine.clone(), self.id);
        self.window.set_can_edit(false);
        self.shared.runtime.spawn(async move {
            let result = engine.edit_with_playlist(id, edit, playlist).await;
            let _ = slint::invoke_from_event_loop(move || {
                with_dialog(id, |d| match result {
                    Ok(()) => d.close(),
                    Err(e) => {
                        d.window.set_edit_failed(true);
                        d.window.set_name_error(e.to_string().into());
                        d.show();
                    }
                });
            });
        });
    }

    fn wire(self: &Rc<Self>) {
        let w = &self.window;
        let id = self.id;
        w.on_link_edited(move |_| {
            with_dialog(id, |d| {
                let link = d.window.get_link().to_string();
                d.state.borrow_mut().credentials.link = link;
                d.credentials_changed();
            })
        });
        w.on_name_edited(move |_| with_dialog(id, |d| d.name_changed()));
        w.on_paste(move || {
            #[cfg(windows)]
            with_dialog(id, |d| {
                d.window
                    .set_link(crate::shell::read_text().unwrap_or_default().into());
                let link = d.window.get_link().to_string();
                d.state.borrow_mut().credentials.link = link;
                d.credentials_changed();
            });
        });
        w.on_open_download_page(move || {
            with_dialog(id, |d| {
                if let Some(page) = d.state.borrow().current.credentials.download_page.clone() {
                    crate::shell::open_url(&page);
                }
            })
        });
        w.on_refresh(move || with_dialog(id, |d| d.check_link(Duration::ZERO)));
        w.on_settings(move || with_dialog(id, |d| d.toggle_extra()));
        w.on_error_info(move || with_dialog(id, |d| d.show_error()));
        w.on_change(move || with_dialog(id, |d| d.accept()));
        w.on_cancel(move || with_dialog(id, |d| d.close()));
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
    use std::path::Path;

    fn item(folder: &Path) -> Edit {
        Edit {
            credentials: Credentials::new("https://example.com/a.bin"),
            folder: folder.to_path_buf(),
            name: "a.bin".into(),
            speed_limit: 0,
            connections: None,
            checksum: None,
        }
    }

    #[test]
    fn checks_in_kotlin_order() {
        let dir = std::env::temp_dir().join("atlas-edit-check");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("taken.bin"), b"x").unwrap();
        let current = item(&dir);
        let bytes = |new| Measure::Bytes { current: 10, new };
        assert_eq!(
            check(&current, &current, &[], bytes(None)),
            CanEdit::NothingChanged
        );
        let mut e = current.clone();
        e.credentials.link = "ftp://x".into();
        e.name = "a/b".into();
        assert_eq!(
            check(&current, &e, &[], bytes(Some(10))),
            CanEdit::InvalidUrl
        );
        e.credentials.link = "https://example.com/b.bin".into();
        assert_eq!(
            check(&current, &e, &[], bytes(Some(10))),
            CanEdit::InvalidFileName
        );
        e.name = "taken.bin".into();
        assert_eq!(
            check(&current, &e, &[], bytes(Some(10))),
            CanEdit::FileNameAlreadyExists
        );
        e.name = "OTHER.bin".into();
        let registered = [dir.join("other.bin")];
        let expected = if cfg!(windows) {
            CanEdit::FileNameAlreadyExists
        } else {
            CanEdit::Yes(vec![])
        };
        assert_eq!(check(&current, &e, &registered, bytes(Some(10))), expected);
        e.name = "a.bin".into();
        assert_eq!(
            check(&current, &e, &[], bytes(Some(10))),
            CanEdit::Yes(vec![])
        );
        assert_eq!(
            check(&current, &e, &[], bytes(Some(12))),
            CanEdit::Yes(vec![Warning::SizeNotMatch {
                current: 10,
                new: 12
            }])
        );
        // Unknown saved length and no length from the link: no warning (Kotlin warned).
        let unknown = |new| Measure::Bytes { current: -1, new };
        assert_eq!(
            check(&current, &e, &[], unknown(None)),
            CanEdit::Yes(vec![])
        );
        assert_eq!(
            check(&current, &e, &[], unknown(Some(7))),
            CanEdit::Yes(vec![Warning::SizeNotMatch {
                current: -1,
                new: 7
            }])
        );
        assert_eq!(
            check(&current, &e, &[], bytes(None)),
            CanEdit::Yes(vec![Warning::SizeNotMatch {
                current: 10,
                new: -1
            }])
        );
        // The name is checked only when it changed: a speed limit alone passes.
        let mut limited = current.clone();
        limited.speed_limit = 1024;
        assert_eq!(
            check(&current, &limited, &[], bytes(Some(10))),
            CanEdit::Yes(vec![])
        );
        let duration = Measure::Duration {
            current: Some(61.0),
            new: None,
        };
        let warnings = match check(&current, &limited, &[], duration) {
            CanEdit::Yes(w) => w,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            warnings[0].text(),
            "Kayıtlı dosya boyutu 01:01 iken yeni bağlantıdaki boyut Bilinmiyor. Boyutlar birbiriyle uyuşmuyor."
        );
    }

    #[test]
    fn size_warning_text() {
        let w = Warning::SizeNotMatch {
            current: 5,
            new: -1,
        };
        assert_eq!(
            w.text(),
            "Kayıtlı dosya boyutu 5 iken yeni bağlantıdaki boyut -1. Boyutlar birbiriyle uyuşmuyor."
        );
    }
}
