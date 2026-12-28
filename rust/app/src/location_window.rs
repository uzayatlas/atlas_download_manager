//! `LocationOptionsDialog`: the down mark of a folder field opens it at the pointer. One at a
//! time; it closes when it loses the focus (`BaseOptionDialog`), on Escape or its close mark.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::ui::LocationWindow;

/// What the window shows and does; the closures belong to the add window that opened it.
pub struct Options {
    pub locations: Vec<String>,
    /// `RememberFolderProp.isEnabled`: the folder differs from the default (or category) one.
    pub remember_enabled: bool,
    pub remember: bool,
    /// `categoryName`: `None` for the default download folder.
    pub category_name: Option<String>,
    pub on_pick: Box<dyn Fn(String)>,
    pub on_remove: Box<dyn Fn(String)>,
    pub on_remember: Box<dyn Fn(bool)>,
}

struct Open {
    window: LocationWindow,
    locations: RefCell<Vec<String>>,
    options: Options,
    timer: slint::Timer,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<Open>>> = const { RefCell::new(None) };
}

/// `rememberDescriptionString`.
pub fn remember_text(category_name: Option<&str>) -> String {
    match category_name {
        None => crate::tr::t("set_as_default_download_folder").to_string(),
        Some(name) => crate::tr::tf("set_as_default_download_folder_for", &[("name", name)]),
    }
}

pub fn close() {
    OPEN.with(|o| {
        if let Some(open) = o.borrow_mut().take() {
            open.timer.stop();
            let _ = open.window.hide();
        }
    });
}

fn with_open(f: impl FnOnce(&Open)) {
    let open = OPEN.with(|o| o.borrow().clone());
    if let Some(open) = open {
        f(&open);
    }
}

fn show_locations(open: &Open) {
    let list: Vec<slint::SharedString> = open
        .locations
        .borrow()
        .iter()
        .map(|l| l.as_str().into())
        .collect();
    open.window
        .set_locations(ModelRc::new(VecModel::from(list)));
}

pub fn open(options: Options) {
    close();
    let Ok(w) = LocationWindow::new() else {
        return;
    };
    crate::ui::translate_options(&w);
    w.set_remember_enabled(options.remember_enabled);
    w.set_remember(options.remember);
    w.set_remember_text(remember_text(options.category_name.as_deref()).into());
    w.on_dismiss(close);
    w.on_picked(|i| {
        let mut picked = None;
        with_open(|o| {
            picked = o
                .locations
                .borrow()
                .get(usize::try_from(i).unwrap_or(usize::MAX))
                .cloned();
            if let Some(l) = &picked {
                (o.options.on_pick)(l.clone());
            }
        });
        if picked.is_some() {
            close();
        }
    });
    w.on_removed(|i| {
        with_open(|o| {
            let i = usize::try_from(i).unwrap_or(usize::MAX);
            let removed = {
                let mut list = o.locations.borrow_mut();
                (i < list.len()).then(|| list.remove(i))
            };
            if let Some(l) = removed {
                (o.options.on_remove)(l);
                show_locations(o);
            }
        });
    });
    w.on_remember_toggled(|on| with_open(|o| (o.options.on_remember)(on)));
    w.on_drag({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                crate::add::drag(w.window());
            }
        }
    });
    if w.show().is_err() {
        return;
    }
    crate::add::at_pointer(&w);
    let open = Rc::new(Open {
        window: w,
        locations: RefCell::new(options.locations.clone()),
        options,
        timer: slint::Timer::default(),
    });
    show_locations(&open);
    // `BaseOptionDialog` closes the window when it loses the focus.
    let weak = open.window.as_weak();
    let seen = std::cell::Cell::new(false);
    open.timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(150),
        move || {
            use slint::winit_030::WinitWindowAccessor;
            let Some(w) = weak.upgrade() else {
                return;
            };
            let focused = w
                .window()
                .with_winit_window(|w| w.has_focus())
                .unwrap_or(true);
            if focused {
                seen.set(true);
            } else if seen.get() {
                close();
            }
        },
    );
    OPEN.with(|o| *o.borrow_mut() = Some(open));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remember_texts() {
        assert_eq!(remember_text(None), "Varsayılan indirme klasörü yap");
        assert_eq!(
            remember_text(Some("Programs")),
            "\"Programs\" için varsayılan indirme klasörü yap"
        );
    }
}
