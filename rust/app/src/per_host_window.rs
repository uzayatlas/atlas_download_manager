//! The per-host settings window (`PerHostSettingsPage.kt`, `BasePerHostSettingsComponent`):
//! the hosts of `config/options/perHostSettings.json` on the left, the selected host's
//! settings on the right (host, speed limit, thread count, user name, password, user agent).
//! Changes stay in the window until Güncelle (`saveAndClose`), which is on only while the edited
//! list differs from the saved one; İptal and the close mark drop them.

use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::extra::{Extra, Shown, UNITS};
use crate::per_host::HostSettings;
use crate::ui::{HostLine, PerHostWindow, SettingGroup, SettingRow};

/// `PerHostSettingsItemWithId`: an item and the id it has while the window is open.
#[derive(Clone)]
struct Item {
    id: i32,
    settings: HostSettings,
    /// The speed and thread fields (`ToggleableSpeedLimitConfigurable`, `IntConfigurable`).
    extra: Extra,
}

impl Item {
    fn new(id: i32, settings: HostSettings) -> Self {
        let mut extra = Extra::default();
        extra.set_speed_limit(settings.speed_limit.unwrap_or(0).max(0));
        extra.threads = settings.thread_count.unwrap_or(0).clamp(0, 256);
        Item {
            id,
            settings,
            extra,
        }
    }

    /// The fields back into the item (`unMap`): 0 is no limit and the global thread count.
    fn sync(&mut self) {
        self.settings.speed_limit = (self.extra.speed_limit != 0).then_some(self.extra.speed_limit);
        self.settings.thread_count = (self.extra.threads != 0).then_some(self.extra.threads);
    }
}

struct State {
    saved: Vec<(i32, HostSettings)>,
    edited: Vec<Item>,
    selected: Option<i32>,
    next_id: i32,
}

impl State {
    fn edited_pairs(&self) -> Vec<(i32, HostSettings)> {
        self.edited
            .iter()
            .map(|i| (i.id, i.settings.clone()))
            .collect()
    }

    fn selected_mut(&mut self) -> Option<&mut Item> {
        let id = self.selected?;
        self.edited.iter_mut().find(|i| i.id == id)
    }
}

struct PerHost {
    window: PerHostWindow,
    config_dir: std::path::PathBuf,
    state: RefCell<State>,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<PerHost>>> = const { RefCell::new(None) };
}

fn with_open(f: impl FnOnce(&Rc<PerHost>)) {
    if let Some(p) = OPEN.with(|o| o.borrow().clone()) {
        f(&p);
    }
}

/// `openPerHostSettings(null)`: one window, brought to the front when open.
pub fn open() {
    if let Some(p) = OPEN.with(|o| o.borrow().clone()) {
        p.window.window().set_minimized(false);
        let _ = p.window.show();
        return;
    }
    let Some(shared) = crate::add::shared() else {
        return;
    };
    let Ok(window) = PerHostWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    let loaded = crate::per_host::load(&shared.config_dir);
    let edited: Vec<Item> = loaded
        .into_iter()
        .enumerate()
        .map(|(i, s)| Item::new(i as i32, s))
        .collect();
    let state = State {
        saved: edited.iter().map(|i| (i.id, i.settings.clone())).collect(),
        next_id: edited.len() as i32,
        edited,
        selected: None,
    };
    let p = Rc::new(PerHost {
        window,
        config_dir: shared.config_dir.clone(),
        state: RefCell::new(state),
    });
    p.wire();
    p.fill_list();
    p.fill_page();
    if p.window.show().is_ok() {
        crate::add::center(&p.window, 600.0, 400.0);
    }
    OPEN.with(|o| *o.borrow_mut() = Some(p));
}

fn close() {
    if let Some(p) = OPEN.with(|o| o.borrow_mut().take()) {
        let _ = p.window.hide();
    }
}

fn row(
    key: &str,
    kind: i32,
    title: &str,
    help: &str,
    text: String,
    describe: String,
) -> SettingRow {
    SettingRow {
        key: key.into(),
        kind,
        title: title.into(),
        help: help.into(),
        describe: describe.into(),
        enabled: true,
        text: text.into(),
        ..SettingRow::default()
    }
}

/// `createConfigurableGroupForItem`.
fn groups(item: &Item) -> Vec<SettingGroup> {
    let s = &item.settings;
    let e = &item.extra;
    let mut speed = row(
        "speed",
        7,
        crate::tr::t("download_item_settings_speed_limit"),
        crate::tr::t("download_item_settings_speed_limit_description"),
        e.speed_text(),
        e.speed_describe(),
    );
    speed.on = e.speed_on();
    speed.index = UNITS
        .iter()
        .position(|(u, _)| *u == e.unit_text())
        .unwrap_or(0) as i32;
    speed.options = ModelRc::new(VecModel::from(
        UNITS
            .iter()
            .map(|(u, _)| (*u).into())
            .collect::<Vec<slint::SharedString>>(),
    ));
    let group = |rows: Vec<SettingRow>| SettingGroup {
        rows: ModelRc::new(VecModel::from(rows)),
        show_nested: true,
        ..SettingGroup::default()
    };
    vec![
        group(vec![row(
            "host",
            2,
            crate::tr::t("settings_per_host_settings_host"),
            crate::tr::t("settings_per_host_settings_host_description"),
            s.host.clone(),
            String::new(),
        )]),
        group(vec![
            speed,
            row(
                "threads",
                1,
                crate::tr::t("download_item_settings_thread_count"),
                crate::tr::t("download_item_settings_thread_count_description"),
                e.threads_text(),
                e.threads_describe(),
            ),
        ]),
        group(vec![
            row(
                "username",
                2,
                crate::tr::t("username"),
                crate::tr::t("download_item_settings_username_description"),
                s.username.clone().unwrap_or_default(),
                String::new(),
            ),
            row(
                "password",
                2,
                crate::tr::t("password"),
                crate::tr::t("download_item_settings_password_description"),
                s.password.clone().unwrap_or_default(),
                String::new(),
            ),
        ]),
        group(vec![row(
            "userAgent",
            2,
            crate::tr::t("settings_default_user_agent"),
            crate::tr::t("settings_default_user_agent_description"),
            s.user_agent.clone().unwrap_or_default(),
            String::new(),
        )]),
    ]
}

/// `takeIf { it.isNotBlank() }`.
fn not_blank(text: &str) -> Option<String> {
    (!text.trim().is_empty()).then(|| text.to_string())
}

impl PerHost {
    /// The host list (`filteredHosts`: the search inside the host, without case) and Güncelle.
    fn fill_list(&self) {
        let st = self.state.borrow();
        let search = self.window.get_search().to_lowercase();
        let lines: Vec<HostLine> = st
            .edited
            .iter()
            .filter(|i| search.is_empty() || i.settings.host.to_lowercase().contains(&search))
            .map(|i| HostLine {
                id: i.id,
                name: if i.settings.host.trim().is_empty() {
                    crate::tr::t("settings_per_host_settings_new_host").into()
                } else {
                    i.settings.host.clone().into()
                },
            })
            .collect();
        self.window.set_hosts(ModelRc::new(VecModel::from(lines)));
        self.window.set_selected(st.selected.unwrap_or(-1));
        self.window.set_can_save(st.saved != st.edited_pairs());
    }

    /// The selected item's settings, made again (the fields lose the focus, as the
    /// `clearFocus` on a new selection).
    fn fill_page(&self) {
        let st = self.state.borrow();
        let groups = st
            .selected
            .and_then(|id| st.edited.iter().find(|i| i.id == id))
            .map(groups)
            .unwrap_or_default();
        self.window.set_groups(ModelRc::new(VecModel::from(groups)));
    }

    /// The describe lines again, without touching the field being typed in.
    fn refresh_describe(&self) {
        let st = self.state.borrow();
        let Some(item) = st
            .selected
            .and_then(|id| st.edited.iter().find(|i| i.id == id))
        else {
            return;
        };
        let fresh = groups(item);
        let shown = self.window.get_groups();
        for (gi, g) in fresh.iter().enumerate() {
            let Some(old) = slint::Model::row_data(&shown, gi) else {
                continue;
            };
            for ri in 0..slint::Model::row_count(&g.rows) {
                if let (Some(mut r), Some(new)) = (
                    slint::Model::row_data(&old.rows, ri),
                    slint::Model::row_data(&g.rows, ri),
                ) {
                    r.describe = new.describe;
                    slint::Model::set_row_data(&old.rows, ri, r);
                }
            }
        }
    }

    /// Changes the selected item, then shows the list and, when asked, the page again.
    fn change(&self, f: impl FnOnce(&mut Item) -> bool) {
        let rebuild = {
            let mut st = self.state.borrow_mut();
            let Some(item) = st.selected_mut() else {
                return;
            };
            let rebuild = f(item);
            item.sync();
            rebuild
        };
        self.fill_list();
        if rebuild {
            self.fill_page();
        } else {
            self.refresh_describe();
        }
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
                }
            }
        });
        w.on_dismiss(close);
        w.on_search_edited(|| with_open(|p| p.fill_list()));
        w.on_select(|id| {
            with_open(|p| {
                p.state.borrow_mut().selected = Some(id);
                p.fill_list();
                p.fill_page();
            })
        });
        // `onRequestAddNewHostSettingsItem`: a blank host first in the list, selected.
        w.on_add(|| {
            with_open(|p| {
                {
                    let mut st = p.state.borrow_mut();
                    let id = st.next_id;
                    st.next_id += 1;
                    st.edited.insert(0, Item::new(id, HostSettings::default()));
                    st.selected = Some(id);
                }
                p.fill_list();
                p.fill_page();
            })
        });
        // `onRequestDeleteConfig`: the item at the same place is selected next (the last one
        // when the removed item was last), none when the list is empty.
        w.on_remove(|| {
            with_open(|p| {
                {
                    let mut st = p.state.borrow_mut();
                    let Some(id) = st.selected else {
                        return;
                    };
                    let Some(index) = st.edited.iter().position(|i| i.id == id) else {
                        return;
                    };
                    st.edited.remove(index);
                    st.selected = (!st.edited.is_empty())
                        .then(|| st.edited[index.min(st.edited.len() - 1)].id);
                }
                p.fill_list();
                p.fill_page();
            })
        });
        w.on_toggled(|key, on| {
            with_open(|p| {
                if key.as_str() == "speed" {
                    p.change(|i| {
                        i.extra.toggle_speed(on);
                        true
                    });
                }
            })
        });
        w.on_text_edited(|key, text| {
            with_open(|p| {
                p.change(|i| match key.as_str() {
                    "host" => {
                        i.settings.host = text.to_string();
                        false
                    }
                    "username" => {
                        i.settings.username = not_blank(&text);
                        false
                    }
                    "password" => {
                        i.settings.password = not_blank(&text);
                        false
                    }
                    "userAgent" => {
                        i.settings.user_agent = not_blank(&text);
                        false
                    }
                    "speed" => {
                        let was = i.extra.speed_on();
                        i.extra.edit_speed(&text) != Shown::Typed || was != i.extra.speed_on()
                    }
                    "threads" => i.extra.edit_threads(&text) != Shown::Typed,
                    _ => false,
                })
            })
        });
        w.on_step(|key, d| {
            with_open(|p| {
                p.change(|i| {
                    match key.as_str() {
                        "speed" => i.extra.step_speed(d),
                        "threads" => i.extra.step_threads(d),
                        _ => {}
                    }
                    true
                })
            })
        });
        w.on_field_done(|| {
            with_open(|p| {
                p.change(|i| {
                    i.extra.speed_done();
                    i.extra.threads_done();
                    true
                })
            })
        });
        w.on_picked(|key, index| {
            with_open(|p| {
                if key.as_str() == "speed" {
                    p.change(|i| {
                        i.extra.pick_unit(index.max(0) as usize);
                        true
                    });
                }
            })
        });
        // `saveAndClose`.
        w.on_save(|| {
            with_open(|p| {
                let list: Vec<HostSettings> = p
                    .state
                    .borrow()
                    .edited
                    .iter()
                    .map(|i| i.settings.clone())
                    .collect();
                let _ = crate::per_host::save(&p.config_dir, &list);
            });
            close();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_fields() {
        let mut i = Item::new(
            0,
            HostSettings {
                host: "a.com".into(),
                speed_limit: Some(2 * 1024 * 1024),
                thread_count: Some(4),
                ..HostSettings::default()
            },
        );
        assert_eq!(
            (i.extra.speed_text(), i.extra.unit_text()),
            ("2.0".into(), "MiB/s")
        );
        i.extra.toggle_speed(false);
        i.extra.threads = 0;
        i.sync();
        assert_eq!(
            (i.settings.speed_limit, i.settings.thread_count),
            (None, None)
        );
        assert_eq!(not_blank("  "), None);
        assert_eq!(not_blank(" x"), Some(" x".into()));
    }
}
