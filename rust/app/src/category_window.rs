//! `CategoryComponent` with `NewCategory` in its window: a new category (the + of the add
//! windows, Kategori Ekle) or an existing one (Kategoriyi Düzenle). One window at a time: the
//! same category brings it to the middle again, another one replaces it (Kotlin keeps one
//! window per category).

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::add::{Shared, can_use_as_folder, center, drag};
use crate::categories::NewCategory;
use crate::ui::{CATEGORY_ICONS, CategoryWindow};

struct Open {
    /// `id`: -1 for a new category (`isEditMode` is `id >= 0`).
    id: i64,
    window: CategoryWindow,
    shared: Rc<Shared>,
    /// The chosen icon in `CATEGORY_ICONS`; `None` before one is picked.
    icon: Option<usize>,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<RefCell<Open>>>> = const { RefCell::new(None) };
}

/// `canSubmit`: an icon, a name, and a folder that can be written when it is used.
pub fn can_submit(icon: bool, name: &str, use_path: bool, path: &str) -> bool {
    icon && !name.trim().is_empty() && (!use_path || can_use_as_folder(Path::new(path)))
}

fn close() {
    OPEN.with(|o| {
        if let Some(open) = o.borrow_mut().take() {
            let _ = open.borrow().window.hide();
        }
    });
}

fn with_open(f: impl FnOnce(&mut Open)) {
    let open = OPEN.with(|o| o.borrow().clone());
    if let Some(open) = open {
        f(&mut open.borrow_mut());
    }
}

fn refresh(open: &Open) {
    let w = &open.window;
    w.set_has_icon(open.icon.is_some());
    w.set_chosen_index(open.icon.map_or(-1, |i| i32::try_from(i).unwrap_or(-1)));
    if let Some(i) = open.icon {
        w.set_chosen_icon(crate::ui::category_icon(CATEGORY_ICONS[i].0));
    }
    w.set_can_submit(can_submit(
        open.icon.is_some(),
        &w.get_name(),
        w.get_path_on(),
        &w.get_path(),
    ));
}

/// `submit`: the folder made, the category added, the window closed; the open add windows
/// show the new category.
fn submit(open: &Open) {
    let w = &open.window;
    let (name, path) = (w.get_name().to_string(), w.get_path().to_string());
    let Some(icon) = open.icon else {
        return;
    };
    if !can_submit(true, &name, w.get_path_on(), &path) {
        return;
    }
    if !path.is_empty() {
        let _ = std::fs::create_dir_all(&path);
    }
    let new = NewCategory {
        name,
        icon: format!("icon:{}", CATEGORY_ICONS[icon].0),
        path,
        use_path: w.get_path_on(),
        file_types: NewCategory::words(w.get_types_on(), &w.get_types()),
        url_patterns: NewCategory::words(w.get_urls_on(), &w.get_urls()),
    };
    if open.id < 0 {
        open.shared.categories.add_custom(new);
    } else {
        open.shared.categories.update(open.id, new);
    }
}

/// `openCategoryDialog(-1)`.
pub fn open_new(shared: Rc<Shared>) {
    open(shared, -1);
}

/// `openCategoryDialog(id)`: -1 for a new category, else the category to edit.
pub fn open(shared: Rc<Shared>, id: i64) {
    let existing = OPEN.with(|o| o.borrow().clone());
    if let Some(open) = existing {
        if open.borrow().id == id {
            center(&open.borrow().window, 350.0, 400.0);
            return;
        }
        close();
    }
    let editing = if id >= 0 {
        let Some(category) = shared.categories.get(id) else {
            return;
        };
        Some(category)
    } else {
        None
    };
    let Ok(w) = CategoryWindow::new() else {
        return;
    };
    crate::ui::translate(&w);
    // `loadCategoryData`.
    let mut icon = None;
    if let Some(c) = &editing {
        w.set_heading(crate::tr::t("edit_category").into());
        w.set_submit_text(crate::tr::t("change").into());
        w.set_name(c.name.clone().into());
        w.set_types_on(!c.accepted_file_types.is_empty());
        w.set_types(c.accepted_file_types.join(" ").into());
        w.set_urls_on(!c.accepted_url_patterns.is_empty());
        w.set_urls(c.accepted_url_patterns.join(" ").into());
        w.set_path(c.path.clone().into());
        w.set_path_on(c.use_path);
        let name = c.icon.strip_prefix("icon:").unwrap_or(&c.icon);
        icon = CATEGORY_ICONS.iter().position(|(n, _)| *n == name);
    }
    w.set_icons(ModelRc::new(VecModel::from(
        CATEGORY_ICONS
            .iter()
            .map(|(name, _)| crate::ui::category_icon(name))
            .collect::<Vec<_>>(),
    )));
    w.on_icon_picked(|i| {
        with_open(|o| {
            o.icon = usize::try_from(i)
                .ok()
                .filter(|i| *i < CATEGORY_ICONS.len());
            refresh(o);
        })
    });
    w.on_changed(|| with_open(|o| refresh(o)));
    w.on_pick_folder(|| {
        #[cfg(windows)]
        if let Some(folder) = crate::shell::pick_folder(crate::tr::t("category_download_location"))
        {
            with_open(|o| {
                o.window.set_path(folder.into());
                refresh(o);
            });
        }
    });
    w.on_submit(|| {
        let mut done = false;
        with_open(|o| {
            if o.window.get_can_submit() {
                submit(o);
                done = true;
            }
        });
        if done {
            close();
            crate::add::categories_changed();
        }
    });
    w.on_dismiss(close);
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
    if w.show().is_err() {
        return;
    }
    center(&w, 350.0, 400.0);
    let open = Open {
        id,
        window: w,
        shared,
        icon,
    };
    refresh(&open);
    OPEN.with(|o| *o.borrow_mut() = Some(Rc::new(RefCell::new(open))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submit_rules() {
        assert!(!can_submit(false, "a", false, ""));
        assert!(!can_submit(true, "  ", false, ""));
        assert!(can_submit(true, "a", false, ""));
        assert!(!can_submit(true, "a", true, ""));
        assert!(can_submit(
            true,
            "a",
            true,
            &std::env::temp_dir().to_string_lossy()
        ));
        assert_eq!(
            NewCategory::words(true, "mp4  mkv mp4 "),
            vec!["mp4".to_string(), "mkv".to_string()]
        );
        assert!(NewCategory::words(false, "mp4").is_empty());
    }
}
