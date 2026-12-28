//! The download windows (`DesktopDownloadDialogManager`, `BaseSingleDownloadComponent`,
//! `ShowDownloadDialogs.kt`): the progress window of an unfinished download and the completion
//! window of a finished one, one per download. They open from the list (double click, Ctrl+I),
//! and by themselves for downloads the user starts (`onNewDownloadEvent`): the progress window
//! when the download starts (`showDownloadProgressDialog`), the completion window when it ends
//! (`showDownloadCompletionDialog`), the error window when it fails.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use atlas_engine::{DownloadError, Event, ItemStatus, JobStatus, PartStatus, Snapshot, Starter};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::add::Shared;
use crate::ui::{CompletedWindow, InfoLine, PartLine, ProgressWindow, human_size};

thread_local! {
    static OPEN: RefCell<HashMap<u64, Rc<Dialog>>> = RefCell::new(HashMap::new());
    /// Downloads whose last start came from the user (`ResumedBy(User)`).
    static BY_USER: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
}

enum View {
    Progress(ProgressWindow),
    Completed(CompletedWindow),
}

struct Dialog {
    id: u64,
    shared: Rc<Shared>,
    view: RefCell<Option<View>>,
    timer: slint::Timer,
    /// The thread count and speed limit fields (`settings`).
    extra: RefCell<crate::extra::Extra>,
    /// `itemShouldShowCompletionDialog`: `None` follows the setting.
    completion: Cell<Option<bool>>,
}

/// `openDownloadDialog`: the open window comes to the front, else one opens.
pub fn open(id: u64) {
    if let Some(d) = OPEN.with(|o| o.borrow().get(&id).cloned()) {
        d.to_front();
        return;
    }
    let Some(shared) = crate::add::shared() else {
        return;
    };
    let Some(s) = shared.engine.snapshot(id) else {
        return;
    };
    let mut extra = crate::extra::Extra::default();
    extra.threads = s.connections.unwrap_or(0);
    extra.set_speed_limit(s.speed_limit);
    let dialog = Rc::new(Dialog {
        id,
        shared,
        view: RefCell::new(None),
        timer: slint::Timer::default(),
        extra: RefCell::new(extra),
        completion: Cell::new(None),
    });
    OPEN.with(|o| o.borrow_mut().insert(id, dialog.clone()));
    if s.status == ItemStatus::Completed {
        dialog.show_completed(&s);
    } else {
        dialog.show_progress();
    }
    dialog.refresh();
    dialog.timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || with_dialog(id, |d| d.refresh()),
    );
}

/// `closeDownloadDialog`.
pub fn close(id: u64) {
    if let Some(d) = OPEN.with(|o| o.borrow_mut().remove(&id)) {
        d.timer.stop();
        match d.view.borrow_mut().take() {
            Some(View::Progress(w)) => {
                let _ = w.hide();
            }
            Some(View::Completed(w)) => {
                let _ = w.hide();
            }
            None => {}
        }
    }
}

fn with_dialog(id: u64, f: impl FnOnce(&Rc<Dialog>)) {
    if let Some(d) = OPEN.with(|o| o.borrow().get(&id).cloned()) {
        f(&d);
    }
}

/// `onNewDownloadEvent`: only downloads the user started open windows by themselves.
pub fn on_event(event: Event) {
    let Some(shared) = crate::add::shared() else {
        return;
    };
    let settings = crate::integration::Settings::load(&shared.config_dir);
    match event {
        Event::Starting(id, Starter::User) => {
            BY_USER.with(|b| b.borrow_mut().insert(id));
            if settings.show_progress_dialog {
                open(id);
            }
        }
        Event::Starting(id, _) => {
            BY_USER.with(|b| b.borrow_mut().remove(&id));
        }
        Event::Completed(id) => {
            // `OnDownloadCompletionActionProvider`: the power action of the download, then its
            // extra settings go (`CleanExtraSettingsOnDownloadFinish`).
            if shutdown_on_finish(&shared.config_dir, id) {
                crate::power::initiate(crate::power::Reason::DownloadFinished);
            }
            if let Some(s) = shared.engine.snapshot(id)
                && crate::extract::stem(&s.name).is_some()
                && extract_on_finish(&shared.config_dir, id, settings.extract_archives)
            {
                crate::extract::start(&shared.runtime, id, s.folder.join(&s.name));
            }
            let _ = std::fs::remove_file(extra_settings_file(&shared.config_dir, id));
            let open_now = OPEN.with(|o| o.borrow().contains_key(&id));
            if BY_USER.with(|b| b.borrow().contains(&id)) {
                // `sendNotification` of `OnJobCompleted`, then the completion window.
                if let Some(s) = shared.engine.snapshot(id) {
                    crate::notifications::send(
                        &format!("downloadId={id}"),
                        &s.name,
                        crate::tr::t("finished"),
                        crate::notifications::Kind::Success,
                    );
                }
                if settings.show_completion_dialog && !open_now {
                    open(id);
                }
            }
            with_dialog(id, |d| d.refresh());
        }
        Event::Canceled(id) => {
            with_dialog(id, |d| d.refresh());
            if !BY_USER.with(|b| b.borrow().contains(&id)) {
                return;
            }
            // `showDownloadErrorToUser`: the error window when no progress window shows it.
            let Some(s) = shared.engine.snapshot(id) else {
                return;
            };
            let Some(reason) = s.error.as_ref().and_then(crate::errors::reason) else {
                return;
            };
            let progress_open = OPEN.with(|o| o.borrow().contains_key(&id));
            if !progress_open && settings.show_completion_dialog {
                crate::add::show_error_window(&s.link, &reason);
            } else {
                crate::notifications::send(
                    &format!("downloadId={id}"),
                    &s.name,
                    &reason.title,
                    crate::notifications::Kind::Error,
                );
            }
        }
        Event::Removed(id) => {
            BY_USER.with(|b| b.borrow_mut().remove(&id));
            close(id);
        }
    }
}

fn is_active(s: &Snapshot) -> bool {
    matches!(
        s.job_status,
        JobStatus::Resuming
            | JobStatus::Downloading
            | JobStatus::Retrying
            | JobStatus::PreparingFile
    )
}

/// `createStatusString`.
fn status_text(s: &Snapshot) -> &'static str {
    if s.status == ItemStatus::Completed {
        return crate::tr::t("finished");
    }
    match &s.job_status {
        JobStatus::Canceled(DownloadError::Cancelled) => crate::tr::t("paused"),
        JobStatus::Canceled(_) => crate::tr::t("error"),
        JobStatus::Downloading => crate::tr::t("downloading"),
        JobStatus::Finished => crate::tr::t("finished"),
        JobStatus::Idle => crate::tr::t("idle"),
        JobStatus::PreparingFile => crate::tr::t("preparing_file"),
        JobStatus::Resuming => crate::tr::t("resuming"),
        JobStatus::Retrying => crate::tr::t("retrying"),
    }
}

/// `RenderProgressBar`'s gradient: 0 primary, 1 success, 2 warning, 3 error, 4 info.
fn bar_kind(s: &Snapshot) -> i32 {
    if s.status == ItemStatus::Completed {
        return 1;
    }
    match &s.job_status {
        JobStatus::Finished => 1,
        JobStatus::Canceled(DownloadError::Cancelled) | JobStatus::Idle => 2,
        JobStatus::Canceled(_) | JobStatus::Retrying => 3,
        JobStatus::PreparingFile => 4,
        JobStatus::Resuming | JobStatus::Downloading => 0,
    }
}

/// `convertTimeRemainingToHumanReadable` with the short names: `1 sa 2 dk 3 sn kaldı`.
pub(crate) fn time_remaining(total: i64) -> String {
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    let mut parts = Vec::new();
    if h > 0 {
        parts.push(crate::tr::tf(
            "relative_time_short_hours",
            &[("hours", &h.to_string())],
        ));
    }
    if m > 0 {
        parts.push(crate::tr::tf(
            "relative_time_short_minutes",
            &[("minutes", &m.to_string())],
        ));
    }
    if s > 0 {
        parts.push(crate::tr::tf(
            "relative_time_short_seconds",
            &[("seconds", &s.to_string())],
        ));
    }
    crate::tr::tf("relative_time_left", &[("time", &parts.join(" "))])
}

/// `getDownloadTitle`: the percent before the name while it downloads.
fn title(s: &Snapshot) -> String {
    match s.percent() {
        Some(p) if s.status != ItemStatus::Completed => format!("{p}% {}", s.name),
        _ => s.name.clone(),
    }
}

fn part_status(status: PartStatus) -> &'static str {
    match status {
        PartStatus::Disconnected => crate::tr::t("disconnected"),
        PartStatus::Idle => crate::tr::t("idle"),
        PartStatus::Completed => crate::tr::t("finished"),
        PartStatus::Receiving => crate::tr::t("downloading"),
        PartStatus::Connecting => crate::tr::t("connecting"),
    }
}

fn part_kind(status: PartStatus) -> i32 {
    match status {
        PartStatus::Idle => 0,
        PartStatus::Connecting => 1,
        PartStatus::Receiving => 2,
        PartStatus::Completed => 3,
        PartStatus::Disconnected => 4,
    }
}

/// `pageStatesStorage.json` → `downloadPage.showPartInfo` (false by default).
fn show_part_info(config: &std::path::Path) -> bool {
    let text = std::fs::read_to_string(config.join("pageStatesStorage.json")).unwrap_or_default();
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get("downloadPage")?.get("showPartInfo")?.as_bool())
        .unwrap_or(false)
}

fn save_show_part_info(config: &std::path::Path, show: bool) {
    let path = config.join("pageStatesStorage.json");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut root = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    if !root
        .get("downloadPage")
        .is_some_and(serde_json::Value::is_object)
    {
        root["downloadPage"] = serde_json::json!({});
    }
    root["downloadPage"]["showPartInfo"] = serde_json::json!(show);
    if let Ok(text) = serde_json::to_string_pretty(&root) {
        let _ = std::fs::write(path, text);
    }
}

/// `DesktopExtraDownloadItemSettings` in `download_db/extra_download_settings/<id>.json`:
/// "shut the computer down when it ends".
fn extra_settings_file(config: &std::path::Path, id: u64) -> std::path::PathBuf {
    config
        .join("download_db")
        .join("extra_download_settings")
        .join(format!("{id}.json"))
}

fn extra_settings(config: &std::path::Path, id: u64) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(extra_settings_file(config, id)).ok()?;
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .filter(serde_json::Value::is_object)
}

pub(crate) fn shutdown_on_finish(config: &std::path::Path, id: u64) -> bool {
    extra_settings(config, id).is_some_and(|v| {
        v.get("powerActionTypeOnFinish").and_then(|p| p.as_str()) == Some("Shutdown")
    })
}

/// `extractArchiveOnFinish` (not in Kotlin); `default` until the user chose for this download.
fn extract_on_finish(config: &std::path::Path, id: u64, default: bool) -> bool {
    extra_settings(config, id)
        .and_then(|v| v.get("extractArchiveOnFinish")?.as_bool())
        .unwrap_or(default)
}

fn set_extract_on_finish(config: &std::path::Path, id: u64, on: bool) {
    set_extra_setting(config, id, "extractArchiveOnFinish", serde_json::json!(on));
}

fn set_shutdown_on_finish(config: &std::path::Path, id: u64, on: bool) {
    let action = if on {
        serde_json::json!("Shutdown")
    } else {
        serde_json::Value::Null
    };
    set_extra_setting(config, id, "powerActionTypeOnFinish", action);
}

/// Changes one key and keeps the others.
fn set_extra_setting(config: &std::path::Path, id: u64, key: &str, new: serde_json::Value) {
    let file = extra_settings_file(config, id);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut value = extra_settings(config, id).unwrap_or_else(|| {
        serde_json::json!({
            "id": id,
            "powerActionTypeOnFinish": null,
            "powerActionUseForceOnFinish": false,
        })
    });
    value[key] = new;
    if let Ok(text) = serde_json::to_string_pretty(&value) {
        let _ = std::fs::write(file, text);
    }
}

impl Dialog {
    fn settings(&self) -> crate::integration::Settings {
        crate::integration::Settings::load(&self.shared.config_dir)
    }

    fn to_front(&self) {
        match &*self.view.borrow() {
            Some(View::Progress(w)) => {
                w.window().set_minimized(false);
                let _ = w.show();
            }
            Some(View::Completed(w)) => {
                w.window().set_minimized(false);
                let _ = w.show();
            }
            None => {}
        }
    }

    fn show_progress(self: &Rc<Self>) {
        let Ok(w) = ProgressWindow::new() else {
            return;
        };
        crate::ui::translate(&w);
        let id = self.id;
        // Not saved, as in Kotlin.
        let table = crate::table::TableState::new(crate::table::PARTS, None);
        crate::table::attach(&w, &Rc::new(RefCell::new(table)), || {});
        w.set_show_parts(show_part_info(&self.shared.config_dir));
        w.set_shutdown_on(shutdown_on_finish(&self.shared.config_dir, id));
        w.set_completion_on(self.settings().show_completion_dialog);
        w.set_extract_on(extract_on_finish(
            &self.shared.config_dir,
            id,
            self.settings().extract_archives,
        ));
        self.fill_settings(&w);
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
        w.on_dismiss(move || close(id));
        w.on_toggle_clicked(move || with_dialog(id, |d| d.toggle()));
        w.on_pause_anyway(move || with_dialog(id, |d| d.pause()));
        w.on_cancel(move || with_dialog(id, |d| d.cancel()));
        w.on_parts_toggled(move |show| {
            with_dialog(id, |d| {
                save_show_part_info(&d.shared.config_dir, show);
                if let Some(View::Progress(w)) = &*d.view.borrow() {
                    w.set_show_parts(show);
                }
            })
        });
        w.on_error_info(move || {
            with_dialog(id, |d| {
                if let Some(s) = d.shared.engine.snapshot(id)
                    && let Some(reason) = s.error.as_ref().and_then(crate::errors::reason)
                {
                    crate::add::show_error_window(&s.link, &reason);
                }
            })
        });
        use crate::extra::Shown;
        w.on_threads_edited(move |t| with_dialog(id, |d| d.edit(|e| Some(e.edit_threads(&t)))));
        w.on_threads_step(move |n| {
            with_dialog(id, |d| {
                d.edit(|e| {
                    e.step_threads(n);
                    None
                })
            })
        });
        w.on_threads_done(move || {
            with_dialog(id, |d| {
                d.edit(|e| {
                    e.threads_done();
                    None
                })
            })
        });
        w.on_speed_toggled(move |on| {
            with_dialog(id, |d| {
                d.edit(|e| {
                    e.toggle_speed(on);
                    None
                })
            })
        });
        w.on_speed_edited(move |t| with_dialog(id, |d| d.edit(|e| Some(e.edit_speed(&t)))));
        w.on_speed_step(move |n| {
            with_dialog(id, |d| {
                d.edit(|e| {
                    e.step_speed(n);
                    None
                })
            })
        });
        w.on_speed_done(move || {
            with_dialog(id, |d| {
                d.edit(|e| {
                    e.speed_done();
                    None::<Shown>
                })
            })
        });
        w.on_unit_picked(move |u| {
            with_dialog(id, |d| {
                d.edit(|e| {
                    e.pick_unit(u as usize);
                    None
                })
            })
        });
        w.on_shutdown_toggled(move |on| {
            with_dialog(id, |d| set_shutdown_on_finish(&d.shared.config_dir, id, on))
        });
        w.on_extract_toggled(move |on| {
            with_dialog(id, |d| set_extract_on_finish(&d.shared.config_dir, id, on))
        });
        w.on_completion_toggled(move |on| with_dialog(id, |d| d.completion.set(Some(on))));
        if w.show().is_ok() {
            crate::add::center(&w, 450.0, if w.get_show_parts() { 440.0 } else { 290.0 });
        }
        *self.view.borrow_mut() = Some(View::Progress(w));
    }

    fn show_completed(self: &Rc<Self>, s: &Snapshot) {
        let Ok(w) = CompletedWindow::new() else {
            return;
        };
        crate::ui::translate(&w);
        let id = self.id;
        w.set_window_title(s.name.clone().into());
        w.set_name(s.name.clone().into());
        w.set_size(human_size(s.content_length).into());
        w.set_file_icon(crate::add::file_icon(
            &self.shared.categories.all(),
            &s.name,
        ));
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
        #[cfg(windows)]
        w.on_drag_file({
            let (weak, engine) = (w.as_weak(), self.shared.engine.clone());
            move || {
                if let Some(w) = weak.upgrade() {
                    crate::dnd::start(&w, &engine, vec![id as i64]);
                }
            }
        });
        w.on_dismiss(move || close(id));
        // `openFile` and `openFolder` close the window too.
        w.on_open_file(move || {
            with_dialog(id, |d| {
                if let Some(s) = d.shared.engine.snapshot(id) {
                    crate::opener::open_file(&s);
                }
                let _ = d;
            });
            close(id);
        });
        w.on_open_folder(move || {
            with_dialog(id, |d| {
                if let Some(s) = d.shared.engine.snapshot(id) {
                    crate::opener::open_folder(&s);
                }
                let _ = d;
            });
            close(id);
        });
        if w.show().is_ok() {
            crate::add::center(&w, 450.0, 160.0);
        }
        *self.view.borrow_mut() = Some(View::Completed(w));
    }

    /// A change of the thread count or the speed limit, written to the download at once.
    fn edit(&self, f: impl FnOnce(&mut crate::extra::Extra) -> Option<crate::extra::Shown>) {
        let shown = f(&mut self.extra.borrow_mut());
        let (connections, limit) = {
            let e = self.extra.borrow();
            (e.connections(), e.speed_limit)
        };
        self.shared.engine.set_connections(self.id, connections);
        self.shared.engine.set_speed_limit(self.id, limit);
        if let Some(View::Progress(w)) = &*self.view.borrow() {
            let (speed, threads) = (w.get_speed_text(), w.get_threads_text());
            self.fill_settings(w);
            if shown == Some(crate::extra::Shown::Typed) {
                w.set_speed_text(speed);
                w.set_threads_text(threads);
            }
        }
    }

    fn fill_settings(&self, w: &ProgressWindow) {
        let e = self.extra.borrow();
        w.set_threads_text(e.threads_text().into());
        w.set_threads_describe(e.threads_describe().into());
        w.set_speed_on(e.speed_on());
        w.set_speed_text(e.speed_text().into());
        w.set_speed_unit(e.unit_text().into());
        w.set_speed_describe(e.speed_describe().into());
    }

    /// `toggle`: pause what runs, resume what does not.
    fn toggle(&self) {
        let Some(s) = self.shared.engine.snapshot(self.id) else {
            return;
        };
        if crate::ui::pausable(&s) {
            self.pause();
        } else {
            let (manual, id) = (self.shared.manual.clone(), self.id);
            self.shared.runtime.spawn(async move { manual.resume(id) });
        }
    }

    fn pause(&self) {
        let (manual, id) = (self.shared.manual.clone(), self.id);
        self.shared
            .runtime
            .spawn(async move { manual.pause(id).await });
    }

    /// `cancel`: reset with "delete the partial file", else pause; the window closes.
    fn cancel(&self) {
        let (engine, manual, id) = (
            self.shared.engine.clone(),
            self.shared.manual.clone(),
            self.id,
        );
        let reset = self.settings().delete_partial_on_cancel;
        self.shared.runtime.spawn(async move {
            if reset {
                engine.reset(id).await;
            } else {
                manual.pause(id).await;
            }
        });
        close(self.id);
    }

    fn refresh(self: &Rc<Self>) {
        let Some(s) = self.shared.engine.snapshot(self.id) else {
            close(self.id);
            return;
        };
        let is_progress = matches!(&*self.view.borrow(), Some(View::Progress(_)));
        if is_progress && s.status == ItemStatus::Completed {
            // It ended while its progress showed: the completion window, or nothing.
            let show = self
                .completion
                .get()
                .unwrap_or_else(|| self.settings().show_completion_dialog);
            if let Some(View::Progress(w)) = self.view.borrow_mut().take() {
                let _ = w.hide();
            }
            if show {
                self.show_completed(&s);
            } else {
                close(self.id);
            }
            return;
        }
        let view = self.view.borrow();
        let Some(View::Progress(w)) = &*view else {
            return;
        };
        // The speed meter of the main list (one `DownloadMonitor` in Kotlin), 0 when not active.
        let speed = if is_active(&s) {
            crate::speed_meter::speed(self.id).max(0)
        } else {
            0
        };
        w.set_is_archive(crate::extract::stem(&s.name).is_some());
        w.set_window_title(title(&s).into());
        #[cfg(windows)]
        crate::taskbar::show(w.window(), &s);
        let limited = s.speed_limit > 0 || self.shared.engine.global_speed_limit() > 0;
        let mut status = status_text(&s).to_string();
        if let JobStatus::Canceled(e) = &s.job_status
            && let Some(reason) = crate::errors::reason(e)
        {
            status = format!("{status} - {}", reason.title);
        }
        if self.shared.manual.is_waiting(self.id) {
            status = crate::tr::t("waiting").to_string();
        }
        let size = if s.kind == atlas_engine::Kind::Hls {
            s.duration.map_or_else(
                || crate::tr::t("unknown").to_string(),
                crate::add::duration_text,
            )
        } else {
            human_size(s.content_length)
        };
        let mut downloaded = human_size(s.downloaded);
        if let Some(p) = s.percent() {
            downloaded = format!("{downloaded} ({p}%)");
        }
        let remaining = s.remaining(speed).map_or_else(String::new, time_remaining);
        let line = |name: &str, value: String, kind: i32| InfoLine {
            name: name.into(),
            value: value.into(),
            kind,
        };
        let info = vec![
            line(crate::tr::t("name"), s.name.clone(), 0),
            line(crate::tr::t("status"), status, 0),
            line(crate::tr::t("size"), size, 0),
            line(crate::tr::t("parts_info_downloaded_size"), downloaded, 0),
            line(
                crate::tr::t("speed"),
                format!(
                    "{}{}",
                    crate::ui::human_speed(speed),
                    if limited {
                        format!(" ({})", crate::tr::t("limited"))
                    } else {
                        String::new()
                    }
                ),
                0,
            ),
            line(crate::tr::t("time_left"), remaining, 0),
            match s.supports_resume {
                Some(true) => line(
                    crate::tr::t("resume_support"),
                    crate::tr::t("yes").into(),
                    2,
                ),
                Some(false) => line(crate::tr::t("resume_support"), crate::tr::t("no").into(), 1),
                None => line(
                    crate::tr::t("resume_support"),
                    crate::tr::t("unknown").into(),
                    0,
                ),
            },
        ];
        w.set_info(ModelRc::new(VecModel::from(info)));
        let progress = match s.job_status {
            JobStatus::PreparingFile => s.prepare_percent,
            _ => s.percent(),
        };
        w.set_progress(progress.map_or(-1.0, |p| p as f32 / 100.0));
        w.set_bar_kind(bar_kind(&s));
        let active = is_active(&s);
        w.set_active(active);
        w.set_has_error(s.error.as_ref().and_then(crate::errors::reason).is_some());
        w.set_toggle(if crate::ui::pausable(&s) { 2 } else { 1 });
        w.set_toggle_danger(active && s.supports_resume != Some(true));
        w.set_cancel_icon(self.settings().delete_partial_on_cancel);
        // Parts: the bar shows all, the table the active ones (`onlyActiveParts`).
        let total = s.content_length;
        let count = s.parts.len();
        let line_of = |n: usize, p: &atlas_engine::PartView| PartLine {
            number: (n + 1).to_string().into(),
            status: part_status(p.status).into(),
            downloaded: human_size(p.downloaded).into(),
            total: p
                .length
                .map_or_else(|| crate::tr::t("unknown").to_string(), human_size)
                .into(),
            weight: if s.kind == atlas_engine::Kind::Hls {
                1.0 / count.max(1) as f32
            } else {
                match p.length {
                    Some(l) if total > 0 && l > 0 => l as f32 / total as f32,
                    _ => 0.0,
                }
            },
            progress: p.percent().map_or(0.0, |v| v as f32 / 100.0),
            kind: part_kind(p.status),
        };
        let mut sorted: Vec<&atlas_engine::PartView> = s.parts.iter().collect();
        sorted.sort_by_key(|p| p.id);
        let bar: Vec<PartLine> = sorted
            .iter()
            .enumerate()
            .map(|(n, p)| line_of(n, p))
            .filter(|l| l.weight > 0.0)
            .collect();
        let table: Vec<PartLine> = s
            .parts
            .iter()
            .filter(|p| {
                matches!(
                    p.status,
                    PartStatus::Disconnected | PartStatus::Receiving | PartStatus::Connecting
                )
            })
            .enumerate()
            .map(|(n, p)| line_of(n, p))
            .collect();
        w.set_parts(ModelRc::new(VecModel::from(bar)));
        w.set_active_parts(ModelRc::new(VecModel::from(table)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_time_short_names() {
        assert_eq!(time_remaining(3723), "1 sa 2 dk 3 sn kaldı");
        assert_eq!(time_remaining(60), "1 dk kaldı");
        assert_eq!(time_remaining(5), "5 sn kaldı");
    }

    #[test]
    fn the_options_of_a_download_keep_each_other() {
        let config = std::env::temp_dir().join(format!("atlas-options-{}", std::process::id()));
        assert!(!extract_on_finish(&config, 4, false));
        assert!(extract_on_finish(&config, 4, true), "the setting decides");
        set_extract_on_finish(&config, 4, false);
        set_shutdown_on_finish(&config, 4, true);
        assert!(!extract_on_finish(&config, 4, true), "the download decides");
        assert!(shutdown_on_finish(&config, 4));
        set_extract_on_finish(&config, 4, true);
        assert!(extract_on_finish(&config, 4, false) && shutdown_on_finish(&config, 4));
        let _ = std::fs::remove_dir_all(&config);
    }
}
