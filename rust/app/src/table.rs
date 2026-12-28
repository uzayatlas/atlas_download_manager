//! The columns of a table (`TableState`, `TableCell`, `ShowColumnConfigMenu`): their widths,
//! order and visibility, the sort, and `SerializableTableState` in `pageStatesStorage.json`.
//! The header, the rows and the menu of `ui/table.slint` all read the one list of `columns`.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use serde_json::{Value, json};
use slint::{ComponentHandle, Global, ModelRc, VecModel};

use crate::sort::{DEFAULT_IS_DESCENDING, Sort};
use crate::ui::{Column, Columns};

/// `TableCell`: its id in the saved state, the key of its name, `CellSize` and what it can do.
pub struct Cell {
    id: &'static str,
    title: &'static str,
    width: f32,
    /// `CellSize.Resizeable.range`; `None` is `CellSize.Fixed`.
    range: Option<(f32, f32)>,
    /// `SortableCell`.
    sortable: bool,
    /// In `initialVisibleItems`.
    shown: bool,
    /// In `forceVisibleCells`.
    forced: bool,
}

impl Cell {
    const fn new(id: &'static str, title: &'static str, width: f32, range: (f32, f32)) -> Cell {
        Cell {
            id,
            title,
            width,
            range: Some(range),
            sortable: true,
            shown: true,
            forced: false,
        }
    }

    /// The check box column of both tables.
    const fn check() -> Cell {
        Cell {
            id: "#",
            title: "#",
            width: 26.0,
            range: None,
            sortable: false,
            shown: true,
            forced: false,
        }
    }

    /// `CellSize.Fixed`.
    const fn fixed(mut self) -> Cell {
        self.range = None;
        self
    }

    /// Not a `SortableCell`.
    const fn unsorted(mut self) -> Cell {
        self.sortable = false;
        self
    }

    const fn hidden(mut self) -> Cell {
        self.shown = false;
        self
    }

    const fn forced(mut self) -> Cell {
        self.forced = true;
        self
    }
}

/// `DownloadListCells.allCells`. `ui/main.slint` reads them by their place here.
pub const DOWNLOADS: &[Cell] = &[
    Cell::check(),
    Cell::new("Name", "name", 200.0, (50.0, 1000.0)).forced(),
    Cell::new("Size", "size", 70.0, (70.0, 110.0)),
    Cell::new("Status", "status", 120.0, (100.0, 140.0)),
    Cell::new("Speed", "speed", 80.0, (70.0, 110.0)),
    Cell::new("Time Left", "time_left", 100.0, (70.0, 150.0)),
    Cell::new("Date Added", "date_added", 100.0, (90.0, 150.0)),
    Cell::new("Date Started", "date_started", 100.0, (90.0, 150.0)).hidden(),
    Cell::new("Date Finished", "date_finished", 100.0, (90.0, 150.0)).hidden(),
    Cell::new("Location", "location", 200.0, (50.0, 1000.0)).hidden(),
];

/// `AddMultiItemTableCells.all()`. `ui/multi.slint` reads them by their place here.
pub const NEW_DOWNLOADS: &[Cell] = &[
    Cell::check().forced(),
    Cell::new("Name", "name", 350.0, (120.0, 1000.0)).forced(),
    Cell::new("Size", "size", 100.0, (100.0, 180.0)),
    Cell::new("Link", "link", 240.0, (120.0, 2000.0)),
];

/// `FileChecksumTableCells.cells`. `ui/checksum.slint` reads them by their place here.
pub const CHECKSUMS: &[Cell] = &[
    Cell::new("name", "name", 300.0, (100.0, 1000.0)).unsorted(),
    Cell::new("status", "status", 150.0, (100.0, 1000.0)).unsorted(),
    Cell::new("algorithm", "checksum_algorithm", 60.0, (60.0, 300.0)).unsorted(),
    Cell::new(
        "calculated_checksum",
        "calculated_checksum",
        150.0,
        (100.0, 1000.0),
    )
    .unsorted(),
    Cell::new("saved_checksum", "saved_checksum", 150.0, (100.0, 1000.0)).unsorted(),
];

/// `TranslatorsCells.all()`. `ui/credits.slint` reads them by their place here.
pub const TRANSLATORS: &[Cell] = &[
    Cell::new("language", "language", 200.0, (100.0, 1000.0)),
    Cell::new("translators", "translators", 350.0, (100.0, 1000.0)).unsorted(),
];

/// `LibraryCells.all()`. `ui/credits.slint` reads them by their place here.
pub const LIBRARIES: &[Cell] = &[
    Cell::new("Name", "name", 250.0, (100.0, 1000.0)),
    Cell::new("Author", "author", 150.0, (100.0, 200.0)),
    Cell::new("License", "license", 150.0, (100.0, 200.0)),
];

/// `PartInfoCells.all()`. `ui/progress.slint` reads them by their place here.
pub const PARTS: &[Cell] = &[
    Cell::new("Number", "#", 32.0, (32.0, 32.0))
        .unsorted()
        .fixed(),
    Cell::new("Status", "status", 100.0, (100.0, 200.0)).unsorted(),
    Cell::new(
        "Downloaded",
        "parts_info_downloaded_size",
        90.0,
        (90.0, 200.0),
    )
    .unsorted(),
    Cell::new("Total", "parts_info_total_size", 90.0, (90.0, 200.0)).unsorted(),
];

/// `TableState`; `sizes` and `shown` run along `cells`, `order` holds places in it.
pub struct TableState {
    cells: &'static [Cell],
    initial_sort: Option<Sort>,
    /// `customSizes`: only widths other than the cell's own.
    sizes: Vec<Option<f32>>,
    order: Vec<usize>,
    shown: Vec<bool>,
    pub sort: Option<Sort>,
}

impl TableState {
    pub fn new(cells: &'static [Cell], initial_sort: Option<Sort>) -> TableState {
        let mut state = TableState {
            cells,
            initial_sort,
            sizes: Vec::new(),
            order: Vec::new(),
            shown: Vec::new(),
            sort: None,
        };
        state.reset();
        state
    }

    /// `HomeComponent.tableState`: the download list as it was left.
    pub fn downloads(config: &Path) -> TableState {
        let initial = Sort {
            cell: "Date Added".into(),
            descending: DEFAULT_IS_DESCENDING,
        };
        let mut state = TableState::new(DOWNLOADS, Some(initial));
        if let Some(saved) = crate::add::page_states(config)
            .get("home")
            .and_then(|h| h.get("downloadListState"))
            .filter(|s| s.is_object())
        {
            state.load(saved);
        }
        state
    }

    /// Writes `home.downloadListState`, keeping every other key of the file.
    pub fn save_downloads(&self, config: &Path) {
        crate::add::edit_home_state(config, |home| home["downloadListState"] = self.to_json());
    }

    pub fn reset(&mut self) {
        self.sizes = vec![None; self.cells.len()];
        self.order = (0..self.cells.len()).collect();
        self.shown = self.cells.iter().map(|c| c.shown || c.forced).collect();
        self.sort = self.initial_sort.clone();
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.cells.iter().position(|c| c.id == id)
    }

    /// `onCellSizeChanged`: within the cell's range; its own width is no custom one.
    pub fn resize(&mut self, id: &str, width: f32) {
        if let Some(i) = self.find(id)
            && let Some((min, max)) = self.cells[i].range
            && width.is_finite()
        {
            let width = width.clamp(min, max);
            self.sizes[i] = (width != self.cells[i].width).then_some(width);
        }
    }

    /// `setOrder { it.shifted(from, to - from) }`: places among all columns, hidden ones too.
    pub fn move_column(&mut self, from: usize, to: usize) {
        if from < self.order.len() && to < self.order.len() {
            let cell = self.order.remove(from);
            self.order.insert(to, cell);
        }
    }

    /// `setVisibleCells`; a `forceVisibleCells` one stays.
    pub fn show(&mut self, id: &str, on: bool) {
        if let Some(i) = self.find(id) {
            self.shown[i] = on || self.cells[i].forced;
        }
    }

    /// `MaybeSortableCell`: a click on the header or on the marks in the menu.
    pub fn click_sort(&mut self, id: &str) {
        if self.find(id).is_some_and(|i| self.cells[i].sortable) {
            self.sort = Some(Sort::clicked(self.sort.as_ref(), id));
        }
    }

    /// `TableState.load`. Unknown columns are skipped, the ones not named go last. A state
    /// without `visibleCells` (never written by Kotlin) keeps the initial ones.
    fn load(&mut self, saved: &Value) {
        let known = |key: &str| -> Option<Vec<usize>> {
            let ids = saved.get(key)?.as_array()?;
            Some(
                ids.iter()
                    .filter_map(|id| self.find(id.as_str()?))
                    .collect(),
            )
        };
        let mut order: Vec<usize> = Vec::new();
        for i in known("order")
            .unwrap_or_default()
            .into_iter()
            .chain(0..self.cells.len())
        {
            if !order.contains(&i) {
                order.push(i);
            }
        }
        let shown = known("visibleCells");
        self.order = order;
        if let Some(shown) = shown {
            for (i, cell) in self.cells.iter().enumerate() {
                self.shown[i] = cell.forced || shown.contains(&i);
            }
        }
        if let Some(sizes) = saved.get("sizes").and_then(Value::as_object) {
            for (id, width) in sizes {
                if let Some(width) = width.as_f64() {
                    self.resize(id, width as f32);
                }
            }
        }
        // A saved `null` or a column that cannot sort: no sort.
        self.sort = saved.get("sortBy").and_then(|by| {
            let cell = by.get("name")?.as_str()?;
            self.cells[self.find(cell)?].sortable.then(|| Sort {
                cell: cell.into(),
                descending: by
                    .get("descending")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        });
    }

    /// `TableState.save`.
    fn to_json(&self) -> Value {
        let ids = |places: &mut dyn Iterator<Item = usize>| -> Vec<&str> {
            places.map(|i| self.cells[i].id).collect()
        };
        let sizes: serde_json::Map<String, Value> = self
            .cells
            .iter()
            .zip(&self.sizes)
            .filter_map(|(c, w)| Some((c.id.to_string(), crate::add::float_json((*w)?))))
            .collect();
        json!({
            "sizes": sizes,
            "sortBy": self.sort.as_ref().map(|s| json!({"name": s.cell, "descending": s.descending})),
            "visibleCells": ids(&mut (0..self.cells.len()).filter(|i| self.shown[*i])),
            "order": ids(&mut self.order.iter().copied()),
        })
    }

    #[cfg(test)]
    pub fn width(&self, id: &str) -> f32 {
        let i = self.find(id).unwrap();
        self.sizes[i].unwrap_or(self.cells[i].width)
    }

    /// The columns as the window draws them, in the order of `cells`, and the width of all
    /// visible ones.
    fn columns(&self) -> (Vec<Column>, f32) {
        let mut columns = vec![Column::default(); self.cells.len()];
        let mut x = 0.0;
        for (place, &i) in self.order.iter().enumerate() {
            let cell = &self.cells[i];
            let width = self.sizes[i].unwrap_or(cell.width);
            columns[i] = Column {
                id: cell.id.into(),
                title: cell.title.into(),
                x,
                width,
                shown: self.shown[i],
                forced: cell.forced,
                resizable: cell.range.is_some(),
                sortable: cell.sortable,
                place: place as i32,
            };
            if self.shown[i] {
                x += width;
            }
        }
        (columns, x)
    }
}

/// Shows the state in a window's `Columns` and takes the changes made there. `changed` runs
/// after each of them; a drag of a column's edge is one change, at its end.
pub fn attach<C>(window: &C, state: &Rc<RefCell<TableState>>, changed: impl Fn() + 'static)
where
    C: ComponentHandle + 'static,
    for<'a> Columns<'a>: Global<'a, C>,
{
    let model = Rc::new(VecModel::<Column>::default());
    let columns = window.global::<Columns>();
    columns.set_cells(ModelRc::from(model.clone()));
    let show = {
        let (state, weak) = (state.clone(), window.as_weak());
        Rc::new(move || {
            let Some(window) = weak.upgrade() else {
                return;
            };
            let state = state.borrow();
            let (cells, width) = state.columns();
            crate::ui::sync_rows(&model, cells);
            let columns = window.global::<Columns>();
            columns.set_total_width(width);
            columns.set_sort_cell(state.sort.as_ref().map_or("", |s| &s.cell).into());
            columns.set_sort_descending(state.sort.as_ref().is_some_and(|s| s.descending));
        })
    };
    show();
    let changed = Rc::new(changed);
    // One change of the state, shown and told.
    let edit = {
        let (state, show, changed) = (state.clone(), show.clone(), changed.clone());
        Rc::new(move |f: &dyn Fn(&mut TableState)| {
            f(&mut state.borrow_mut());
            show();
            changed();
        })
    };
    columns.on_resized({
        let state = state.clone();
        move |id, width| {
            state.borrow_mut().resize(&id, width);
            show();
        }
    });
    columns.on_resize_ended(move || changed());
    columns.on_sort({
        let edit = edit.clone();
        move |id| edit(&|s| s.click_sort(&id))
    });
    columns.on_show_column({
        let edit = edit.clone();
        move |id, on| edit(&|s| s.show(&id, on))
    });
    columns.on_moved({
        let edit = edit.clone();
        move |from, to| {
            if let (Ok(from), Ok(to)) = (usize::try_from(from), usize::try_from(to)) {
                edit(&|s| s.move_column(from, to));
            }
        }
    });
    columns.on_reset(move || edit(&TableState::reset));
}

/// The pointer in a window of the testing backend.
#[cfg(test)]
pub(crate) mod pointer {
    use slint::platform::{PointerEventButton, WindowEvent};
    use slint::{LogicalPosition, Window};

    pub fn send(w: &Window, e: WindowEvent) {
        w.dispatch_event(e);
        // Runs the `changed` callbacks.
        slint::platform::update_timers_and_animations();
    }

    pub fn to(w: &Window, x: f32, y: f32) {
        let position = LogicalPosition::new(x, y);
        send(w, WindowEvent::PointerMoved { position });
    }

    pub fn down(w: &Window, x: f32, y: f32, button: PointerEventButton) {
        to(w, x, y);
        let position = LogicalPosition::new(x, y);
        send(w, WindowEvent::PointerPressed { position, button });
    }

    pub fn up(w: &Window, x: f32, y: f32, button: PointerEventButton) {
        let position = LogicalPosition::new(x, y);
        send(w, WindowEvent::PointerReleased { position, button });
    }

    pub fn click(w: &Window, x: f32, y: f32) {
        drag(w, (x, y), (x, y));
    }

    pub fn drag(w: &Window, from: (f32, f32), end: (f32, f32)) {
        down(w, from.0, from.1, PointerEventButton::Left);
        to(w, end.0, end.1);
        up(w, end.0, end.1, PointerEventButton::Left);
    }
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;
