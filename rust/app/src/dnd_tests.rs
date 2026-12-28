use std::rc::Rc;

use slint::platform::Key;
use slint::{ModelRc, VecModel};
use windows::Win32::System::Ole::OleInitialize;

use super::*;
use crate::ui::{DownloadRow, SideItem};

fn text_data(text: &str) -> IDataObject {
    let data = data_object(&[]).unwrap();
    let bytes: Vec<u8> = text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    set_data(&data, CF_UNICODETEXT, &bytes).unwrap();
    data
}

fn home() -> MainWindow {
    i_slint_backend_testing::init_no_event_loop();
    // SAFETY: OLE of this test's thread.
    unsafe { OleInitialize(None).unwrap() };
    let w = MainWindow::new().unwrap();
    let side = |keys: &[&str]| {
        let items: Vec<SideItem> = keys
            .iter()
            .map(|k| SideItem {
                key: (*k).into(),
                title: (*k).into(),
                ..SideItem::default()
            })
            .collect();
        ModelRc::from(Rc::new(VecModel::from(items)))
    };
    w.set_categories(side(&["cat:1", "cat:2", "cat:3"]));
    w.set_queues(side(&["queue:0", "queue:5"]));
    w.show().unwrap();
    w.window().set_size(slint::LogicalSize::new(1000.0, 700.0));
    w
}

/// The middle of the side bar row with `key`, found with the pointer of a drag.
fn middle_of(w: &MainWindow, key: &str) -> i32 {
    w.set_items_dragging(true);
    let hits: Vec<i32> = (34..690)
        .filter(|y| {
            row_under(w, LogicalPosition::new(80.0, *y as f32));
            w.get_drop_key() == key
        })
        .collect();
    w.set_items_dragging(false);
    w.set_drop_key("".into());
    assert!(hits.len() >= 25, "{key}: {hits:?}");
    hits[hits.len() / 2]
}

/// Without a native window `ScreenToClient` changes nothing: the points are the window's.
fn target(w: &MainWindow) -> IDropTarget {
    Target::new(w, HWND::default()).into()
}

const NO_KEYS: MODIFIERKEYS_FLAGS = MODIFIERKEYS_FLAGS(0);

fn both() -> DROPEFFECT {
    DROPEFFECT_COPY | DROPEFFECT_MOVE
}

#[test]
fn files_and_text_come_through_the_data_object() {
    // SAFETY: OLE of this test's thread.
    unsafe { OleInitialize(None).unwrap() };
    let files = vec![
        PathBuf::from(r"C:\Downloads\a b.zip"),
        PathBuf::from(r"C:\İndirilenler\ışık.mp4"),
    ];
    let data = data_object(&files).unwrap();
    assert_eq!(files_in(&data), Some(files));
    assert_eq!(text_of(&data), None);
    let text = text_data("https://a.example/ş.zip");
    assert_eq!(text_of(&text).as_deref(), Some("https://a.example/ş.zip"));
    assert_eq!(files_in(&text), None);
    let empty = data_object(&[]).unwrap();
    assert_eq!((files_in(&empty), text_of(&empty)), (None, None));
}

#[test]
fn a_drag_has_a_picture_and_keeps_its_files() {
    // SAFETY: OLE of this test's thread.
    unsafe { OleInitialize(None).unwrap() };
    let file = std::env::current_exe().unwrap();
    let data = data_object(std::slice::from_ref(&file)).unwrap();
    set_picture(&data, Some(&file)).unwrap();
    assert_eq!(files_in(&data), Some(vec![file]));
    // Unfinished downloads have no file, and one that is gone has no icon.
    for file in [None, Some(Path::new(r"Z:\atlas-no-such-file.zip"))] {
        let data = data_object(&[]).unwrap();
        set_picture(&data, file).unwrap();
        assert_eq!(files_in(&data), None);
    }
}

#[test]
fn downloads_drop_on_a_category_or_queue() {
    let w = home();
    let dropped: Rc<RefCell<Vec<(String, Vec<i64>)>>> = Rc::default();
    w.on_items_dropped({
        let dropped = dropped.clone();
        move |key| dropped.borrow_mut().push((key.to_string(), dragged()))
    });
    let (category, queue) = (middle_of(&w, "cat:2"), middle_of(&w, "queue:5"));
    let target = target(&w);
    let data = data_object(&[]).unwrap();
    let at = |y| POINTL { x: 80, y };
    DRAGGED.with(|d| *d.borrow_mut() = vec![7, 9]);
    // SAFETY: the calls OLE makes, with valid pointers.
    unsafe {
        let mut effect = both();
        // Over the list: no target, and not the page's either.
        let list = POINTL { x: 600, y: 300 };
        target.DragEnter(&data, NO_KEYS, list, &mut effect).unwrap();
        assert_eq!(effect, DROPEFFECT_NONE);
        assert!(w.get_items_dragging() && !w.get_drop_open());
        effect = both();
        target.DragOver(NO_KEYS, at(category), &mut effect).unwrap();
        assert_eq!(effect, DROPEFFECT_COPY);
        assert_eq!(w.get_drop_key(), "cat:2");
        effect = both();
        target.Drop(&data, NO_KEYS, at(queue), &mut effect).unwrap();
        assert_eq!(effect, DROPEFFECT_COPY);
        assert_eq!(*dropped.borrow(), [("queue:5".to_string(), vec![7, 9])]);
        assert!(!w.get_items_dragging() && w.get_drop_key().is_empty());

        // Shift: only a move is allowed.
        effect = DROPEFFECT_MOVE;
        target
            .DragEnter(&data, NO_KEYS, at(category), &mut effect)
            .unwrap();
        assert_eq!(effect, DROPEFFECT_MOVE);
        target.DragLeave().unwrap();
        assert!(!w.get_items_dragging() && w.get_drop_key().is_empty());
        effect = both();
        target.DragEnter(&data, NO_KEYS, list, &mut effect).unwrap();
        target.Drop(&data, NO_KEYS, list, &mut effect).unwrap();
        assert_eq!(effect, DROPEFFECT_NONE);
    }
    assert_eq!(dropped.borrow().len(), 1);
    DRAGGED.with(|d| d.borrow_mut().clear());
}

#[test]
fn links_of_other_programs_are_counted() {
    let w = home();
    let target = target(&w);
    let at = POINTL { x: 500, y: 300 };
    let dir = std::env::temp_dir().join(format!("atlas-dnd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (large, list) = (dir.join("large.txt"), dir.join("list.txt"));
    std::fs::write(&large, vec![b'x'; LARGEST_LINK_FILE as usize + 1]).unwrap();
    std::fs::write(
        &list,
        "https://a.example/1.zip\nhttps://a.example/2.zip\nhttps://a.example/1.zip",
    )
    .unwrap();
    // SAFETY: the calls OLE makes, with valid pointers.
    unsafe {
        let links = |data: &IDataObject, allowed: DROPEFFECT| {
            let mut effect = allowed;
            target.DragEnter(data, NO_KEYS, at, &mut effect).unwrap();
            let shown = w.get_drop_open().then(|| w.get_drop_links());
            assert!(!w.get_items_dragging());
            target.DragLeave().unwrap();
            assert!(!w.get_drop_open());
            (shown, effect)
        };
        let page = text_data("https://a.example/1.zip and https://b.example/2.zip");
        assert_eq!(links(&page, both()), (Some(2), DROPEFFECT_COPY));
        assert_eq!(links(&page, DROPEFFECT_LINK), (Some(2), DROPEFFECT_LINK));
        // A move alone would delete the text in its program.
        assert_eq!(links(&page, DROPEFFECT_MOVE).1, DROPEFFECT_NONE);
        assert_eq!(links(&text_data("no link"), both()).0, Some(0));
        let files = data_object(&[dir.clone(), large, list]).unwrap();
        assert_eq!(links(&files, both()).0, Some(2));
        assert_eq!(
            links(&data_object(&[]).unwrap(), both()),
            (None, DROPEFFECT_NONE)
        );
        let mut effect = both();
        target.DragEnter(&page, NO_KEYS, at, &mut effect).unwrap();
        target.Drop(&page, NO_KEYS, at, &mut effect).unwrap();
        assert_eq!(effect, DROPEFFECT_COPY);
        assert!(!w.get_drop_open());
    }
    assert!(LINKS.with(|l| l.borrow().is_empty()));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A press on one of several selected rows keeps them for a drag, and selects the row alone
/// when it comes up without one.
#[test]
fn a_drag_takes_the_selected_rows() {
    let w = home();
    let row = |id, checked| DownloadRow {
        id,
        checked,
        ..DownloadRow::default()
    };
    w.set_rows(ModelRc::from(Rc::new(VecModel::from(vec![
        row(1, true),
        row(2, true),
        row(3, false),
    ]))));
    w.set_selection_count(2);
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    w.on_row_pressed({
        let log = log.clone();
        move |id, ctrl, _| log.borrow_mut().push(format!("press {id} {ctrl}"))
    });
    w.on_rows_dragged({
        let log = log.clone();
        move || log.borrow_mut().push("drag".into())
    });
    let taken = || std::mem::take(&mut *log.borrow_mut());
    let send = |e| w.window().dispatch_event(e);
    let at = |y: f32| LogicalPosition::new(600.0, y);
    let down = |y| {
        send(WindowEvent::PointerMoved { position: at(y) });
        send(WindowEvent::PointerPressed {
            position: at(y),
            button: PointerEventButton::Left,
        });
    };
    let up = |y| {
        send(WindowEvent::PointerReleased {
            position: at(y),
            button: PointerEventButton::Left,
        });
    };
    let click = |y| {
        down(y);
        up(y);
        taken()
    };
    // The first row's place: rows are 41 px high.
    let first = (34..600)
        .map(|y| y as f32)
        .find(|y| click(*y) == ["press 1 false"])
        .unwrap()
        + 20.0;
    down(first);
    assert!(taken().is_empty());
    send(WindowEvent::PointerMoved {
        position: at(first + 4.0),
    });
    assert!(taken().is_empty());
    send(WindowEvent::PointerMoved {
        position: at(first + 12.0),
    });
    send(WindowEvent::PointerMoved {
        position: at(first + 30.0),
    });
    assert_eq!(taken(), ["drag"]);
    release_pointer(w.window());
    assert!(taken().is_empty());
    // A row that is not selected is selected at once; the window did not, so no drag.
    down(first + 82.0);
    assert_eq!(taken(), ["press 3 false"]);
    send(WindowEvent::PointerMoved {
        position: at(first + 60.0),
    });
    up(first + 60.0);
    assert!(taken().is_empty());
    // Ctrl changes the selection at once.
    send(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    down(first);
    assert_eq!(taken(), ["press 1 true"]);
    up(first);
    send(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
}

/// The grip of a category moves it over the others, one report per place.
#[test]
fn the_grip_reorders_categories() {
    let w = home();
    let moves: Rc<RefCell<Vec<(i32, i32)>>> = Rc::default();
    w.on_category_moved({
        let moves = moves.clone();
        move |from, to| moves.borrow_mut().push((from, to))
    });
    w.set_side_width(300.0);
    let y = middle_of(&w, "cat:2") as f32;
    let send = |e| w.window().dispatch_event(e);
    // The rows end with the side bar; the grip is 4 to 20 px from there.
    let grip = w.get_side_width() - 13.0;
    let position = |y| LogicalPosition::new(grip, y);
    send(WindowEvent::PointerMoved {
        position: position(y),
    });
    send(WindowEvent::PointerPressed {
        position: position(y),
        button: PointerEventButton::Left,
    });
    for step in [y + 10.0, y + 30.0, y + 200.0, y, y - 30.0, y - 300.0] {
        send(WindowEvent::PointerMoved {
            position: position(step),
        });
    }
    send(WindowEvent::PointerReleased {
        position: position(y - 300.0),
        button: PointerEventButton::Left,
    });
    send(WindowEvent::PointerMoved {
        position: position(y + 30.0),
    });
    assert_eq!(*moves.borrow(), [(1, 2), (2, 1), (1, 0)]);
}
