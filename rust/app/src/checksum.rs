//! `BaseFileChecksumComponent` and `DesktopFileChecksumComponent`: the file checksum window of
//! the selected downloads. One window at a time (`openedFileChecksumDialog` is a slot): the
//! same downloads bring it to the front, others replace it.

use crate::table::{CHECKSUMS, TableState};
use crate::ui::{ChecksumRow, ChecksumWindow};
use atlas_engine::ItemStatus;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// `FileChecksumAlgorithm.all()`; `default()` is SHA-256.
const ALGORITHMS: [&str; 4] = ["MD5", "SHA-1", "SHA-256", "SHA-512"];
const DEFAULT_ALGORITHM: usize = 2;

/// `FileChecksum`: `algorithm:value`, compared with case ignored.
#[derive(Debug, Clone)]
pub struct FileChecksum {
    pub algorithm: String,
    pub value: String,
}

impl FileChecksum {
    /// `FileChecksum.fromString`: exactly two parts around `:` (Kotlin throws otherwise; the
    /// window then never opens, here the value counts as none).
    pub fn parse(text: &str) -> Option<FileChecksum> {
        let mut parts = text.split(':');
        let (Some(algorithm), Some(value), None) = (parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        Some(FileChecksum {
            algorithm: algorithm.to_string(),
            value: value.to_string(),
        })
    }

    pub fn text(&self) -> String {
        format!("{}:{}", self.algorithm, self.value)
    }
}

impl PartialEq for FileChecksum {
    fn eq(&self, other: &Self) -> bool {
        self.algorithm.eq_ignore_ascii_case(&other.algorithm)
            && self.value.eq_ignore_ascii_case(&other.value)
    }
}

/// `ChecksumStatus`.
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Waiting,
    Checking(i32),
    NotFinished,
    FileNotFound,
    Exception(String),
    Done,
    Matches,
    NotMatches,
}

/// `compareHashes`.
pub fn compare(saved: Option<&FileChecksum>, calculated: &FileChecksum) -> Status {
    match saved {
        None => Status::Done,
        Some(s) if s == calculated => Status::Matches,
        Some(_) => Status::NotMatches,
    }
}

/// `DownloadItemWithChecksum` with what `processItem` needs of the download.
#[derive(Debug, Clone)]
struct Item {
    id: u64,
    name: String,
    file: PathBuf,
    completed: bool,
    /// `fileChecksum` of the download.
    checksum: Option<FileChecksum>,
    status: Status,
    algorithm: String,
    calculated: Option<String>,
}

struct Page {
    ids: Vec<u64>,
    window: ChecksumWindow,
    items: RefCell<Vec<Item>>,
    default_algorithm: RefCell<usize>,
    checking: RefCell<bool>,
    /// Counts the checks: an update of an older check is dropped.
    generation: RefCell<u64>,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<Page>>> = const { RefCell::new(None) };
}

impl Page {
    fn default_name(&self) -> String {
        ALGORITHMS[*self.default_algorithm.borrow()].to_string()
    }

    /// `getChecksumAlgorithmForItem`.
    fn algorithm_of(&self, item: &Item) -> String {
        item.checksum
            .as_ref()
            .map_or_else(|| self.default_name(), |c| c.algorithm.clone())
    }

    /// `setup`: every row waits again.
    fn setup(&self) {
        let default = self.default_name();
        for item in self.items.borrow_mut().iter_mut() {
            item.status = Status::Waiting;
            item.calculated = None;
            item.algorithm = item
                .checksum
                .as_ref()
                .map_or_else(|| default.clone(), |c| c.algorithm.clone());
        }
    }

    fn show(&self) {
        let rows: Vec<ChecksumRow> = self
            .items
            .borrow()
            .iter()
            .map(|item| {
                let (kind, error_text, percent) = match &item.status {
                    Status::Waiting => (0, String::new(), 0.0),
                    Status::Checking(p) => (1, String::new(), *p as f32 / 100.0),
                    Status::NotFinished => {
                        (2, crate::tr::t("download_not_finished").to_string(), 0.0)
                    }
                    Status::FileNotFound => (2, crate::tr::t("file_not_found").to_string(), 0.0),
                    Status::Exception(m) => (2, m.clone(), 0.0),
                    Status::Done => (3, String::new(), 0.0),
                    Status::Matches => (4, String::new(), 0.0),
                    Status::NotMatches => (5, String::new(), 0.0),
                };
                ChecksumRow {
                    id: item.id as i32,
                    name: item.name.clone().into(),
                    kind,
                    error_text: error_text.into(),
                    percent,
                    algorithm: item.algorithm.clone().into(),
                    calculated: item.calculated.clone().unwrap_or_default().into(),
                    saved: item
                        .checksum
                        .as_ref()
                        .map(|c| c.value.clone())
                        .unwrap_or_default()
                        .into(),
                    has_saved: item.checksum.is_some(),
                }
            })
            .collect();
        let w = &self.window;
        let model = w.get_rows();
        if let Some(vec) = model.as_any().downcast_ref::<VecModel<ChecksumRow>>()
            && vec.row_count() == rows.len()
        {
            for (i, r) in rows.into_iter().enumerate() {
                if vec.row_data(i).as_ref() != Some(&r) {
                    vec.set_row_data(i, r);
                }
            }
        } else {
            w.set_rows(ModelRc::new(VecModel::from(rows)));
        }
        w.set_default_algorithm(self.default_name().into());
        w.set_checking(*self.checking.borrow());
    }

    fn update(&self, id: u64, f: impl FnOnce(&mut Item)) {
        if let Some(item) = self.items.borrow_mut().iter_mut().find(|i| i.id == id) {
            f(item);
        }
        self.show();
    }

    /// `startCheck`: the items one after another on a thread; each result comes back to the
    /// event loop.
    fn start_check(self: &Rc<Self>) {
        self.setup();
        *self.checking.borrow_mut() = true;
        let generation = {
            let mut g = self.generation.borrow_mut();
            *g += 1;
            *g
        };
        self.show();
        let jobs: Vec<(u64, PathBuf, bool, String, Option<FileChecksum>)> = self
            .items
            .borrow()
            .iter()
            .map(|i| {
                (
                    i.id,
                    i.file.clone(),
                    i.completed,
                    self.algorithm_of(i),
                    i.checksum.clone(),
                )
            })
            .collect();
        std::thread::spawn(move || {
            for (id, file, completed, algorithm, saved) in jobs {
                let status = if !completed {
                    Some(Status::NotFinished)
                } else if !file.is_file() {
                    Some(Status::FileNotFound)
                } else {
                    None
                };
                if let Some(status) = status {
                    post(generation, id, move |i| i.status = status);
                    continue;
                }
                let result = crate::hash::file_hash(&algorithm, &file, |percent| {
                    post(generation, id, move |i| {
                        i.status = Status::Checking(percent)
                    });
                });
                match result {
                    Ok(hash) => {
                        let calculated = FileChecksum {
                            algorithm: algorithm.clone(),
                            value: hash.clone(),
                        };
                        let status = compare(saved.as_ref(), &calculated);
                        post(generation, id, move |i| {
                            i.status = status;
                            i.calculated = Some(hash);
                        });
                    }
                    Err(e) => post(generation, id, move |i| i.status = Status::Exception(e)),
                }
            }
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(p) = OPEN.with(|o| o.borrow().clone())
                    && *p.generation.borrow() == generation
                {
                    *p.checking.borrow_mut() = false;
                    p.show();
                }
            });
        });
    }

    /// `updateChecksum`: saves the new checksum of a download and compares again.
    fn update_checksum(&self, id: u64, checksum: Option<FileChecksum>) {
        if let Some(shared) = crate::add::shared()
            && let Some(edit) = shared.engine.edit_of(id)
        {
            shared.engine.set_item_options(
                id,
                edit.connections,
                checksum.as_ref().map(FileChecksum::text),
            );
        }
        self.update(id, |item| {
            item.checksum = checksum.clone();
            match &checksum {
                Some(c) => {
                    if !item.algorithm.eq(&c.algorithm) {
                        // Another algorithm: the calculated hash no longer applies.
                        item.algorithm = c.algorithm.clone();
                        item.calculated = None;
                        item.status = Status::Waiting;
                    } else if let Some(calculated) = &item.calculated {
                        item.status = compare(
                            Some(c),
                            &FileChecksum {
                                algorithm: c.algorithm.clone(),
                                value: calculated.clone(),
                            },
                        );
                    }
                }
                None => {
                    if matches!(
                        item.status,
                        Status::Done | Status::Matches | Status::NotMatches
                    ) {
                        item.status = Status::Done;
                    }
                }
            }
        });
    }
}

/// Runs `f` on the row of a check that is still the window's latest.
fn post(generation: u64, id: u64, f: impl FnOnce(&mut Item) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(p) = OPEN.with(|o| o.borrow().clone())
            && *p.generation.borrow() == generation
        {
            p.update(id, f);
        }
    });
}

/// `openFileChecksumPage(ids)`.
pub fn open(ids: Vec<u64>) {
    if let Some(p) = OPEN.with(|o| o.borrow().clone()) {
        if p.ids == ids {
            p.window.window().set_minimized(false);
            let _ = p.window.show();
            crate::add::center(&p.window, 900.0, 400.0);
            return;
        }
        close();
    }
    let Some(shared) = crate::add::shared() else {
        return;
    };
    let Ok(window) = ChecksumWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    // `load`: the downloads that still exist.
    let items: Vec<Item> = ids
        .iter()
        .filter_map(|id| {
            let snapshot = shared.engine.snapshot(*id)?;
            let edit = shared.engine.edit_of(*id)?;
            Some(Item {
                id: *id,
                name: snapshot.name.clone(),
                file: snapshot.output_file(),
                completed: snapshot.status == ItemStatus::Completed,
                checksum: edit.checksum.as_deref().and_then(FileChecksum::parse),
                status: Status::Waiting,
                algorithm: String::new(),
                calculated: None,
            })
        })
        .collect();
    let page = Rc::new(Page {
        ids,
        window,
        items: RefCell::new(items),
        default_algorithm: RefCell::new(DEFAULT_ALGORITHM),
        checking: RefCell::new(false),
        generation: RefCell::new(0),
    });
    page.setup();
    wire(&page);
    page.show();
    if page.window.show().is_err() {
        return;
    }
    crate::add::center(&page.window, 900.0, 400.0);
    OPEN.with(|o| *o.borrow_mut() = Some(page.clone()));
    // `isDefaultAlgorithmNeeded`: every download has its checksum, so the check starts.
    if page.items.borrow().iter().all(|i| i.checksum.is_some()) {
        page.start_check();
    }
}

fn wire(page: &Rc<Page>) {
    let w = &page.window;
    // Not saved, and no column sorts: only the window's columns change.
    let table = Rc::new(RefCell::new(TableState::new(CHECKSUMS, None)));
    crate::table::attach(w, &table, || {});
    let weak = Rc::downgrade(page);
    w.on_drag({
        let ww = w.as_weak();
        move || {
            if let Some(w) = ww.upgrade() {
                crate::add::drag(w.window());
            }
        }
    });
    w.on_minimize({
        let ww = w.as_weak();
        move || {
            if let Some(w) = ww.upgrade() {
                w.window().set_minimized(true);
            }
        }
    });
    w.on_maximize({
        let ww = w.as_weak();
        move || {
            if let Some(w) = ww.upgrade() {
                let maximized = w.window().is_maximized();
                w.window().set_maximized(!maximized);
            }
        }
    });
    w.on_dismiss(close);
    w.window().on_close_requested(|| {
        // The window goes through `close`, which drops the page.
        slint::Timer::single_shot(Duration::ZERO, close);
        slint::CloseRequestResponse::HideWindow
    });
    w.on_start_check({
        let p = weak.clone();
        move || {
            if let Some(p) = p.upgrade()
                && !*p.checking.borrow()
            {
                p.start_check();
            }
        }
    });
    w.on_pick_default({
        let p = weak.clone();
        move |i| {
            if let Some(p) = p.upgrade()
                && let Ok(i) = usize::try_from(i)
                && i < ALGORITHMS.len()
            {
                *p.default_algorithm.borrow_mut() = i;
                // The rows without a saved checksum take the new algorithm.
                let default = p.default_name();
                for item in p.items.borrow_mut().iter_mut() {
                    if item.checksum.is_none() {
                        item.algorithm = default.clone();
                    }
                }
                p.show();
            }
        }
    });
    w.on_copy(|text| {
        #[cfg(windows)]
        crate::shell::copy_text(&text);
        #[cfg(not(windows))]
        let _ = text;
    });
    w.on_save_checksum({
        let p = weak;
        move |id, on, algorithm, value| {
            let (Some(p), Ok(id)) = (p.upgrade(), u64::try_from(id)) else {
                return;
            };
            // `takeIf { it?.value?.isNotEmpty() }`.
            let checksum = (on && !value.is_empty()).then(|| FileChecksum {
                algorithm: algorithm.to_string(),
                value: value.to_string(),
            });
            p.update_checksum(id, checksum);
        }
    });
}

fn close() {
    if let Some(p) = OPEN.with(|o| o.borrow_mut().take()) {
        let _ = p.window.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_compare() {
        let saved = FileChecksum::parse("SHA-256:ABCdef").expect("checksum");
        assert_eq!(saved.text(), "SHA-256:ABCdef");
        assert!(FileChecksum::parse("abc").is_none());
        assert!(FileChecksum::parse("a:b:c").is_none());
        let same = FileChecksum {
            algorithm: "sha-256".into(),
            value: "abcDEF".into(),
        };
        assert_eq!(compare(Some(&saved), &same), Status::Matches);
        let other = FileChecksum {
            algorithm: "SHA-256".into(),
            value: "abc".into(),
        };
        assert_eq!(compare(Some(&saved), &other), Status::NotMatches);
        assert_eq!(compare(None, &other), Status::Done);
    }
}
