use super::*;

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("atlas-table-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn places(state: &TableState) -> Vec<(String, f32, f32)> {
    let mut shown: Vec<Column> = state.columns().0.into_iter().filter(|c| c.shown).collect();
    shown.sort_by_key(|c| c.place);
    shown
        .into_iter()
        .map(|c| (c.id.to_string(), c.x, c.width))
        .collect()
}

#[test]
fn columns_follow_each_other_in_their_order() {
    let mut state = TableState::new(DOWNLOADS, None);
    let ids = |s: &TableState| -> Vec<String> { places(s).into_iter().map(|p| p.0).collect() };
    assert_eq!(
        ids(&state),
        [
            "#",
            "Name",
            "Size",
            "Status",
            "Speed",
            "Time Left",
            "Date Added"
        ]
    );
    assert_eq!(state.columns().1, 696.0);
    // Location, the last place, before the name; it shows once it is made visible.
    state.move_column(9, 1);
    assert_eq!(ids(&state).len(), 7);
    state.show("Location", true);
    assert_eq!(ids(&state)[..3], ["#", "Location", "Name"]);
    assert_eq!(places(&state)[2], ("Name".into(), 226.0, 200.0));
    state.show("Name", false);
    state.show("#", false);
    assert_eq!(ids(&state)[..2], ["Location", "Name"]);
    assert_eq!(places(&state)[0].1, 0.0);
    state.move_column(0, 99);
    state.reset();
    assert_eq!(state.columns().1, 696.0);
}

#[test]
fn widths_stay_in_their_range() {
    let mut state = TableState::new(DOWNLOADS, None);
    state.resize("Name", 5000.0);
    state.resize("Size", 10.0);
    state.resize("Status", 130.5);
    state.resize("#", 90.0);
    state.resize("Speed", f32::NAN);
    assert_eq!(
        state.to_json()["sizes"],
        json!({"Name": 1000.0, "Status": 130.5})
    );
    state.resize("Status", 120.0);
    assert_eq!(state.to_json()["sizes"], json!({"Name": 1000.0}));
}

#[test]
fn the_list_state_is_kept_with_the_other_keys() {
    let dir = temp("state");
    let file = dir.join("pageStatesStorage.json");
    let initial = TableState::downloads(&dir);
    assert_eq!(initial.sort.as_ref().unwrap().cell, "Date Added");
    assert!(initial.sort.as_ref().unwrap().descending);
    std::fs::write(
        &file,
        r#"{"global":{"lastSavedLocations":["C:/x"]},"home":{"categoriesWidth":200.0}}"#,
    )
    .unwrap();
    let mut state = TableState::downloads(&dir);
    state.resize("Name", 310.3);
    state.move_column(2, 1);
    state.show("Speed", false);
    state.click_sort("Speed");
    state.click_sort("#");
    state.save_downloads(&dir);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(v["global"]["lastSavedLocations"][0], "C:/x");
    assert_eq!(v["home"]["categoriesWidth"], 200.0);
    let saved = &v["home"]["downloadListState"];
    assert_eq!(saved["sizes"], json!({"Name": 310.3}));
    assert_eq!(saved["order"][1], "Size");
    assert_eq!(
        saved["sortBy"],
        json!({"name": "Speed", "descending": true})
    );
    let again = TableState::downloads(&dir);
    assert_eq!(places(&again), places(&state));
    assert_eq!(again.sort, state.sort);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_saved_state_may_name_other_columns() {
    let mut state = TableState::new(DOWNLOADS, None);
    state.load(&json!({
        "sizes": {"Name": 20.0, "Gone": 5.0},
        "sortBy": {"name": "Gone", "descending": true},
        "visibleCells": ["Location", "Gone"],
        "order": ["Location", "Gone", "Location", "Name"],
    }));
    assert_eq!(
        places(&state),
        [
            ("Location".to_string(), 0.0, 200.0),
            ("Name".to_string(), 200.0, 50.0)
        ]
    );
    assert_eq!(state.order.len(), DOWNLOADS.len());
    assert_eq!(state.sort, None);
}

mod window {
    use slint::platform::{PointerEventButton, WindowEvent};
    use slint::{LogicalPosition, LogicalSize};

    use super::*;
    use crate::ui::{DownloadRow, MainWindow, T};

    /// The home window at 1000 x 700, its table and the number of `changed` calls. The table
    /// is 778 px wide, from 204 (18 right to left); the middle of its header is at y 99.
    struct Home {
        window: MainWindow,
        table: Rc<RefCell<TableState>>,
        changes: Rc<RefCell<u32>>,
    }

    const HEADER: f32 = 99.0;

    /// After the backend of the test's thread was started.
    fn home(rtl: bool) -> Home {
        home_with(rtl, TableState::new(DOWNLOADS, None))
    }

    fn home_with(rtl: bool, table: TableState) -> Home {
        let window = MainWindow::new().unwrap();
        window.global::<T>().set_rtl(rtl);
        let table = Rc::new(RefCell::new(table));
        let changes: Rc<RefCell<u32>> = Rc::default();
        attach(&window, &table, {
            let changes = changes.clone();
            move || *changes.borrow_mut() += 1
        });
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(1000.0, 700.0));
        Home {
            window,
            table,
            changes,
        }
    }

    impl Home {
        fn send(&self, e: WindowEvent) {
            pointer::send(self.window.window(), e);
        }

        fn to(&self, x: f32, y: f32) {
            pointer::to(self.window.window(), x, y);
        }

        fn down(&self, x: f32, y: f32, button: PointerEventButton) {
            pointer::down(self.window.window(), x, y, button);
        }

        fn up(&self, x: f32, y: f32, button: PointerEventButton) {
            pointer::up(self.window.window(), x, y, button);
        }

        fn click(&self, x: f32, y: f32) {
            pointer::click(self.window.window(), x, y);
        }

        fn width(&self, id: &str) -> f32 {
            self.table.borrow().width(id)
        }

        fn order(&self) -> Vec<&'static str> {
            let table = self.table.borrow();
            table.order.iter().map(|i| table.cells[*i].id).collect()
        }
    }

    #[test]
    fn an_edge_of_the_header_resizes_its_column() {
        i_slint_backend_testing::init_no_event_loop();
        // The handle of Name, 10 px from its end, and the way it grows.
        for (rtl, x, grow) in [(false, 436.0, 1.0), (true, 564.0, -1.0)] {
            let home = home(rtl);
            home.down(x, HEADER, PointerEventButton::Left);
            for (moved, width) in [
                (50.0, 250.0),
                (400.0, 600.0),
                (-500.0, 50.0),
                (3000.0, 1000.0),
                (20.0, 220.0),
            ] {
                home.to(x + moved * grow, HEADER);
                assert_eq!(home.width("Name"), width, "rtl {rtl}, {moved}");
            }
            assert_eq!(*home.changes.borrow(), 0);
            home.up(x + 20.0 * grow, HEADER, PointerEventButton::Left);
            assert_eq!(*home.changes.borrow(), 1);
            // The next column's handle went along, and no drag sorted.
            let next = x + 90.0 * grow;
            home.down(next, HEADER, PointerEventButton::Left);
            home.to(next + 15.0 * grow, HEADER);
            home.up(next + 15.0 * grow, HEADER, PointerEventButton::Left);
            assert_eq!(home.width("Size"), 85.0);
            assert_eq!(home.table.borrow().sort, None);
        }
    }

    #[test]
    fn a_click_on_the_header_sorts() {
        i_slint_backend_testing::init_no_event_loop();
        let home = home(false);
        let sort = || {
            let sort = home.table.borrow().sort.clone();
            let columns = home.window.global::<Columns>();
            let shown = (
                columns.get_sort_cell().to_string(),
                columns.get_sort_descending(),
            );
            assert_eq!(sort.map(|s| (s.cell, s.descending)), Some(shown.clone()));
            shown
        };
        home.click(300.0, HEADER);
        assert_eq!(sort(), ("Name".into(), true));
        home.click(300.0, HEADER);
        assert_eq!(sort(), ("Name".into(), false));
        home.click(560.0, HEADER);
        assert_eq!(sort(), ("Status".into(), true));
    }

    #[test]
    fn the_menu_moves_hides_and_resets_columns() {
        i_slint_backend_testing::init_no_event_loop();
        let home = home(false);
        let columns = home.window.global::<Columns>();
        // On a name, on a handle and beside the last column.
        for x in [300.0, 435.0, 960.0] {
            home.down(x, HEADER, PointerEventButton::Right);
            home.up(x, HEADER, PointerEventButton::Right);
            assert!(columns.get_menu_open(), "{x}");
            home.click(100.0, 650.0);
            assert!(!columns.get_menu_open(), "{x}");
        }
        home.down(500.0, HEADER, PointerEventButton::Right);
        home.up(500.0, HEADER, PointerEventButton::Right);
        // The lines start 33 px under the pointer, 36 px each.
        let line = |place: usize| HEADER + 33.0 + 18.0 + 36.0 * place as f32;
        let (grip, check) = (518.0, 542.0);
        home.down(grip, line(1), PointerEventButton::Left);
        home.to(grip, line(1) + 10.0);
        assert_eq!(*home.changes.borrow(), 0);
        home.to(grip, line(3));
        assert_eq!(home.order()[..4], ["#", "Size", "Status", "Name"]);
        home.to(grip, line(2));
        assert_eq!(home.order()[..4], ["#", "Size", "Name", "Status"]);
        home.to(grip, line(0) - 300.0);
        home.up(grip, line(0) - 300.0, PointerEventButton::Left);
        assert_eq!(home.order()[..4], ["Name", "#", "Size", "Status"]);
        assert_eq!(*home.changes.borrow(), 3);

        let shown = |id: &str| {
            let cells = home.table.borrow().columns().0;
            cells.iter().find(|c| c.id == id).unwrap().shown
        };
        home.click(check, line(2));
        assert!(!shown("Size"));
        home.click(check, line(2));
        assert!(shown("Size"));
        home.click(check, line(9));
        assert!(shown("Location"));
        // Name always shows.
        home.click(check, line(0));
        assert!(shown("Name"));
        assert!(columns.get_menu_open());
        home.click(check, HEADER + 33.0 + 360.0 + 1.0 + 16.0);
        assert!(!shown("Location"));
        assert_eq!(home.order()[..3], ["#", "Name", "Size"]);
    }

    /// Columns wider than the table: the first one stays at the start, the bar under the rows
    /// scrolls to the last one, rows and header together.
    #[test]
    fn wide_columns_scroll() {
        i_slint_backend_testing::init_no_event_loop();
        for (rtl, start, end) in [(false, 204.0, 982.0), (true, 796.0, 18.0)] {
            let home = home(rtl);
            let way = if rtl { -1.0 } else { 1.0 };
            let log: Rc<RefCell<Vec<String>>> = Rc::default();
            home.window.on_select_all({
                let log = log.clone();
                move |on| log.borrow_mut().push(format!("all {on}"))
            });
            home.window.on_toggle_check({
                let log = log.clone();
                move |id, on| log.borrow_mut().push(format!("{id} {on}"))
            });
            home.window
                .set_rows(ModelRc::from(Rc::new(VecModel::from(vec![DownloadRow {
                    id: 7,
                    ..Default::default()
                }]))));
            let name = start + 232.0 * way;
            home.down(name, HEADER, PointerEventButton::Left);
            home.to(name + 800.0 * way, HEADER);
            home.up(name + 800.0 * way, HEADER, PointerEventButton::Left);
            assert_eq!(home.width("Name"), 1000.0);
            // 26 px wide after 16, the box 4 px in it; the row under the header.
            let boxes = start + 26.0 * way;
            let press = || {
                home.click(boxes, HEADER);
                home.click(boxes, 134.0);
                std::mem::take(&mut *log.borrow_mut())
            };
            assert_eq!(press(), ["all true", "7 true"], "rtl {rtl}");
            // The table ends 30 px over the window's bottom, the bar's middle 7 px over it.
            let bar = 700.0 - 30.0 - 7.0;
            home.down(start + 50.0 * way, bar, PointerEventButton::Left);
            home.to(start + 2000.0 * way, bar);
            home.up(start + 2000.0 * way, bar, PointerEventButton::Left);
            assert!(!press().contains(&"all true".to_string()), "rtl {rtl}");
            // The handle of Date Added, 16 + 10 px from the end.
            let last = end - 26.0 * way;
            home.down(last, HEADER, PointerEventButton::Left);
            home.to(last + 20.0 * way, HEADER);
            assert_eq!(home.width("Date Added"), 120.0, "rtl {rtl}");
            home.up(last + 20.0 * way, HEADER, PointerEventButton::Left);
        }
    }

    /// Saved widths may be wider than the window: it opens at the first column, and the wheel's
    /// place stays when the window grows.
    #[test]
    fn a_wide_table_opens_at_its_start() {
        i_slint_backend_testing::init_no_event_loop();
        for (rtl, start, way) in [(false, 204.0, 1.0), (true, 796.0, -1.0)] {
            let mut table = TableState::new(DOWNLOADS, None);
            table.resize("Name", 1000.0);
            let home = home_with(rtl, table);
            let all: Rc<RefCell<u32>> = Rc::default();
            home.window.on_select_all({
                let all = all.clone();
                move |_| *all.borrow_mut() += 1
            });
            home.to(start + 5.0 * way, 500.0);
            home.click(start + 26.0 * way, HEADER);
            assert_eq!(*all.borrow(), 1, "rtl {rtl}");
            home.send(WindowEvent::PointerScrolled {
                position: LogicalPosition::new(start + 100.0 * way, 300.0),
                delta_x: -15.0 * way,
                delta_y: 0.0,
            });
            home.click(start + 11.0 * way, HEADER);
            assert_eq!(*all.borrow(), 2, "rtl {rtl}");
            home.window
                .window()
                .set_size(LogicalSize::new(1100.0, 700.0));
            home.to(start, 500.0);
            let start = if rtl { start + 100.0 } else { start };
            home.click(start + 11.0 * way, HEADER);
            assert_eq!(*all.borrow(), 3, "rtl {rtl}");
        }
    }

    /// The handle beside the side bar: 0 to 500 px, the table takes the rest.
    #[test]
    fn the_side_bar_resizes() {
        i_slint_backend_testing::init_no_event_loop();
        for (rtl, edge, way) in [(false, 0.0, 1.0), (true, 1000.0, -1.0)] {
            let home = home(rtl);
            let ends: Rc<RefCell<Vec<f32>>> = Rc::default();
            home.window.on_side_resized({
                let (ends, weak) = (ends.clone(), home.window.as_weak());
                move || {
                    ends.borrow_mut()
                        .push(weak.unwrap().get_side_width().round())
                }
            });
            // 8 px after the side bar, in the middle of the 5 px.
            let x = |width: f32| edge + (width + 10.5) * way;
            let y = 400.0;
            home.down(x(185.0), y, PointerEventButton::Left);
            for (to, width) in [(230.0, 230.0), (900.0, 500.0), (-90.0, 0.0), (320.0, 320.0)] {
                home.to(x(to), y);
                assert_eq!(home.window.get_side_width().round(), width, "rtl {rtl}");
            }
            assert!(ends.borrow().is_empty());
            home.up(x(320.0), y, PointerEventButton::Left);
            assert_eq!(*ends.borrow(), [320.0]);
            // The table begins 135 px later: the handle of Name.
            let name = edge + (436.0 + 135.0) * way;
            home.down(name, HEADER, PointerEventButton::Left);
            home.to(name + 30.0 * way, HEADER);
            home.up(name + 30.0 * way, HEADER, PointerEventButton::Left);
            assert_eq!(home.width("Name"), 230.0, "rtl {rtl}");
            // In a narrow window with a wide side bar the table ends inside the window, so its
            // scroll bar reaches the last column: 24 px of padding, 26 + 16 to the handle.
            home.window.set_side_width(500.0);
            home.window
                .window()
                .set_size(LogicalSize::new(760.0, 700.0));
            let (start, end) = if rtl {
                (760.0 - 519.0, 18.0)
            } else {
                (519.0, 742.0)
            };
            let bar = 700.0 - 30.0 - 7.0;
            home.down(start + 5.0 * way, bar, PointerEventButton::Left);
            home.to(end + 500.0 * way, bar);
            home.up(end + 500.0 * way, bar, PointerEventButton::Left);
            let last = end - 26.0 * way;
            home.down(last, HEADER, PointerEventButton::Left);
            home.to(last + 20.0 * way, HEADER);
            assert_eq!(home.width("Date Added"), 120.0, "rtl {rtl}");
            home.up(last + 20.0 * way, HEADER, PointerEventButton::Left);
        }
    }

    /// More categories than the window is high: the wheel brings the last ones up.
    #[test]
    fn a_long_side_bar_scrolls() {
        i_slint_backend_testing::init_no_event_loop();
        let home = home(false);
        let rows: Vec<crate::ui::SideItem> = (0..40)
            .map(|i| crate::ui::SideItem {
                key: format!("cat:{i}").into(),
                title: "A category with a name longer than the side bar".into(),
                ..Default::default()
            })
            .collect();
        home.window
            .set_categories(ModelRc::from(Rc::new(VecModel::from(rows))));
        home.click(80.0, 600.0);
        let first = home.window.get_filter().to_string();
        home.send(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(80.0, 600.0),
            delta_x: 0.0,
            delta_y: -300.0,
        });
        home.click(80.0, 600.0);
        let number = |key: &str| key["cat:".len()..].parse::<i32>().unwrap();
        assert_eq!(number(&home.window.get_filter()) - number(&first), 10);
    }

    /// The checksum window has no check box column and five cells with their own ranges.
    #[test]
    fn the_checksum_columns_resize() {
        use crate::ui::{ChecksumRow, ChecksumWindow};
        i_slint_backend_testing::init_no_event_loop();
        for (rtl, start, way) in [(false, 16.0, 1.0), (true, 884.0, -1.0)] {
            let window = ChecksumWindow::new().unwrap();
            window.global::<T>().set_rtl(rtl);
            let table = Rc::new(RefCell::new(TableState::new(CHECKSUMS, None)));
            attach(&window, &table, || {});
            window.set_rows(ModelRc::from(Rc::new(VecModel::from(vec![ChecksumRow {
                saved: "ab".into(),
                has_saved: true,
                ..Default::default()
            }]))));
            window.show().unwrap();
            let w = window.window();
            w.set_size(LogicalSize::new(900.0, 400.0));
            // The handle of the algorithm column: 300 + 150 + 60 less 10.
            let y = 48.0;
            let edge = start + 500.0 * way;
            pointer::drag(w, (edge, y), (edge - 30.0 * way, y));
            assert_eq!(table.borrow().width("algorithm"), 60.0, "rtl {rtl}");
            pointer::drag(w, (edge, y), (edge + 400.0 * way, y));
            assert_eq!(table.borrow().width("algorithm"), 300.0, "rtl {rtl}");
            // No column sorts.
            pointer::click(w, start + 50.0 * way, y);
            assert_eq!(table.borrow().sort, None);
            // The menu of the header hides a column.
            pointer::down(w, start + 50.0 * way, y, PointerEventButton::Right);
            pointer::up(w, start + 50.0 * way, y, PointerEventButton::Right);
            assert!(window.global::<Columns>().get_menu_open(), "rtl {rtl}");
        }
    }

    /// More downloads than fit: the bar at the end of the table scrolls to the last one, and
    /// fewer rows bring the list back.
    #[test]
    fn a_long_list_has_a_scroll_bar() {
        i_slint_backend_testing::init_no_event_loop();
        for (rtl, start, way) in [(false, 204.0, 1.0), (true, 796.0, -1.0)] {
            let home = home(rtl);
            let clicked: Rc<RefCell<Vec<i32>>> = Rc::default();
            home.window.on_toggle_check({
                let clicked = clicked.clone();
                move |id, _| clicked.borrow_mut().push(id)
            });
            let rows = |n: i32| {
                let rows: Vec<DownloadRow> = (0..n)
                    .map(|id| DownloadRow {
                        id,
                        ..Default::default()
                    })
                    .collect();
                home.window
                    .set_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
                slint::platform::update_timers_and_animations();
            };
            // The check box of the row at `y`.
            let at = |y: f32| {
                home.click(start + 26.0 * way, y);
                clicked.borrow_mut().pop()
            };
            rows(100);
            assert_eq!(at(134.0), Some(0), "rtl {rtl}");
            // 778 px of table, the bar's middle 7 px before its end; from the header down.
            let bar = start + 771.0 * way;
            home.down(bar, 90.0, PointerEventButton::Left);
            home.to(bar, 2000.0);
            home.up(bar, 2000.0, PointerEventButton::Left);
            assert_eq!(at(649.5), Some(99), "rtl {rtl}");
            // A press beside the thumb brings it there.
            home.click(bar, 375.0);
            assert_eq!(at(412.5), Some(50), "rtl {rtl}");
            rows(1);
            assert_eq!(at(134.0), Some(0), "rtl {rtl}");
            // 13 rows fit in 546 px, but not over the bar of a wide column: both bars show.
            home.window
                .window()
                .set_size(LogicalSize::new(1000.0, 690.0));
            rows(13);
            let name = start + 232.0 * way;
            home.down(name, HEADER, PointerEventButton::Left);
            home.to(name + 800.0 * way, HEADER);
            home.up(name + 800.0 * way, HEADER, PointerEventButton::Left);
            let under = 690.0 - 30.0 - 7.0;
            home.down(start + 50.0 * way, under, PointerEventButton::Left);
            home.to(start + 2000.0 * way, under);
            home.up(start + 2000.0 * way, under, PointerEventButton::Left);
            // The handle of the last column, before the 14 px of the bar.
            let last = start + (778.0 - 14.0 - 26.0) * way;
            home.down(last, HEADER, PointerEventButton::Left);
            home.to(last + 20.0 * way, HEADER);
            home.up(last + 20.0 * way, HEADER, PointerEventButton::Left);
            assert_eq!(home.width("Date Added"), 120.0, "rtl {rtl}");
        }
    }
}
