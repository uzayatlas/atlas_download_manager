//! Every Slint window, left to right and right to left: built, shown and laid out at two sizes
//! with Slint's testing backend, so a layout that depends on itself fails here instead of in
//! front of the user. Reading the elements needs the Slint debug info: run it as
//! `SLINT_EMIT_DEBUG_INFO=1 CARGO_TARGET_DIR=target/uitest cargo test --release every_window`
//! (a target folder of its own, or the release build is compiled again each time).

use slint::ComponentHandle;

use crate::ui::*;

fn draw<C: ComponentHandle + i_slint_backend_testing::ElementRoot>(c: &C, rtl: bool)
where
    for<'a> T<'a>: slint::Global<'a, C>,
{
    c.global::<T>().set_rtl(rtl);
    c.show().expect("show");
    for size in [(900, 600), (420, 300)] {
        c.window()
            .set_size(slint::LogicalSize::new(size.0 as f32, size.1 as f32));
        // Reading every element's place lays the whole window out.
        let elements = i_slint_backend_testing::ElementQuery::from_root(c)
            .match_descendants()
            .find_all();
        for e in &elements {
            let _ = (e.size(), e.absolute_position());
        }
        if option_env!("SLINT_EMIT_DEBUG_INFO").is_some() {
            assert!(
                !elements.is_empty(),
                "no elements: the debug info is missing"
            );
        }
    }
    c.hide().expect("hide");
}

macro_rules! windows {
    ($($w:ident),* $(,)?) => {
        #[test]
        fn every_window_lays_out_both_ways() {
            i_slint_backend_testing::init_no_event_loop();
            for rtl in [false, true] {
                $(
                    let w = $w::new().expect(stringify!($w));
                    draw(&w, rtl);
                )*
            }
        }
    };
}

windows!(
    AboutWindow,
    AddDownloadWindow,
    AddMultiWindow,
    BatchWindow,
    CategoryWindow,
    ChecksumWindow,
    CompletedWindow,
    EditDownloadWindow,
    EnterUrlWindow,
    ErrorWindow,
    ExtraConfigWindow,
    LibrariesWindow,
    LocationWindow,
    MainWindow,
    MessageWindow,
    SetupWindow,
    NewQueueWindow,
    PerHostWindow,
    PowerWindow,
    ProgressWindow,
    QrWindow,
    QueuesWindow,
    SettingsWindow,
    SolutionsWindow,
    TranslatorsWindow,
    UpdateWindow,
);

/// `ThemeManager.currentThemeColor`: the chosen theme, "system" by the system's mode (dark when
/// the testing backend does not know it) and the dark default for an unknown id.
#[test]
fn theme_setting_picks_the_kotlin_palette() {
    i_slint_backend_testing::init_no_event_loop();
    let w = AboutWindow::new().expect("AboutWindow");
    let t = w.global::<Theme>();
    let background = |chosen: &str, dark: &str, light: &str| {
        t.set_chosen(chosen.into());
        t.set_dark_id(dark.into());
        t.set_light_id(light.into());
        let c = t.get_background();
        format!("#{:02X}{:02X}{:02X}", c.red(), c.green(), c.blue())
    };
    assert_eq!(background("glass", "dark", "light"), "#05070C");
    assert_eq!(background("dark", "dark", "light"), "#1E1F22");
    assert_eq!(background("light", "dark", "light"), "#FFFFFF");
    assert_eq!(background("obsidian", "dark", "light"), "#16161E");
    assert_eq!(background("deep_ocean", "dark", "light"), "#17212B");
    assert_eq!(background("twilight", "dark", "light"), "#13111C");
    assert_eq!(background("black", "dark", "light"), "#000000");
    assert_eq!(background("light_gray", "dark", "light"), "#F0F0F0");
    assert_eq!(background("no-such-theme", "dark", "light"), "#1E1F22");
    assert_eq!(background("system", "black", "light_gray"), "#000000");
    assert!(t.get_is_light() == false);
    background("light_gray", "dark", "light");
    assert!(t.get_is_light());
    let b = t.get_border();
    assert_eq!(
        (b.red(), b.green(), b.blue(), b.alpha()),
        (0x23, 0x23, 0x23, 20)
    );
}

/// `animatedColors`: a new theme fades in over 500 ms, the colors made of it too; a window that
/// opens starts with its colors.
#[test]
fn a_new_theme_fades_in() {
    use i_slint_backend_testing::mock_elapsed_time;
    use std::time::Duration;
    i_slint_backend_testing::init_no_event_loop();
    let w = MessageWindow::new().expect("MessageWindow");
    translate(&w);
    w.show().expect("show");
    let t = w.global::<Theme>();
    let red = || (t.get_background().red(), t.get_border().red());
    t.set_chosen("light".into());
    assert_eq!(red(), (0xFF, 0x23));
    t.set_chosen("dark".into());
    assert_eq!(red(), (0x1E, 0xD6));
    mock_elapsed_time(Duration::from_millis(1001));
    t.set_chosen("light".into());
    // The next turn of the event loop starts it.
    assert_eq!(red(), (0x1E, 0xD6));
    mock_elapsed_time(Duration::from_millis(1));
    assert_eq!(red(), (0x1E, 0xD6));
    assert!(t.get_fading());
    mock_elapsed_time(Duration::from_millis(200));
    let (background, border) = red();
    // `FastOutSlowInEasing` is at 0.61 after 40 % of the time.
    assert!(background.abs_diff(0x1E + 138) <= 4, "{background}");
    assert!(border.abs_diff(0xD6 - 110) <= 4, "{border}");
    // Another theme in between goes on from the colors shown.
    t.set_chosen("black".into());
    mock_elapsed_time(Duration::from_millis(0));
    assert!(t.get_background().red().abs_diff(background) <= 1);
    mock_elapsed_time(Duration::from_millis(501));
    assert_eq!(red(), (0x00, 0xEF));
    mock_elapsed_time(Duration::from_millis(1));
    assert!(!t.get_fading());
}

/// `showIconLabels`: the eight toolbar buttons with their titles, then icons alone (42 px) with
/// the titles as tooltips.
#[test]
fn toolbar_without_icon_labels() {
    i_slint_backend_testing::init_no_event_loop();
    let w = MainWindow::new().expect("MainWindow");
    w.show().expect("show");
    w.window().set_size(slint::LogicalSize::new(1200.0, 700.0));
    // The query meets a button once per element of its tree: one width per place.
    let widths = |w: &MainWindow| -> Vec<f32> {
        let mut found: Vec<(i32, f32)> = i_slint_backend_testing::ElementQuery::from_root(w)
            .match_descendants()
            .match_type_name("ToolButton")
            .find_all()
            .iter()
            .map(|e| (e.absolute_position().x as i32, e.size().width))
            .collect();
        found.sort_by_key(|f| f.0);
        found.dedup_by_key(|f| f.0);
        found.into_iter().map(|f| f.1).collect()
    };
    let labelled = widths(&w);
    if option_env!("SLINT_EMIT_DEBUG_INFO").is_none() {
        return;
    }
    assert_eq!(labelled.len(), 8);
    assert!(labelled.iter().all(|&x| x >= 52.0), "{labelled:?}");
    w.set_show_icon_labels(false);
    assert_eq!(widths(&w), vec![42.0; 8]);
    w.hide().expect("hide");
}

/// `NotificationArea`: 310 px with 24 px around it at the bottom end of the home window (the
/// left in right to left languages), 12 px above and under each card, a card as high as its
/// wrapped text.
#[test]
fn notifications_sit_at_the_bottom_end() {
    i_slint_backend_testing::init_no_event_loop();
    let w = MainWindow::new().expect("MainWindow");
    w.show().expect("show");
    w.window().set_size(slint::LogicalSize::new(1000.0, 700.0));
    // x, y, width and height of each card, top first.
    let cards = |w: &MainWindow| -> Vec<(f32, f32, f32, f32)> {
        let mut found: Vec<_> = i_slint_backend_testing::ElementQuery::from_root(w)
            .match_descendants()
            .match_type_name("NotificationCard")
            .find_all()
            .iter()
            .map(|e| {
                let (p, s) = (e.absolute_position(), e.size());
                (p.x, p.y, s.width, s.height)
            })
            .collect();
        found.sort_by(|a, b| a.1.total_cmp(&b.1));
        found.dedup();
        found
    };
    assert!(cards(&w).is_empty());
    let row = |title: &str, description: String, kind| NotificationRow {
        title: title.into(),
        description: description.into(),
        kind,
        ..Default::default()
    };
    use i_slint_backend_testing::mock_elapsed_time;
    use slint::Model;
    use std::time::Duration;
    let list = std::rc::Rc::new(slint::VecModel::from(vec![
        row("a.bin", "Finished".into(), 1),
        row("b.bin", "no space left on the disk ".repeat(8), 2),
    ]));
    w.set_notifications(slint::ModelRc::from(list.clone()));
    // They fade in while their places open.
    cards(&w);
    mock_elapsed_time(Duration::from_millis(150));
    let opening = cards(&w);
    mock_elapsed_time(Duration::from_millis(151));
    let shown = cards(&w);
    if option_env!("SLINT_EMIT_DEBUG_INFO").is_none() {
        return;
    }
    let near = |a: f32, b: f32| (a - b).abs() < 1.0;
    let [first, last] = shown[..] else {
        panic!("two cards: {shown:?}");
    };
    for card in [first, last] {
        assert!(near(card.0, 1000.0 - 24.0 - 262.0), "{shown:?}");
        assert!(near(card.2, 262.0), "{shown:?}");
    }
    assert!(near(last.1 + last.3, 700.0 - 24.0 - 12.0), "{shown:?}");
    assert!(near(first.1 + first.3 + 24.0, last.1), "{shown:?}");
    assert!(last.3 > first.3 + 20.0, "{shown:?}");
    assert!(opening[1].1 > last.1 + 10.0, "{opening:?} {shown:?}");
    // The second one goes: the first slides down to its place.
    let mut gone = list.row_data(1).unwrap();
    gone.leaving = true;
    list.set_row_data(1, gone);
    let top = |w: &MainWindow| cards(w)[0].1;
    assert!(near(top(&w), first.1));
    mock_elapsed_time(Duration::from_millis(150));
    let sliding = top(&w);
    assert!(sliding > first.1 + 10.0, "{sliding} {shown:?}");
    mock_elapsed_time(Duration::from_millis(151));
    list.remove(1);
    let rest = cards(&w);
    assert!(near(rest[0].1 + rest[0].3, 700.0 - 24.0 - 12.0), "{rest:?}");
    w.global::<T>().set_rtl(true);
    assert!(cards(&w).iter().all(|c| near(c.0, 24.0)));
    w.hide().expect("hide");
}

/// `SoundConfigurableRenderer`: a sound row's buttons at the end of its field, clear (only with
/// a file), play and pick from left to right, in the same order from the right in right to left
/// languages; each tells its setting and what it does.
#[test]
fn sound_row_buttons() {
    use std::cell::RefCell;
    use std::rc::Rc;

    i_slint_backend_testing::init_no_event_loop();
    let w = SettingsWindow::new().expect("SettingsWindow");
    let calls = Rc::new(RefCell::new(Vec::<String>::new()));
    w.on_sound({
        let calls = calls.clone();
        move |key, action| calls.borrow_mut().push(format!("{key} {action}"))
    });
    w.show().expect("show");
    w.window().set_size(slint::LogicalSize::new(900.0, 600.0));
    let set = |file: &str| {
        let row = SettingRow {
            key: "errorNotificationSound".into(),
            kind: 8,
            title: "Error".into(),
            enabled: true,
            text: file.into(),
            ..Default::default()
        };
        w.set_groups(slint::ModelRc::new(slint::VecModel::from(vec![
            SettingGroup {
                show_nested: true,
                rows: slint::ModelRc::new(slint::VecModel::from(vec![row])),
                ..Default::default()
            },
        ])));
    };
    // Presses every button of the row, from left to right.
    let press_all = || -> Vec<String> {
        let mut buttons: Vec<_> = i_slint_backend_testing::ElementQuery::from_root(&w)
            .match_descendants()
            .match_type_name("SmallField")
            .match_descendants()
            .match_inherits("TouchArea")
            .find_all();
        buttons.sort_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x));
        buttons.dedup_by_key(|b| b.absolute_position().x as i32);
        for b in &buttons {
            assert_eq!(b.size().width, 32.0);
            b.mock_single_click(slint::platform::PointerEventButton::Left);
        }
        calls.borrow_mut().drain(..).collect()
    };
    let key = |actions: &[&str]| -> Vec<String> {
        actions
            .iter()
            .map(|a| format!("errorNotificationSound {a}"))
            .collect()
    };
    set("");
    let without_file = press_all();
    if option_env!("SLINT_EMIT_DEBUG_INFO").is_none() {
        return;
    }
    assert_eq!(without_file, key(&["play", "pick"]));
    set("C:\\sounds\\error.wav");
    assert_eq!(press_all(), key(&["clear", "play", "pick"]));
    w.global::<T>().set_rtl(true);
    assert_eq!(press_all(), key(&["pick", "play", "clear"]));
    w.hide().expect("hide");
}

/// `MyTextField`'s `end` content: the icons of a field and the marks of a number field at its
/// end, the right side, or the left one in right to left languages.
#[test]
fn field_icons_sit_at_the_end() {
    i_slint_backend_testing::init_no_event_loop();
    // Whether the middle of each `inner` element is in the right half of its `field`.
    fn sides<C: i_slint_backend_testing::ElementRoot>(
        c: &C,
        field: &str,
        inner: &str,
    ) -> Vec<bool> {
        let fields = i_slint_backend_testing::ElementQuery::from_root(c)
            .match_descendants()
            .match_inherits(field)
            .find_all();
        let mut found = Vec::new();
        for f in fields {
            let middle = f.absolute_position().x + f.size().width / 2.0;
            for e in f
                .query_descendants()
                .match_inherits(inner)
                .find_all()
                .iter()
                .filter(|e| e.size().width > 0.0 && e.size().width <= 32.0)
            {
                found.push(e.absolute_position().x + e.size().width / 2.0 > middle);
            }
        }
        found
    }
    let add = AddDownloadWindow::new().expect("AddDownloadWindow");
    let settings = SettingsWindow::new().expect("SettingsWindow");
    let rows = [1, 4, 8].map(|kind| SettingRow {
        kind,
        enabled: true,
        text: "1".into(),
        ..Default::default()
    });
    settings.set_groups(slint::ModelRc::new(slint::VecModel::from(vec![
        SettingGroup {
            show_nested: true,
            rows: slint::ModelRc::new(slint::VecModel::from(rows.to_vec())),
            ..Default::default()
        },
    ])));
    add.show().expect("show");
    settings.show().expect("show");
    let size = slint::LogicalSize::new(900.0, 600.0);
    add.window().set_size(size);
    settings.window().set_size(size);
    for rtl in [false, true] {
        add.global::<T>().set_rtl(rtl);
        settings.global::<T>().set_rtl(rtl);
        let icons = sides(&add, "Field", "FieldIcon");
        let marks = sides(&settings, "SmallField", "Icon");
        if option_env!("SLINT_EMIT_DEBUG_INFO").is_none() {
            return;
        }
        assert!(!icons.is_empty());
        // Two marks, one folder, clear with play and pick.
        assert!(marks.len() >= 6, "{marks:?}");
        assert!(
            icons.iter().chain(&marks).all(|&right| right != rtl),
            "rtl {rtl}: {icons:?} {marks:?}"
        );
    }
    add.hide().expect("hide");
    settings.hide().expect("hide");
}

/// A dragged item of a queue: `item-dragged` once per new place, a click when it was no drag.
#[test]
fn queue_items_are_dragged_to_a_place() {
    use slint::LogicalPosition;
    use slint::platform::{PointerEventButton, WindowEvent};
    use std::{cell::RefCell, rc::Rc};
    i_slint_backend_testing::init_no_event_loop();
    let w = QueuesWindow::new().expect("QueuesWindow");
    let items: Vec<QueueItemLine> = (0..4)
        .map(|id| QueueItemLine {
            id,
            name: format!("{id}.bin").into(),
            ..Default::default()
        })
        .collect();
    w.set_items(slint::ModelRc::new(slint::VecModel::from(items)));
    w.set_page(1);
    w.show().expect("show");
    w.window().set_size(slint::LogicalSize::new(800.0, 600.0));
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    w.on_item_pressed({
        let log = log.clone();
        move |id, _, _| log.borrow_mut().push(format!("click {id}"))
    });
    w.on_item_dragged({
        let log = log.clone();
        move |from, to| {
            log.borrow_mut().push(format!("{from} to {to}"));
            to
        }
    });
    let taken = || std::mem::take(&mut *log.borrow_mut());
    let position = |y: f32| LogicalPosition::new(500.0, y);
    let button = PointerEventButton::Left;
    let send = |e| w.window().dispatch_event(e);
    let click = |y| {
        send(WindowEvent::PointerMoved {
            position: position(y),
        });
        send(WindowEvent::PointerPressed {
            position: position(y),
            button,
        });
        send(WindowEvent::PointerReleased {
            position: position(y),
            button,
        });
        taken()
    };
    let tops: Vec<f32> = ["click 1", "click 2"]
        .iter()
        .map(|c| {
            (33..500)
                .map(|y| y as f32)
                .find(|y| click(*y) == [*c])
                .expect(c)
        })
        .collect();
    let step = tops[1] - tops[0];
    let y = tops[0] + 10.0;
    send(WindowEvent::PointerMoved {
        position: position(y),
    });
    send(WindowEvent::PointerPressed {
        position: position(y),
        button,
    });
    for to in [
        y + 5.0,
        y + step,
        y + step + 2.0,
        y + 9.0 * step,
        y,
        y - 9.0 * step,
    ] {
        send(WindowEvent::PointerMoved {
            position: position(to),
        });
    }
    send(WindowEvent::PointerReleased {
        position: position(y),
        button,
    });
    assert_eq!(taken(), ["1 to 2", "2 to 3", "3 to 1", "1 to 0"]);
    assert_eq!(click(y), ["click 1"]);
}

/// `RenderPartInfo` with its `Handle`: the parts grow with the window's lower edge, and hide
/// when nothing of them is left; their columns resize.
#[test]
fn the_parts_of_a_download_resize() {
    use crate::table::pointer::drag;
    use slint::Model;
    use std::cell::RefCell;
    use std::rc::Rc;
    i_slint_backend_testing::init_no_event_loop();
    let w = ProgressWindow::new().expect("ProgressWindow");
    let table = crate::table::TableState::new(crate::table::PARTS, None);
    crate::table::attach(&w, &Rc::new(RefCell::new(table)), || {});
    w.set_show_parts(true);
    let shown = Rc::new(RefCell::new(Vec::new()));
    w.on_parts_toggled({
        let shown = shown.clone();
        move |on| shown.borrow_mut().push(on)
    });
    w.show().expect("show");
    w.window().set_size(slint::LogicalSize::new(450.0, 440.0));
    let width = || {
        let cells = w.global::<Columns>().get_cells();
        cells.row_data(1).unwrap().width
    };
    assert_eq!(width(), 100.0);
    for y in 290..330 {
        drag(w.window(), (138.0, y as f32), (168.0, y as f32));
        if width() != 100.0 {
            break;
        }
    }
    assert_eq!(width(), 130.0);

    drag(w.window(), (200.0, 436.0), (200.0, 486.0));
    w.window().set_size(slint::LogicalSize::new(450.0, 490.0));
    // The handle is at the new edge, not at the old one.
    drag(w.window(), (200.0, 436.0), (200.0, 100.0));
    assert!(shown.borrow().is_empty());
    drag(w.window(), (200.0, 486.0), (200.0, 100.0));
    assert_eq!(*shown.borrow(), [false]);
}

/// `Handle` of `SettingsPage`: the side bar is 150 to 300 px wide.
#[test]
fn the_side_bar_of_the_settings_resizes() {
    use crate::table::pointer::{click, drag};
    i_slint_backend_testing::init_no_event_loop();
    for rtl in [false, true] {
        let w = SettingsWindow::new().expect("SettingsWindow");
        w.global::<T>().set_rtl(rtl);
        let page = |title: &str| SideItem {
            title: title.into(),
            ..Default::default()
        };
        w.set_pages(slint::ModelRc::new(slint::VecModel::from(vec![
            page("a"),
            page("b"),
        ])));
        w.show().expect("show");
        w.window().set_size(slint::LogicalSize::new(800.0, 400.0));
        let at = |x: f32| if rtl { 800.0 - x } else { x };
        // Which page a click beside the side bar's first width picks.
        let picked = || {
            w.set_page(0);
            for y in 45..110 {
                click(w.window(), at(280.0), y as f32);
            }
            w.get_page()
        };
        assert_eq!(picked(), 0);
        drag(w.window(), (at(252.0), 200.0), (at(400.0), 200.0));
        assert_eq!(picked(), 1, "rtl {rtl}");
        // Back past the narrowest: the handle stops at 150 px.
        drag(w.window(), (at(302.0), 200.0), (at(20.0), 200.0));
        assert_eq!(picked(), 0);
        drag(w.window(), (at(152.0), 200.0), (at(299.0), 200.0));
        assert_eq!(picked(), 1, "rtl {rtl}");
    }
}

/// Escape closes the open menu of the home window and only then clears the selection.
#[test]
fn escape_closes_an_open_menu_first() {
    use std::{cell::Cell, rc::Rc};
    i_slint_backend_testing::init_no_event_loop();
    let w = MainWindow::new().unwrap();
    let cleared = Rc::new(Cell::new(0));
    w.on_shortcut({
        let cleared = cleared.clone();
        move |key| {
            assert_eq!(key, "escape");
            cleared.set(cleared.get() + 1);
        }
    });
    w.show().expect("show");
    let escape = || {
        let text: slint::SharedString = slint::platform::Key::Escape.into();
        let window = w.window();
        window.dispatch_event(slint::platform::WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(slint::platform::WindowEvent::KeyReleased { text });
    };
    w.set_open_menu(0);
    escape();
    assert_eq!((w.get_open_menu(), cleared.get()), (-1, 0));
    w.set_ctx_open(true);
    escape();
    assert_eq!((w.get_ctx_open(), cleared.get()), (false, 0));
    w.global::<Columns>().set_menu_open(true);
    escape();
    assert_eq!(
        (w.global::<Columns>().get_menu_open(), cleared.get()),
        (false, 0)
    );
    escape();
    assert_eq!(cleared.get(), 1);
}
