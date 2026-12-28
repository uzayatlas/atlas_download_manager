//! The add window for several downloads (`AddMultiItemPage`, `AddMultiItemTable`,
//! `BaseAddMultiDownloadComponent`): every link is checked at once, the user picks the rows,
//! where they go (each in the folder of its own category, all in one category, all in one
//! folder) and İndir or Ekle (with the queue choice). Drawn after the Kotlin window
//! (`rust/app/ui/multi.slint`).
//!
//! Like the single add window, it lives on the UI thread; the link checks run on the tokio
//! runtime and come back through `slint::invoke_from_event_loop`, found by the dialog's number.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use atlas_engine::DownloadError;
use atlas_engine::http::ResponseInfo;
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::add::{
    CanAdd, Shared, Source, category_choices, center, checked_name, drag, duration_text, file_icon,
    fix_file_name, last_locations, queue_choices, save_last_locations, save_select_queue_settings,
    validate, with_location,
};
use crate::categories::{Category, wildcard_match};
use crate::extra::Change;
use crate::sort::{Sort, utf16_cmp};
use crate::table::{NEW_DOWNLOADS, TableState};
use crate::ui::{AddMultiWindow, ExtraConfigWindow, MultiRow};

thread_local! {
    static DIALOGS: RefCell<HashMap<u64, Rc<MultiDialog>>> = RefCell::new(HashMap::new());
    static NEXT_ID: Cell<u64> = const { Cell::new(0) };
}

/// One link of the table (`NewDownloadInputs`).
#[derive(Clone)]
struct Item {
    id: i32,
    source: Source,
    name: String,
    /// The link check: `None` until it ends.
    response: Option<Result<ResponseInfo, DownloadError>>,
    /// `HLSLinkChecker.duration` of an HLS row, seconds.
    duration: Option<f64>,
    can_add: CanAdd,
    /// `threadCount`, `speedLimit` and `fileChecksum`: the per-host settings, then what the
    /// extra settings window changed.
    extra: crate::extra::Extra,
    /// Bumped by every change of the credentials, so an older check is dropped.
    generation: u64,
}

impl Item {
    /// `downloadSize`: the total length of a successful answer.
    fn size(&self) -> Option<i64> {
        if self.source.hls {
            return None;
        }
        match &self.response {
            Some(Ok(info)) if info.is_successful() => {
                info.total_length().and_then(|l| i64::try_from(l).ok())
            }
            _ => None,
        }
    }

    /// The size column: the duration of an HLS row, the length of an HTTP one.
    fn size_text(&self) -> String {
        if self.source.hls {
            self.duration
                .map_or_else(|| crate::ui::human_size(-1), duration_text)
        } else {
            crate::ui::human_size(self.size().unwrap_or(-1))
        }
    }
}

/// `AddMultiItemTableCells` comparators and `Sort.sorted`: a stable sort. Rows without a size
/// come first, then the durations, then the bytes (`DownloadSize.comparePriority`).
fn sort_items(items: &mut [&Item], sort: Option<&Sort>) {
    let Some(sort) = sort else {
        return;
    };
    let size = |i: &Item| {
        if i.source.hls {
            i.duration.map(|d| (0, d))
        } else {
            i.size().map(|s| (1, s as f64))
        }
    };
    items.sort_by(|a, b| {
        let order = match sort.cell.as_str() {
            "Name" => utf16_cmp(&a.name, &b.name),
            "Link" => utf16_cmp(&a.source.link, &b.source.link),
            "Size" => size(a)
                .partial_cmp(&size(b))
                .unwrap_or(std::cmp::Ordering::Equal),
            _ => std::cmp::Ordering::Equal,
        };
        if sort.descending {
            order.reverse()
        } else {
            order
        }
    });
}

struct State {
    items: Vec<Item>,
    /// `selectionList`, in the order the rows were picked.
    selection: Vec<i32>,
    last_selected: Option<i32>,
    filter: String,
    categories: Vec<Category>,
    /// `selectedCategory`: all in this category; `None` lets each go to its own
    /// (`alsoAutoCategorize`).
    category: Option<i64>,
    /// `allInSameLocation`, and its folder.
    same_folder: bool,
    folder: String,
    locations: Vec<String>,
    /// `rememberFolderAsDefault`.
    remember: bool,
}

/// `CategorySelectionMode`.
#[derive(Clone, Copy)]
enum CategoryMode {
    Auto,
    Fixed(i64),
}

struct MultiDialog {
    id: u64,
    window: AddMultiWindow,
    shared: Rc<Shared>,
    state: RefCell<State>,
    /// `currentDownloadConfigurableList`: the row whose extra settings are open.
    extra: RefCell<Option<(i32, ExtraConfigWindow)>>,
    /// Closes them when they lose the focus (`BaseOptionDialog`).
    extra_timer: slint::Timer,
    /// `tableState`: not saved, each window starts with the default columns, unsorted.
    table: Rc<RefCell<TableState>>,
}

/// `openAddDownloadDialog` with more than one link: links that repeat are dropped.
pub fn open(shared: Rc<Shared>, sources: Vec<Source>) {
    let Ok(window) = AddMultiWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    let id = NEXT_ID.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    let mut items: Vec<Item> = Vec::new();
    for source in sources {
        if items.iter().any(|i| {
            i.source.hls == source.hls
                && i.source.link == source.link
                && i.source.headers == source.headers
        }) {
            continue;
        }
        // `applyHostSettingsToExtraConfig` with the settings of the link's host.
        let mut source = source;
        let mut extra = crate::extra::Extra::default();
        if let Some(host) = crate::per_host::for_url(&shared.config_dir, &source.link) {
            host.apply(&mut source, &mut extra);
        }
        items.push(Item {
            id: i32::try_from(items.len()).unwrap_or(i32::MAX),
            extra,
            name: source
                .suggested_name
                .as_deref()
                .map(fix_file_name)
                .unwrap_or_default(),
            source,
            response: None,
            duration: None,
            can_add: CanAdd::InvalidFileName,
            generation: 0,
        });
    }
    let folder = shared.save_location().to_string_lossy().into_owned();
    let dialog = Rc::new(MultiDialog {
        id,
        window,
        shared: shared.clone(),
        state: RefCell::new(State {
            items,
            selection: Vec::new(),
            last_selected: None,
            filter: String::new(),
            categories: shared.categories.all(),
            category: None,
            same_folder: false,
            folder: folder.clone(),
            locations: last_locations(&shared.config_dir),
            remember: false,
        }),
        extra: RefCell::new(None),
        extra_timer: slint::Timer::default(),
        table: Rc::new(RefCell::new(TableState::new(NEW_DOWNLOADS, None))),
    });
    dialog.window.set_folder(folder.into());
    dialog.wire();
    dialog.fill_lists();
    dialog.revalidate();
    DIALOGS.with(|d| d.borrow_mut().insert(id, dialog.clone()));
    dialog.check_all();
    if dialog.window.show().is_ok() {
        center(&dialog.window, 800.0, 450.0);
    } else {
        DIALOGS.with(|d| d.borrow_mut().remove(&id));
    }
}

/// The categories changed (a new one): every open window shows them again.
pub fn categories_changed() {
    let dialogs: Vec<Rc<MultiDialog>> = DIALOGS.with(|d| d.borrow().values().cloned().collect());
    for d in dialogs {
        d.state.borrow_mut().categories = d.shared.categories.all();
        d.fill_lists();
        d.revalidate();
    }
}

fn with_dialog(id: u64, f: impl FnOnce(&Rc<MultiDialog>)) {
    let dialog = DIALOGS.with(|d| d.borrow().get(&id).cloned());
    if let Some(dialog) = dialog {
        f(&dialog);
    }
}

impl MultiDialog {
    fn close(&self) {
        self.close_extra();
        let _ = self.window.hide();
        DIALOGS.with(|d| d.borrow_mut().remove(&self.id));
    }

    /// `isFolderChangedResult`: the category for all (if any) and, with one folder for all,
    /// whether it differs from that category's folder or the default one.
    fn folder_change(&self) -> (Option<Category>, bool) {
        let st = self.state.borrow();
        let category = st
            .category
            .and_then(|id| st.categories.iter().find(|c| c.id == id).cloned());
        if !st.same_folder {
            return (category, false);
        }
        let current = category
            .as_ref()
            .and_then(|c| c.download_path().map(PathBuf::from))
            .unwrap_or_else(|| self.shared.save_location());
        let changed = current.to_string_lossy() != st.folder
            && !crate::add::same_path(&current, std::path::Path::new(&st.folder));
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
                    d.window.set_folder(folder.clone().into());
                    d.state.borrow_mut().folder = folder;
                    d.revalidate();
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

    fn fill_lists(&self) {
        let st = self.state.borrow();
        let (queues, queue_index, start) = queue_choices(&self.shared);
        let w = &self.window;
        w.set_categories(ModelRc::new(VecModel::from(category_choices(
            &st.categories,
        ))));
        w.set_category_index(
            st.category
                .and_then(|c| st.categories.iter().position(|x| x.id == c))
                .map_or(-1, |i| i32::try_from(i).unwrap_or(-1)),
        );
        w.set_category_on(st.category.is_some());
        w.set_folder_on(st.same_folder);
        w.set_queues(ModelRc::new(VecModel::from(queues)));
        w.set_queue_index(queue_index);
        w.set_start_queue(start);
    }

    /// `checkList`: every link is checked at once.
    fn check_all(&self) {
        let ids: Vec<i32> = self.state.borrow().items.iter().map(|i| i.id).collect();
        for item in ids {
            self.check_link(item, Duration::ZERO);
        }
    }

    /// One link, checked on the engine's client after `delay` unless its credentials change
    /// again before; the answer gives the name and the size.
    fn check_link(&self, item: i32, delay: Duration) {
        let Some((source, generation)) = ({
            let mut st = self.state.borrow_mut();
            st.items.iter_mut().find(|i| i.id == item).map(|i| {
                i.generation += 1;
                (i.source.clone(), i.generation)
            })
        }) else {
            return;
        };
        let credentials = source.credentials();
        let (engine, id) = (self.shared.engine.clone(), self.id);
        self.shared.runtime.spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let (result, duration) = if source.hls {
                match engine.test_hls(&credentials).await {
                    Ok(info) => (Ok(info.response), info.duration),
                    Err(e) => (Err(e), None),
                }
            } else {
                (engine.test_link(&credentials).await, None)
            };
            let _ = slint::invoke_from_event_loop(move || {
                with_dialog(id, |d| d.checked(item, generation, result, duration));
            });
        });
    }

    fn checked(
        &self,
        item: i32,
        generation: u64,
        result: Result<ResponseInfo, DownloadError>,
        duration: Option<f64>,
    ) {
        {
            let mut st = self.state.borrow_mut();
            let Some(it) = st
                .items
                .iter_mut()
                .find(|i| i.id == item && i.generation == generation)
            else {
                return;
            };
            if let Some(name) = checked_name(result.as_ref().ok(), &it.source) {
                it.name = name;
            }
            it.response = Some(result);
            it.duration = duration;
        }
        self.revalidate();
    }

    /// `NewDownloadChecker` of each row against the downloads and the folder, then the table.
    fn revalidate(&self) {
        let downloads: Vec<(u64, PathBuf)> = self
            .shared
            .engine
            .list()
            .into_iter()
            .map(|s| (s.id, s.folder.join(&s.name)))
            .collect();
        {
            let mut st = self.state.borrow_mut();
            let folder = st.folder.clone();
            for it in &mut st.items {
                it.can_add = validate(&it.source.link, &it.name, &folder, &downloads);
            }
        }
        self.show();
    }

    /// `filteredList`: the rows whose name matches the search (`wildcardMatch`), as the table
    /// sorts them.
    fn filtered<'a>(&self, st: &'a State) -> Vec<&'a Item> {
        let filter = st.filter.trim();
        let mut items: Vec<&Item> = st
            .items
            .iter()
            .filter(|i| filter.is_empty() || wildcard_match(filter, &i.name))
            .collect();
        sort_items(&mut items, self.table.borrow().sort.as_ref());
        items
    }

    fn show(&self) {
        let st = self.state.borrow();
        let filtered = self.filtered(&st);
        let rows: Vec<MultiRow> = filtered
            .iter()
            .map(|i| {
                let error = i
                    .response
                    .as_ref()
                    .and_then(crate::errors::check_error_title);
                MultiRow {
                    id: i.id,
                    name: i.name.clone().into(),
                    icon: file_icon(&st.categories, &i.name),
                    size: error.map_or_else(|| i.size_text(), str::to_string).into(),
                    error: error.is_some(),
                    link: i.source.link.clone().into(),
                    selected: st.selection.contains(&i.id),
                }
            })
            .collect();
        // `selectedTotalSize`: the sizes of the selected rows in the list, one sum per kind
        // (bytes, duration) in the order the kinds first show, `0 B` when there is none.
        // Kotlin folds each kind starting from its first size, so the first is counted twice
        // (1 MiB and 64 KiB showed 2.06 MiB); these are the plain sums.
        let mut sizes: Vec<(bool, f64)> = Vec::new();
        for i in filtered.iter().filter(|i| st.selection.contains(&i.id)) {
            let size = if i.source.hls {
                i.duration.map(|d| (true, d))
            } else {
                i.size().map(|s| (false, s as f64))
            };
            if let Some((hls, value)) = size {
                match sizes.iter_mut().find(|(k, _)| *k == hls) {
                    Some((_, sum)) => *sum += value,
                    None => sizes.push((hls, value)),
                }
            }
        }
        let mut size_texts: Vec<slint::SharedString> = sizes
            .iter()
            .map(|&(hls, sum)| {
                if hls {
                    duration_text(sum)
                } else {
                    crate::ui::human_size(sum as i64)
                }
                .into()
            })
            .collect();
        if size_texts.is_empty() {
            size_texts.push(crate::ui::human_size(0).into());
        }
        let w = &self.window;
        w.set_all_selected(filtered.iter().all(|i| st.selection.contains(&i.id)));
        w.set_rows(ModelRc::new(VecModel::from(rows)));
        w.set_count_text(format!("{} / {}", st.selection.len(), st.items.len()).into());
        w.set_sizes(ModelRc::new(VecModel::from(size_texts)));
        w.set_can_add(!st.selection.is_empty());
    }

    fn set_select(&self, id: i32, selected: bool) {
        {
            let mut st = self.state.borrow_mut();
            if selected {
                st.last_selected = Some(id);
                if !st.selection.contains(&id) {
                    st.selection.push(id);
                }
            } else {
                st.selection.retain(|s| *s != id);
            }
        }
        self.show();
    }

    fn select_all(&self, on: bool) {
        {
            let mut st = self.state.borrow_mut();
            st.selection = if on {
                self.filtered(&st).iter().map(|i| i.id).collect()
            } else {
                Vec::new()
            };
        }
        self.show();
    }

    /// A click on a row: only this row, Ctrl toggles it, Shift selects the rows from the last
    /// picked one (`getARangeOfItems`).
    fn row_clicked(&self, id: i32, ctrl: bool, shift: bool) {
        let range = {
            let st = self.state.borrow();
            match st.last_selected {
                Some(last) if shift => {
                    let ids: Vec<i32> = self.filtered(&st).iter().map(|i| i.id).collect();
                    match (
                        ids.iter().position(|i| *i == last),
                        ids.iter().position(|i| *i == id),
                    ) {
                        (Some(a), Some(b)) => Some(ids[a.min(b)..=a.max(b)].to_vec()),
                        _ => None,
                    }
                }
                _ => None,
            }
        };
        if let Some(ids) = range {
            self.state.borrow_mut().selection = ids;
            self.show();
        } else if ctrl {
            let selected = self.state.borrow().selection.contains(&id);
            self.set_select(id, !selected);
        } else {
            self.state.borrow_mut().selection.clear();
            self.set_select(id, true);
        }
    }

    /// `getCategorySelectionMode`. Kotlin has no mode when the option is on and there is no
    /// category; each row then finds no category of its own either, so it is the same.
    fn category_mode(&self) -> CategoryMode {
        match self.state.borrow().category {
            None => CategoryMode::Auto,
            Some(c) => CategoryMode::Fixed(c),
        }
    }

    /// `getItemsToAdd`: the selected rows that can be added (a duplicate gets a number), each
    /// with its folder (`getFolderForItem`) and category.
    fn items_to_add(&self, mode: CategoryMode) -> Vec<(Item, String, Option<i64>)> {
        let st = self.state.borrow();
        st.items
            .iter()
            .filter(|i| st.selection.contains(&i.id))
            .filter(|i| matches!(i.can_add, CanAdd::Yes | CanAdd::Exists(_)))
            .map(|i| {
                let auto = self.shared.categories.category_of(&i.name, &i.source.link);
                let category = match mode {
                    CategoryMode::Auto => auto.as_ref().map(|c| c.id),
                    CategoryMode::Fixed(c) => Some(c),
                };
                let folder = if st.same_folder {
                    st.folder.clone()
                } else {
                    let path = match mode {
                        CategoryMode::Auto => {
                            auto.and_then(|c| c.download_path().map(str::to_string))
                        }
                        CategoryMode::Fixed(c) => st
                            .categories
                            .iter()
                            .find(|x| x.id == c)
                            .and_then(|x| x.download_path().map(str::to_string)),
                    };
                    path.unwrap_or_else(|| st.folder.clone())
                };
                (i.clone(), folder, category)
            })
            .collect()
    }

    /// `requestDownloadAll` (`startNewDownloads`: into the main queue, each started by hand) and
    /// `requestAddDownloads` (into the chosen queue, then the queue started when asked).
    fn add(&self, start: bool, queue: Option<i64>, start_queue: bool) {
        let mode = self.category_mode();
        let items = self.items_to_add(mode);
        let (same_folder, folder) = {
            let st = self.state.borrow();
            (st.same_folder, st.folder.clone())
        };
        // `saveLocationIfNecessary`: with one folder for all, `persistFolder` when it is to be
        // remembered and differs, else the last used folders.
        if same_folder {
            let (category, changed) = self.folder_change();
            if self.state.borrow().remember && changed {
                match category {
                    Some(c) => self.shared.categories.set_folder(c.id, &folder),
                    None => {
                        let _ =
                            crate::integration::set_save_location(&self.shared.config_dir, &folder);
                    }
                }
            } else {
                let list = with_location(&self.state.borrow().locations, &folder);
                save_last_locations(&self.shared.config_dir, &list);
            }
        }
        let shared = self.shared.clone();
        self.close();
        let queue = if start {
            Some(atlas_engine::queue::MAIN_QUEUE_ID)
        } else {
            queue
        };
        let (engine, queues, categories, manual, default_folder) = (
            shared.engine.clone(),
            shared.queues.clone(),
            shared.categories.clone(),
            shared.manual.clone(),
            shared.save_location(),
        );
        shared.runtime.spawn(async move {
            for (item, folder, category) in items {
                let request = crate::ipc::AddRequest {
                    kind: if item.source.hls { "hls" } else { "http" }.into(),
                    link: item.source.link.clone(),
                    headers: item.source.headers.clone().into_iter().collect(),
                    folder: Some(folder),
                    name: Some(item.name.clone()),
                    start,
                    download_page: item.source.download_page.clone(),
                    queue,
                    start_queue: false,
                    category,
                    length: item.size(),
                    duration: item.duration,
                    connections: item.extra.connections(),
                    checksum: item.extra.checksum_text(),
                    speed_limit: item.extra.speed_limit,
                    username: item.source.username.clone(),
                    password: item.source.password.clone(),
                    user_agent: item.source.user_agent.clone(),
                    ..crate::ipc::AddRequest::default()
                };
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
            }
            if !start
                && start_queue
                && let Some(q) = queue
                && let Ok(q) = queues.get(q)
            {
                q.start(&engine);
            }
        });
    }

    fn close_extra(&self) {
        self.extra_timer.stop();
        if let Some((_, w)) = self.extra.borrow_mut().take() {
            let _ = w.hide();
        }
    }

    /// `openConfigurableList`: `ExtraConfig` of the row at the pointer.
    fn open_extra(&self, item: i32) {
        self.close_extra();
        let Ok(w) = ExtraConfigWindow::new() else {
            return;
        };
        crate::ui::translate_options(&w);
        {
            let st = self.state.borrow();
            let Some(i) = st.items.iter().find(|i| i.id == item) else {
                return;
            };
            crate::extra::fill(&w, &i.extra, i.source.texts());
        }
        let id = self.id;
        crate::extra::wire(&w, move |change| {
            with_dialog(id, |d| d.extra_changed(change));
        });
        if w.show().is_err() {
            return;
        }
        crate::add::at_pointer(&w);
        crate::extra::close_on_blur(&self.extra_timer, &w, move || {
            with_dialog(id, |d| d.close_extra());
        });
        *self.extra.borrow_mut() = Some((item, w));
    }

    /// A change in the open extra settings. A changed credential checks the link again 500 ms
    /// after the last one (`scheduleRefresh`).
    fn extra_changed(&self, change: Change) {
        let Some((item, w)) = self
            .extra
            .borrow()
            .as_ref()
            .map(|(item, w)| (*item, w.clone_strong()))
        else {
            return;
        };
        match change {
            Change::Dismiss => self.close_extra(),
            Change::Text(which, text) => {
                if let Some(i) = self
                    .state
                    .borrow_mut()
                    .items
                    .iter_mut()
                    .find(|i| i.id == item)
                {
                    i.source.set_text(which, text);
                }
                self.check_link(item, Duration::from_millis(500));
            }
            change => {
                let mut st = self.state.borrow_mut();
                if let Some(i) = st.items.iter_mut().find(|i| i.id == item) {
                    let shown = i.extra.apply(&change);
                    crate::extra::refill(&w, &i.extra, i.source.texts(), shown);
                }
            }
        }
    }

    fn wire(self: &Rc<Self>) {
        let w = &self.window;
        let id = self.id;
        crate::table::attach(w, &self.table, move || with_dialog(id, |d| d.show()));
        w.on_row_clicked(move |row, ctrl, shift| {
            with_dialog(id, |d| d.row_clicked(row, ctrl, shift));
        });
        w.on_row_checked(move |row, on| with_dialog(id, |d| d.set_select(row, on)));
        w.on_row_context(move |row| with_dialog(id, |d| d.open_extra(row)));
        w.on_select_all(move |on| with_dialog(id, |d| d.select_all(on)));
        w.on_clear_selection(move || with_dialog(id, |d| d.select_all(false)));
        w.on_filter_edited(move |text| {
            with_dialog(id, |d| {
                d.state.borrow_mut().filter = text.to_string();
                d.show();
            });
        });
        w.on_category_on_changed(move |on| {
            with_dialog(id, |d| {
                {
                    let mut st = d.state.borrow_mut();
                    st.category = if on {
                        st.categories.first().map(|c| c.id)
                    } else {
                        None
                    };
                }
                d.fill_lists();
            });
        });
        w.on_category_picked(move |i| {
            with_dialog(id, |d| {
                {
                    let mut st = d.state.borrow_mut();
                    st.category = st
                        .categories
                        .get(usize::try_from(i).unwrap_or(usize::MAX))
                        .map(|c| c.id);
                }
                d.fill_lists();
            });
        });
        // `onRequestAddCategory`.
        w.on_add_category(move || {
            with_dialog(id, |d| crate::category_window::open_new(d.shared.clone()))
        });
        w.on_folder_on_changed(move |on| {
            with_dialog(id, |d| {
                d.state.borrow_mut().same_folder = on;
                d.fill_lists();
            });
        });
        w.on_folder_edited(move |text| {
            with_dialog(id, |d| {
                d.state.borrow_mut().folder = text.to_string();
                d.revalidate();
            });
        });
        w.on_pick_folder(move || {
            #[cfg(windows)]
            with_dialog(id, |d| {
                if let Some(folder) = crate::shell::pick_folder(crate::tr::t("location")) {
                    d.window.set_folder(folder.clone().into());
                    d.state.borrow_mut().folder = folder;
                    d.revalidate();
                }
            });
        });
        w.on_location_options(move || with_dialog(id, |d| d.show_location_options()));
        w.on_download(move || with_dialog(id, |d| d.add(true, None, false)));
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

    fn hls(id: i32, name: &str, duration: Option<f64>) -> Item {
        Item {
            id,
            source: Source {
                hls: true,
                link: format!("https://a.example/{}", 9 - id),
                ..Source::default()
            },
            name: name.into(),
            response: None,
            duration,
            can_add: CanAdd::Yes,
            extra: crate::extra::Extra::default(),
            generation: 0,
        }
    }

    /// A right click on a row opens its extra settings; they go with that row's download only.
    #[test]
    fn a_row_has_extra_settings() {
        i_slint_backend_testing::init_no_event_loop();
        let work = std::env::temp_dir().join(format!("atlas-multi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _inside = rt.enter();
        let engine = atlas_engine::Engine::new(atlas_engine::Settings::new(work.join("data")));
        let db = work.join("db");
        let shared = Rc::new(Shared {
            queues: atlas_engine::queue::QueueManager::boot(engine.clone(), &db),
            categories: crate::categories::CategoryManager::boot(&db, &work, Vec::new()),
            manual: atlas_engine::manual::ManualQueue::boot(engine.clone(), 3),
            runtime: rt.handle().clone(),
            config_dir: work.clone(),
            engine: engine.clone(),
        });
        // Nothing listens on port 1.
        let source = |name: &str| Source {
            link: format!("http://127.0.0.1:1/{name}"),
            suggested_name: Some(name.into()),
            ..Source::default()
        };
        open(shared, vec![source("a.bin"), source("b.bin")]);
        let d = DIALOGS.with(|d| d.borrow().values().next().unwrap().clone());
        let extra = || {
            let open = d.extra.borrow();
            open.as_ref().map(|(item, w)| (*item, w.clone_strong()))
        };
        d.window.set_folder(work.to_string_lossy().as_ref().into());
        d.window
            .invoke_folder_edited(work.to_string_lossy().as_ref().into());
        d.window.invoke_row_context(1);
        let (item, w) = extra().unwrap();
        assert_eq!(item, 1);
        w.invoke_speed_toggled(true);
        assert_eq!(w.get_speed_text(), "256.0");
        w.invoke_threads_edited("4".into());
        w.invoke_checksum_toggled(true);
        w.invoke_checksum_edited("ab".into());
        w.invoke_text_edited(0, "me".into());
        // Another row: its own values, and back.
        d.window.invoke_row_context(0);
        let (item, w) = extra().unwrap();
        assert_eq!((item, w.get_speed_on()), (0, false));
        assert_eq!(w.get_username(), "");
        d.window.invoke_row_context(1);
        let (_, w) = extra().unwrap();
        assert_eq!(
            (w.get_username().as_str(), w.get_threads_text().as_str()),
            ("me", "4")
        );
        w.invoke_dismiss();
        assert!(extra().is_none());
        // An answer to the check before the user name changed is dropped.
        let error = || DownloadError::Other("x".into());
        d.checked(1, 1, Err(error()), None);
        assert!(d.state.borrow().items[1].response.is_none());
        d.checked(1, 2, Err(error()), None);
        assert!(d.state.borrow().items[1].response.is_some());

        d.window.invoke_select_all(true);
        d.window.set_queue_index(0);
        d.window.invoke_queue_confirmed(-1, false, false);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        // The limit is the last thing the add sets.
        while engine.list().get(1).is_none_or(|s| s.speed_limit == 0) {
            assert!(std::time::Instant::now() < deadline, "nothing added");
            std::thread::sleep(Duration::from_millis(20));
        }
        let list = engine.list();
        let checksum = |i: usize| engine.edit_of(list[i].id).unwrap().checksum;
        assert_eq!(
            (list[0].name.as_str(), list[0].connections),
            ("a.bin", None)
        );
        assert_eq!((list[0].speed_limit, checksum(0)), (0, None));
        assert_eq!(
            (list[1].name.as_str(), list[1].connections),
            ("b.bin", Some(4))
        );
        assert_eq!(
            (list[1].speed_limit, checksum(1).as_deref()),
            (256 * 1024, Some("SHA-256:ab"))
        );
        rt.block_on(engine.shutdown());
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn rows_sort_by_name_size_and_link() {
        let items = [
            hls(1, "b", Some(9.0)),
            hls(2, "a", None),
            hls(3, "b", Some(2.5)),
        ];
        let sorted = |cell: &str, descending| -> Vec<i32> {
            let mut rows: Vec<&Item> = items.iter().collect();
            let sort = Sort {
                cell: cell.into(),
                descending,
            };
            sort_items(&mut rows, Some(&sort));
            rows.iter().map(|i| i.id).collect()
        };
        assert_eq!(sorted("Name", false), [2, 1, 3]);
        assert_eq!(sorted("Name", true), [1, 3, 2]);
        assert_eq!(sorted("Size", false), [2, 3, 1]);
        assert_eq!(sorted("Link", false), [3, 2, 1]);
    }
}
