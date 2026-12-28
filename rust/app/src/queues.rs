//! The queues window (`QueuesComponent`, `QueueInfoComponent`, `QueuesPage.kt`) and the new
//! queue window (`NewQueueDialog`). One queues window at a time (`showQueuesSlot`); opening it
//! again brings it to the front with the asked queue selected. The configuration of the
//! selected queue is written to it at each change; the list, the active marks and the items are
//! read again each second.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use atlas_engine::queue::{DayOfWeek, QueueEvent, QueueModel};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::add::Shared;
use crate::ui::{NewQueueWindow, QueueItemLine, QueueLine, QueuesWindow};

const DAYS: [DayOfWeek; 7] = [
    DayOfWeek::Monday,
    DayOfWeek::Tuesday,
    DayOfWeek::Wednesday,
    DayOfWeek::Thursday,
    DayOfWeek::Friday,
    DayOfWeek::Saturday,
    DayOfWeek::Sunday,
];

thread_local! {
    static OPEN: RefCell<Option<Rc<Queues>>> = const { RefCell::new(None) };
    static NEW_QUEUE: RefCell<Option<NewQueueWindow>> = const { RefCell::new(None) };
}

struct Queues {
    window: QueuesWindow,
    shared: Rc<Shared>,
    timer: slint::Timer,
    selected: Cell<i64>,
    /// `selectedListItems` and `lastSelectedItem` of the items page.
    item_selection: RefCell<Vec<i64>>,
    last_item: Cell<Option<i64>>,
    /// The max concurrent field (`IntConfigurable`, 1 to 32).
    max: Cell<i32>,
    max_wrong: Cell<bool>,
}

/// Rows of a list that is refreshed while the user presses or drags one of them: the model
/// stays, a new one would take the pressed row away.
fn show_rows<T: Clone + PartialEq + 'static>(
    model: &ModelRc<T>,
    rows: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    match slint::Model::as_any(model).downcast_ref::<VecModel<T>>() {
        Some(model) => crate::ui::sync_rows(model, rows),
        None => set(ModelRc::new(VecModel::from(rows))),
    }
}

/// `openQueues(openQueueId)`.
pub fn open(queue: Option<i64>) {
    if let Some(q) = OPEN.with(|o| o.borrow().clone()) {
        if let Some(id) = queue {
            q.select(id);
        }
        q.window.window().set_minimized(false);
        let _ = q.window.show();
        return;
    }
    let Some(shared) = crate::add::shared() else {
        return;
    };
    let Ok(window) = QueuesWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    let q = Rc::new(Queues {
        window,
        shared,
        timer: slint::Timer::default(),
        selected: Cell::new(atlas_engine::queue::MAIN_QUEUE_ID),
        item_selection: RefCell::new(Vec::new()),
        last_item: Cell::new(None),
        max: Cell::new(2),
        max_wrong: Cell::new(false),
    });
    q.wire();
    q.select(queue.unwrap_or(atlas_engine::queue::MAIN_QUEUE_ID));
    q.timer
        .start(slint::TimerMode::Repeated, Duration::from_secs(1), || {
            with_open(|q| q.refresh());
        });
    if q.window.show().is_ok() {
        crate::add::center(&q.window, 800.0, 600.0);
    }
    OPEN.with(|o| *o.borrow_mut() = Some(q));
}

fn with_open(f: impl FnOnce(&Rc<Queues>)) {
    if let Some(q) = OPEN.with(|o| o.borrow().clone()) {
        f(&q);
    }
}

fn close() {
    if let Some(q) = OPEN.with(|o| o.borrow_mut().take()) {
        q.timer.stop();
        let _ = q.window.hide();
    }
}

/// `DesktopExtraQueueSettings` in `download_db/extra_queue_settings/<id>.json`.
fn extra_file(config: &Path, id: i64) -> PathBuf {
    config
        .join("download_db")
        .join("extra_queue_settings")
        .join(format!("{id}.json"))
}

pub(crate) fn shutdown_on_finish(config: &Path, id: i64) -> bool {
    std::fs::read_to_string(extra_file(config, id))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .is_some_and(|v| {
            v.get("powerActionTypeOnFinish").and_then(|p| p.as_str()) == Some("Shutdown")
        })
}

fn set_shutdown_on_finish(config: &Path, id: i64, on: bool) {
    let file = extra_file(config, id);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let value = serde_json::json!({
        "id": id,
        "powerActionTypeOnFinish": if on { serde_json::json!("Shutdown") } else { serde_json::Value::Null },
        "powerActionUseForceOnFinish": false,
    });
    if let Ok(text) = serde_json::to_string_pretty(&value) {
        let _ = std::fs::write(file, text);
    }
}

/// `DesktopOnQueueEventActionProvider`: a queue with "shut down on completion" shuts the
/// computer down when its work ends or its end time comes.
pub fn on_queue_event(event: QueueEvent) {
    let Some(shared) = crate::add::shared() else {
        return;
    };
    let (id, reason) = match event {
        QueueEvent::BecomesEmpty(id) => (id, crate::power::Reason::QueueWorkFinished),
        QueueEvent::EndTimeReached(id, _) => (id, crate::power::Reason::QueueEndTimeReached),
        QueueEvent::StartTimeReached(..) => return,
    };
    if shutdown_on_finish(&shared.config_dir, id) {
        crate::power::initiate(reason);
    }
}

/// `IntTextField` of a time part: the number in its range, shown with two digits.
fn time_part(text: &str, max: u32) -> Option<u32> {
    text.trim().parse::<u32>().ok().map(|v| v.min(max))
}

fn split_time(time: &str) -> (u32, u32) {
    let mut parts = time.split(':');
    let h = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let m = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (h, m)
}

impl Queues {
    fn model(&self) -> Option<QueueModel> {
        self.shared
            .queues
            .get(self.selected.get())
            .ok()
            .map(|q| q.model())
    }

    fn queue(&self) -> Option<std::sync::Arc<atlas_engine::queue::DownloadQueue>> {
        self.shared.queues.get(self.selected.get()).ok()
    }

    /// `onQueueSelected`: the configuration is shown again for it.
    fn select(&self, id: i64) {
        if self.shared.queues.get(id).is_err() {
            return;
        }
        self.selected.set(id);
        self.item_selection.borrow_mut().clear();
        self.last_item.set(None);
        self.fill_config();
        self.refresh();
    }

    fn fill_config(&self) {
        let Some(m) = self.model() else {
            return;
        };
        let w = &self.window;
        w.set_name_text(m.name.clone().into());
        w.set_name_describe(crate::tr::tf("queue_name_describe", &[("value", &m.name)]).into());
        self.max.set(m.max_concurrent);
        self.max_wrong.set(false);
        w.set_max_text(m.max_concurrent.to_string().into());
        w.set_max_describe(m.max_concurrent.to_string().into());
        w.set_stop_on_empty(m.stop_queue_on_empty);
        w.set_shutdown(shutdown_on_finish(&self.shared.config_dir, m.id));
        self.fill_schedule(&m);
    }

    fn fill_schedule(&self, m: &QueueModel) {
        let w = &self.window;
        let t = &m.scheduled_times;
        w.set_scheduler(t.enabled_start_time || t.enabled_end_time);
        w.set_days(ModelRc::new(VecModel::from(
            DAYS.iter()
                .map(|d| t.days_of_week.contains(d))
                .collect::<Vec<bool>>(),
        )));
        w.set_start_on(t.enabled_start_time);
        w.set_stop_on(t.enabled_end_time);
        let (sh, sm) = split_time(&t.start_time);
        let (eh, em) = split_time(&t.end_time);
        w.set_start_hour(format!("{sh:02}").into());
        w.set_start_minute(format!("{sm:02}").into());
        w.set_stop_hour(format!("{eh:02}").into());
        w.set_stop_minute(format!("{em:02}").into());
    }

    fn refresh(&self) {
        let w = &self.window;
        let all = self.shared.queues.all();
        if !all.iter().any(|q| q.id == self.selected.get()) {
            // `getNearest`: the deleted queue's place, else the first.
            self.selected.set(atlas_engine::queue::MAIN_QUEUE_ID);
            self.fill_config();
        }
        let lines: Vec<QueueLine> = all
            .iter()
            .map(|q| QueueLine {
                id: q.id as i32,
                name: q.model().name.into(),
                active: q.is_active(),
            })
            .collect();
        show_rows(&w.get_queues(), lines, |m| w.set_queues(m));
        w.set_selected(self.selected.get() as i32);
        w.set_can_delete(self.shared.queues.can_delete(self.selected.get()));
        w.set_selected_active(self.queue().is_some_and(|q| q.is_active()));
        // Items: the queue's downloads that exist, in its order.
        let Some(m) = self.model() else {
            return;
        };
        self.item_selection
            .borrow_mut()
            .retain(|id| m.queue_items.contains(id));
        let selection = self.item_selection.borrow().clone();
        let items: Vec<QueueItemLine> = m
            .queue_items
            .iter()
            .filter_map(|&id| {
                let s = self.shared.engine.snapshot(u64::try_from(id).ok()?)?;
                Some(QueueItemLine {
                    id: id as i32,
                    name: s.name.clone().into(),
                    active: matches!(
                        s.job_status,
                        atlas_engine::JobStatus::Resuming
                            | atlas_engine::JobStatus::Downloading
                            | atlas_engine::JobStatus::Retrying
                            | atlas_engine::JobStatus::PreparingFile
                    ),
                    selected: selection.contains(&id),
                })
            })
            .collect();
        show_rows(&w.get_items(), items, |m| w.set_items(m));
        w.set_has_item_selection(!selection.is_empty());
    }

    fn visible_items(&self) -> Vec<i64> {
        let Some(m) = self.model() else {
            return Vec::new();
        };
        m.queue_items
            .into_iter()
            .filter(|&id| {
                u64::try_from(id)
                    .ok()
                    .and_then(|i| self.shared.engine.snapshot(i))
                    .is_some()
            })
            .collect()
    }

    /// `setSelectedItem`: Ctrl toggles, Shift selects the range from the last one, a plain
    /// press selects the item alone (or nothing when it was the only one).
    fn item_pressed(&self, id: i64, ctrl: bool, shift: bool) {
        let available = self.visible_items();
        let mut sel = self.item_selection.borrow_mut();
        let selected = !sel.contains(&id);
        if ctrl {
            self.last_item.set(Some(id));
            if sel.contains(&id) {
                sel.retain(|x| *x != id);
            } else {
                sel.push(id);
            }
        } else if shift {
            let from = self
                .last_item
                .get()
                .and_then(|l| available.iter().position(|x| *x == l));
            let to = available.iter().position(|x| *x == id);
            if let (Some(a), Some(b)) = (from, to) {
                *sel = available[a.min(b)..=a.max(b)].to_vec();
            } else {
                self.last_item.set(Some(id));
                *sel = vec![id];
            }
        } else if selected {
            self.last_item.set(Some(id));
            *sel = vec![id];
        } else {
            self.last_item.set(None);
            sel.clear();
        }
        drop(sel);
        self.refresh();
    }

    /// `swapItem`: the item at `from` was dragged to `to`; the selected ones go along. The
    /// place it has then: it stays when the selection meets the end of the list.
    fn item_dragged(&self, from: i32, to: i32) -> i32 {
        let shown = self.visible_items();
        let id = usize::try_from(from)
            .ok()
            .and_then(|i| shown.get(i).copied());
        let (Some(id), Some(queue)) = (id, self.queue()) else {
            return from;
        };
        let mut ids = self.item_selection.borrow().clone();
        if !ids.contains(&id) {
            ids.push(id);
        }
        // One place at a time: `move` swaps, so a longer step would mix the items between.
        for _ in 0..(to - from).abs() {
            queue.move_items(&ids, i64::from((to - from).signum()));
        }
        self.refresh();
        self.visible_items()
            .iter()
            .position(|x| *x == id)
            .map_or(from, |i| i as i32)
    }

    fn edit_max(&self, value: i32) {
        let v = value.clamp(1, 32);
        self.max.set(v);
        self.window.set_max_describe(v.to_string().into());
        if let Some(q) = self.queue() {
            q.set_max_concurrent(&self.shared.engine, v);
        }
    }

    fn set_time(&self, which: i32, part: i32, value: u32) {
        let Some(q) = self.queue() else {
            return;
        };
        q.set_scheduled_times(|t| {
            let time = if which == 0 {
                &mut t.start_time
            } else {
                &mut t.end_time
            };
            let (mut h, mut m) = split_time(time);
            if part == 0 {
                h = value.min(23);
            } else {
                m = value.min(59);
            }
            *time = format!("{h:02}:{m:02}");
        });
    }

    fn wire(self: &Rc<Self>) {
        let w = &self.window;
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
                    let max = !w.window().is_maximized();
                    w.window().set_maximized(max);
                    w.set_window_maximized(max);
                }
            }
        });
        w.on_dismiss(close);
        w.on_select_queue(|id| with_open(|q| q.select(i64::from(id))));
        w.on_add_queue(open_new_queue);
        w.on_remove_queue(|| {
            with_open(|q| {
                let id = q.selected.get();
                if q.shared.queues.can_delete(id) {
                    q.shared.queues.delete_queue(id);
                    let _ = std::fs::remove_file(extra_file(&q.shared.config_dir, id));
                    q.select(atlas_engine::queue::MAIN_QUEUE_ID);
                }
            })
        });
        w.on_toggle_queue(|| {
            with_open(|q| {
                let Some(queue) = q.queue() else {
                    return;
                };
                let engine = q.shared.engine.clone();
                if queue.is_active() {
                    q.shared
                        .runtime
                        .spawn(async move { queue.stop(&engine).await });
                } else {
                    q.shared.runtime.spawn(async move { queue.start(&engine) });
                }
            })
        });
        // `StringConfigurable` with `validate = 1..32 characters`.
        w.on_name_edited(|text| {
            with_open(|q| {
                let len = text.chars().count();
                if (1..=32).contains(&len)
                    && let Some(queue) = q.queue()
                {
                    queue.set_name(&text);
                    q.window.set_name_describe(
                        crate::tr::tf("queue_name_describe", &[("value", &text)]).into(),
                    );
                }
            })
        });
        w.on_max_edited(|text| {
            with_open(|q| {
                if text.trim().is_empty() {
                    q.max_wrong.set(true);
                    return;
                }
                match text.trim().parse::<i64>() {
                    Ok(v) => {
                        q.max_wrong.set(false);
                        let clamped = v.clamp(1, 32);
                        q.edit_max(clamped as i32);
                        if clamped != v {
                            q.window.set_max_text(clamped.to_string().into());
                        }
                    }
                    Err(_) => q.window.set_max_text(q.max.get().to_string().into()),
                }
            })
        });
        w.on_max_step(|d| {
            with_open(|q| {
                q.max_wrong.set(false);
                q.edit_max(q.max.get() + d);
                q.window.set_max_text(q.max.get().to_string().into());
            })
        });
        w.on_max_done(|| {
            with_open(|q| {
                if q.max_wrong.replace(false) {
                    q.edit_max(1);
                }
                q.window.set_max_text(q.max.get().to_string().into());
            })
        });
        w.on_stop_on_empty_toggled(|on| {
            with_open(|q| {
                if let Some(queue) = q.queue() {
                    queue.set_stop_queue_on_empty(&q.shared.engine, on);
                }
            })
        });
        w.on_shutdown_toggled(|on| {
            with_open(|q| set_shutdown_on_finish(&q.shared.config_dir, q.selected.get(), on))
        });
        w.on_scheduler_toggled(|on| {
            with_open(|q| {
                if let Some(queue) = q.queue() {
                    queue.set_scheduled_times(|t| {
                        t.enabled_start_time = on;
                        t.enabled_end_time = on;
                    });
                }
                if let Some(m) = q.model() {
                    q.fill_schedule(&m);
                }
            })
        });
        w.on_day_toggled(|i| {
            with_open(|q| {
                let Some(day) = DAYS.get(i as usize).copied() else {
                    return;
                };
                if let Some(queue) = q.queue() {
                    // `validate { it.isNotEmpty() }`: the last day stays.
                    queue.set_scheduled_times(|t| {
                        if t.days_of_week.contains(&day) {
                            if t.days_of_week.len() > 1 {
                                t.days_of_week.retain(|d| *d != day);
                            }
                        } else {
                            t.days_of_week.push(day);
                            t.days_of_week
                                .sort_by_key(|d| DAYS.iter().position(|x| x == d));
                        }
                    });
                }
                if let Some(m) = q.model() {
                    q.fill_schedule(&m);
                }
            })
        });
        w.on_start_toggled(|on| {
            with_open(|q| {
                if let Some(queue) = q.queue() {
                    queue.set_scheduled_times(|t| t.enabled_start_time = on);
                }
                if let Some(m) = q.model() {
                    q.fill_schedule(&m);
                }
            })
        });
        w.on_stop_toggled(|on| {
            with_open(|q| {
                if let Some(queue) = q.queue() {
                    queue.set_scheduled_times(|t| t.enabled_end_time = on);
                }
                if let Some(m) = q.model() {
                    q.fill_schedule(&m);
                }
            })
        });
        w.on_time_edited(|which, part, text| {
            with_open(|q| {
                if let Some(v) = time_part(&text, if part == 0 { 23 } else { 59 }) {
                    q.set_time(which, part, v);
                }
            })
        });
        w.on_time_step(|which, part, d| {
            with_open(|q| {
                let Some(m) = q.model() else {
                    return;
                };
                let t = if which == 0 {
                    &m.scheduled_times.start_time
                } else {
                    &m.scheduled_times.end_time
                };
                let (h, mi) = split_time(t);
                let (current, max) = if part == 0 { (h, 23) } else { (mi, 59) };
                let next = (i64::from(current) + i64::from(d)).clamp(0, max) as u32;
                q.set_time(which, part, next);
                if let Some(m) = q.model() {
                    q.fill_schedule(&m);
                }
            })
        });
        w.on_time_done(|_| {
            with_open(|q| {
                if let Some(m) = q.model() {
                    q.fill_schedule(&m);
                }
            })
        });
        w.on_item_pressed(|id, ctrl, shift| {
            with_open(|q| q.item_pressed(i64::from(id), ctrl, shift))
        });
        w.on_items_select_all(|| {
            with_open(|q| {
                let all = q.visible_items();
                q.last_item.set(all.last().copied());
                *q.item_selection.borrow_mut() = all;
                q.refresh();
            })
        });
        w.on_items_clear(|| {
            with_open(|q| {
                q.item_selection.borrow_mut().clear();
                q.last_item.set(None);
                q.refresh();
            })
        });
        w.on_items_delete(|| {
            with_open(|q| {
                let ids = q.item_selection.borrow().clone();
                if let Some(queue) = q.queue() {
                    queue.remove(&ids);
                }
                q.refresh();
            })
        });
        w.on_item_dragged(|from, to| {
            let place = Cell::new(from);
            with_open(|q| place.set(q.item_dragged(from, to)));
            place.get()
        });
        w.on_items_move(|d| {
            with_open(|q| {
                let ids = q.item_selection.borrow().clone();
                if let Some(queue) = q.queue() {
                    queue.move_items(&ids, i64::from(d));
                }
                q.refresh();
            })
        });
    }
}

/// `openNewQueueDialog`: one at a time.
pub fn open_new_queue() {
    if let Some(w) = NEW_QUEUE.with(|n| n.borrow().as_ref().map(ComponentHandle::clone_strong)) {
        let _ = w.show();
        return;
    }
    let Ok(w) = NewQueueWindow::new() else {
        return;
    };
    crate::ui::translate(&w);
    w.on_drag({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                crate::add::drag(w.window());
            }
        }
    });
    w.on_dismiss(close_new_queue);
    // `createNewQueue`.
    w.on_create(|name| {
        close_new_queue();
        if let Some(shared) = crate::add::shared() {
            let id = shared.queues.add_queue(&name);
            with_open(|q| q.select(id));
        }
    });
    if w.show().is_ok() {
        crate::add::center(&w, 300.0, 130.0);
    }
    NEW_QUEUE.with(|n| *n.borrow_mut() = Some(w));
}

fn close_new_queue() {
    NEW_QUEUE.with(|n| {
        if let Some(w) = n.borrow_mut().take() {
            let _ = w.hide();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(split_time("02:30"), (2, 30));
        assert_eq!(time_part("75", 59), Some(59));
        assert_eq!(time_part("x", 59), None);
    }
}
