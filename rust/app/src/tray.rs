//! `SystemTray` (`Ui.kt`, `Tray.kt`): the icon in the notification area while `useSystemTray` is
//! on. A left click opens the home window, a right click the menu, built again at each press so
//! its queues, "Stop All" and the speed limit mode are the current ones.

use std::cell::RefCell;

use tray_icon::menu::{
    CheckMenuItem, Icon as MenuIcon, IconMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem,
    PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::add::Shared;

/// A line of the menu. The titles are plain text (`&` is escaped when the menu is made).
#[derive(Clone, Debug, PartialEq)]
enum Line {
    Separator,
    Item {
        id: String,
        title: String,
        icon: Option<&'static str>,
        enabled: bool,
    },
    Check {
        id: String,
        title: String,
        checked: bool,
    },
    /// Disabled while it has no lines (`SubMenu.isEnabled`).
    Sub {
        title: String,
        icon: Option<&'static str>,
        lines: Vec<Line>,
    },
}

/// What the menu shows of the app.
struct State {
    /// Id, name and whether it runs, in the queue list's order.
    queues: Vec<(i64, String, bool)>,
    can_stop_all: bool,
    /// `useSpeedLimit`.
    speed_mode: String,
}

impl State {
    fn of(shared: &Shared) -> Self {
        State {
            queues: shared
                .queues
                .all()
                .iter()
                .map(|q| {
                    let m = q.model();
                    (m.id, m.name, q.is_active())
                })
                .collect(),
            can_stop_all: crate::ui::can_stop_all(&shared.engine, &shared.queues),
            speed_mode: crate::settings::text_at(&shared.config_dir, "useSpeedLimit"),
        }
    }
}

fn lines(state: &State) -> Vec<Line> {
    let item = |id: &str, key: &'static str, icon, enabled| Line::Item {
        id: id.into(),
        title: crate::tr::t(key).into(),
        icon: Some(icon),
        enabled,
    };
    let queues = |active: bool, prefix: &str| {
        state
            .queues
            .iter()
            .filter(|q| q.2 == active)
            .map(|q| Line::Item {
                id: format!("{prefix}:{}", q.0),
                title: q.1.clone(),
                icon: None,
                enabled: true,
            })
            .collect()
    };
    vec![
        item("show", "show_downloads", "DownSpeed", true),
        Line::Separator,
        item(
            "import-clipboard",
            "import_from_clipboard",
            "Clipboard",
            true,
        ),
        Line::Separator,
        Line::Sub {
            title: crate::tr::t("start_queue").into(),
            icon: Some("QueueStart"),
            lines: queues(false, "queue-start"),
        },
        Line::Sub {
            title: crate::tr::t("stop_queue").into(),
            icon: Some("QueueStop"),
            lines: queues(true, "queue-stop"),
        },
        item("stop-all", "stop_all", "Stop", state.can_stop_all),
        Line::Separator,
        Line::Sub {
            title: crate::tr::t("settings_global_speed_limiter").into(),
            icon: None,
            lines: crate::settings::SPEED_MODES
                .iter()
                .map(|(mode, key)| Line::Check {
                    id: format!("speed:{mode}"),
                    title: crate::tr::t(key).into(),
                    checked: state.speed_mode == *mode,
                })
                .collect(),
        },
        item("settings", "settings", "Settings", true),
        Line::Separator,
        item("exit", "exit", "Exit", true),
    ]
}

/// The Compose icons of the menu and the app icon.
fn svg(name: &str) -> &'static [u8] {
    macro_rules! icons {
        ($($n:literal),*) => {
            match name {
                $($n => include_bytes!(concat!("../ui/icons/", $n, ".svg")),)*
                _ => b"",
            }
        };
    }
    icons!(
        "AppIcon",
        "Clipboard",
        "DownSpeed",
        "Exit",
        "QueueStart",
        "QueueStop",
        "Settings",
        "Stop"
    )
}

/// An icon as straight RGBA of `size` x `size`; `black` keeps only its shape (the menus of
/// Windows are light).
fn pixels(name: &str, size: u32, black: bool) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(svg(name), &usvg::Options::default()).ok()?;
    let mut map = tiny_skia::Pixmap::new(size, size)?;
    let scale = tiny_skia::Transform::from_scale(
        size as f32 / tree.size().width(),
        size as f32 / tree.size().height(),
    );
    resvg::render(&tree, scale, &mut map.as_mut());
    let straight = map.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        if black {
            [0, 0, 0, c.alpha()]
        } else {
            [c.red(), c.green(), c.blue(), c.alpha()]
        }
    });
    Some(straight.collect())
}

/// The small icon size of the system, in pixels (16 at 100 %).
fn icon_size() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
    // SAFETY: no pointers.
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
    u32::try_from(size).unwrap_or(16).clamp(16, 256)
}

fn native(line: &Line, size: u32) -> Result<Box<dyn IsMenuItem>, tray_icon::menu::Error> {
    let text = |title: &str| title.replace('&', "&&");
    let image = |name: Option<&str>| {
        let rgba = pixels(name?, size, true)?;
        MenuIcon::from_rgba(rgba, size, size).ok()
    };
    Ok(match line {
        Line::Separator => Box::new(PredefinedMenuItem::separator()),
        Line::Item {
            id,
            title,
            icon: None,
            enabled,
        } => Box::new(MenuItem::with_id(id, text(title), *enabled, None)),
        Line::Item {
            id,
            title,
            icon,
            enabled,
        } => Box::new(IconMenuItem::with_id(
            id,
            text(title),
            *enabled,
            image(*icon),
            None,
        )),
        Line::Check { id, title, checked } => Box::new(CheckMenuItem::with_id(
            id,
            text(title),
            true,
            *checked,
            None,
        )),
        Line::Sub { title, icon, lines } => {
            let sub = Submenu::new(text(title), !lines.is_empty());
            for line in lines {
                sub.append(native(line, size)?.as_ref())?;
            }
            sub.set_icon(image(*icon));
            Box::new(sub)
        }
    })
}

fn menu(lines: &[Line]) -> Result<Menu, tray_icon::menu::Error> {
    let menu = Menu::new();
    let size = icon_size();
    for line in lines {
        menu.append(native(line, size)?.as_ref())?;
    }
    Ok(menu)
}

thread_local! {
    static TRAY: RefCell<Option<TrayIcon>> = const { RefCell::new(None) };
}

/// Whether the icon is there: the app then stays when its home window closes.
pub fn shown() -> bool {
    TRAY.with(|t| t.borrow().is_some())
}

/// `useSystemTray` at the start and after a change. UI thread.
pub fn apply(shared: &Shared) {
    if !crate::settings::flag_at(&shared.config_dir, "useSystemTray") {
        remove();
        return;
    }
    if shown() {
        return;
    }
    let tray = create(shared);
    if let Err(e) = &tray {
        eprintln!("the tray icon could not be made: {e}");
    }
    TRAY.with(|t| *t.borrow_mut() = tray.ok());
}

/// Takes the icon away before the app ends, or Windows shows it until the pointer meets it.
pub fn remove() {
    TRAY.with(|t| t.borrow_mut().take());
}

fn create(shared: &Shared) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    // Both come on the UI thread, inside the window procedure of the tray or its menu.
    TrayIconEvent::set_event_handler(Some(|e| {
        if let TrayIconEvent::Click {
            button,
            button_state,
            ..
        } = e
        {
            match (button, button_state) {
                (MouseButton::Left, MouseButtonState::Up) => later("show".into()),
                // The menu opens when the button goes up: it is not on screen yet.
                (MouseButton::Right, MouseButtonState::Down) => refresh(),
                _ => {}
            }
        }
    }));
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| later(e.id.0))));
    let size = icon_size();
    let icon = pixels("AppIcon", size, false).ok_or("no app icon")?;
    Ok(TrayIconBuilder::new()
        .with_tooltip(crate::about::DISPLAY_NAME)
        .with_icon(Icon::from_rgba(icon, size, size)?)
        .with_menu(Box::new(menu(&lines(&State::of(shared)))?))
        .with_menu_on_left_click(false)
        .build()?)
}

/// The menu with the current queues and settings.
fn refresh() {
    let Some(shared) = crate::add::shared() else {
        return;
    };
    if let Ok(menu) = menu(&lines(&State::of(&shared))) {
        TRAY.with(|t| {
            if let Some(tray) = t.borrow().as_ref() {
                tray.set_menu(Some(Box::new(menu)));
            }
        });
    }
}

/// Runs an action from the event loop, once the window procedure is done.
fn later(id: String) {
    let _ = slint::invoke_from_event_loop(move || act(&id));
}

fn act(id: &str) {
    match id {
        "show" => crate::ui::open_home(),
        _ => match id.strip_prefix("speed:") {
            Some(mode) => crate::settings::change("useSpeedLimit", mode.into()),
            // The menu bar has the rest under the same ids.
            None => crate::ui::menu_action(id),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            queues: vec![
                (0, "Main".into(), false),
                (1, "A & B".into(), true),
                (2, "Night".into(), false),
            ],
            can_stop_all: true,
            speed_mode: "Enabled".into(),
        }
    }

    fn ids(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| match l {
                Line::Separator => "-".into(),
                Line::Item { id, enabled, .. } if *enabled => id.clone(),
                Line::Item { id, .. } => format!("({id})"),
                Line::Check { id, checked, .. } => {
                    format!("{id}{}", if *checked { "*" } else { "" })
                }
                Line::Sub { lines, .. } => format!("[{}]", ids(lines).join(" ")),
            })
            .collect()
    }

    #[test]
    fn menu_lines_in_the_kotlin_order() {
        assert_eq!(
            ids(&lines(&state())),
            [
                "show",
                "-",
                "import-clipboard",
                "-",
                "[queue-start:0 queue-start:2]",
                "[queue-stop:1]",
                "stop-all",
                "-",
                "[speed:Disabled speed:Enabled* speed:EnabledWhenBessy]",
                "settings",
                "-",
                "exit",
            ]
        );
        let idle = State {
            queues: vec![(0, "Main".into(), false)],
            can_stop_all: false,
            ..state()
        };
        let idle = ids(&lines(&idle));
        assert_eq!(idle[5..7], ["[]", "(stop-all)"]);
    }

    #[test]
    fn native_menu_of_the_lines() {
        let native = menu(&lines(&state())).unwrap();
        let items = native.items();
        assert_eq!(items.len(), 12);
        let stop = items[5].as_submenu().unwrap();
        assert!(stop.is_enabled());
        let queue = &stop.items()[0];
        assert_eq!(queue.as_menuitem().unwrap().text(), "A && B");
        let empty = menu(&[Line::Sub {
            title: "x".into(),
            icon: None,
            lines: Vec::new(),
        }]);
        assert!(!empty.unwrap().items()[0].as_submenu().unwrap().is_enabled());
    }

    #[test]
    fn icons_draw() {
        let mut names = vec!["AppIcon"];
        fn collect(lines: &[Line], names: &mut Vec<&'static str>) {
            for l in lines {
                match l {
                    Line::Item { icon, .. } => names.extend(icon),
                    Line::Sub { icon, lines, .. } => {
                        names.extend(icon);
                        collect(lines, names);
                    }
                    _ => {}
                }
            }
        }
        collect(&lines(&state()), &mut names);
        assert_eq!(names.len(), 8);
        for name in names {
            let rgba = pixels(name, 16, true).expect(name);
            assert_eq!(rgba.len(), 16 * 16 * 4);
            assert!(rgba.chunks(4).any(|p| p[3] > 200), "{name} is empty");
        }
        let app = pixels("AppIcon", 32, false).unwrap();
        assert!(app.chunks(4).any(|p| p[3] == 255 && p[0] != p[2]));
    }
}
