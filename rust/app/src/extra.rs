//! The extra settings of a new download (`HttpNewDownloadInputs.configurableList`): speed
//! limit, file checksum and thread count, with the editing rules of `NumberTextField`. The
//! credentials and the download page live in the add window's `Source`.

/// `SizeFactors` Kilo and Mega of the speed field (`RenderSpeedConfig.allowedFactors`).
pub const UNITS: [(&str, i64); 2] = [("KiB/s", 1024), ("MiB/s", 1024 * 1024)];
/// `FileChecksumAlgorithm.all()`; `default()` is SHA-256.
pub const ALGORITHMS: [&str; 4] = ["MD5", "SHA-1", "SHA-256", "SHA-512"];
const DEFAULT_ALGORITHM: usize = 2;
/// `ThreadCountLimitation.MAX_ALLOWED_THREAD_COUNT`.
const MAX_THREADS: i64 = 256;
/// `DoubleTextField(range = 0.0..1_000.0)` of the speed field.
const MAX_SPEED: f64 = 1000.0;

/// What a number field shows after an edit.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    /// Keep the text as typed.
    Typed,
    /// Show this text instead.
    Text(String),
}

#[derive(Debug, Clone)]
pub struct Extra {
    /// `speedLimit`, bytes per second; 0 is none.
    pub speed_limit: i64,
    /// `currentValue` and `currentUnit` of the speed field.
    speed_number: f64,
    unit: usize,
    speed_wrong: bool,
    /// `fileChecksum`: the algorithm and the value.
    pub checksum: Option<(usize, String)>,
    /// `threadCount`, 0 for the global setting.
    pub threads: i32,
    threads_wrong: bool,
}

impl Default for Extra {
    fn default() -> Self {
        Extra {
            speed_limit: 0,
            speed_number: 0.0,
            unit: 0,
            speed_wrong: false,
            checksum: None,
            threads: 0,
            threads_wrong: false,
        }
    }
}

/// `Double.toString` of a value with at most two decimals (`formatedValue`).
fn double_text(v: f64) -> String {
    format!("{:?}", (v * 100.0).round() / 100.0)
}

impl Extra {
    pub fn speed_on(&self) -> bool {
        self.speed_limit > 0
    }

    pub fn speed_text(&self) -> String {
        double_text(self.speed_number)
    }

    pub fn unit_text(&self) -> &'static str {
        UNITS[self.unit].0
    }

    /// `describe`: Sınırsız, or the speed.
    pub fn speed_describe(&self) -> String {
        if self.speed_limit == 0 {
            crate::tr::t("unlimited").to_string()
        } else {
            crate::ui::human_speed(self.speed_limit)
        }
    }

    /// `setValue` from the field: the bytes of the number in the current unit.
    fn set_speed(&mut self, number: f64) {
        self.speed_number = number;
        self.speed_limit = (number * UNITS[self.unit].1 as f64) as i64;
        if self.speed_limit == 0 {
            self.speed_number = 0.0;
        }
    }

    /// `speedLimit.value = bytes` (per-host settings): the field shows it in MiB/s from 1 MiB/s
    /// up, else in KiB/s (`bytesToSize` with Kilo and Mega), with two decimals.
    pub fn set_speed_limit(&mut self, bytes: i64) {
        self.speed_wrong = false;
        self.unit = usize::from(bytes >= UNITS[1].1);
        self.speed_number = (bytes as f64 / UNITS[self.unit].1 as f64 * 100.0).round() / 100.0;
        self.speed_limit = bytes;
    }

    /// The check box: 256 in the unit the limit had (`defaultSpeed`), or no limit.
    pub fn toggle_speed(&mut self, on: bool) {
        self.speed_wrong = false;
        if on {
            self.unit = 0;
            self.set_speed(256.0);
        } else {
            self.set_speed(0.0);
        }
    }

    /// `NumberTextField.onTextChange`: a blank text waits for the focus to go; a text that is
    /// not a number is dropped; a number out of 0..1000 is pulled in and shown.
    pub fn edit_speed(&mut self, text: &str) -> Shown {
        if text.trim().is_empty() {
            self.speed_wrong = true;
            return Shown::Typed;
        }
        let Ok(v) = text.trim().parse::<f64>() else {
            return Shown::Text(self.speed_text());
        };
        self.speed_wrong = false;
        if (0.0..=MAX_SPEED).contains(&v) {
            self.set_speed(v);
            Shown::Typed
        } else {
            self.set_speed(v.clamp(0.0, MAX_SPEED));
            Shown::Text(self.speed_text())
        }
    }

    /// The marks and the arrow keys: one unit up or down.
    pub fn step_speed(&mut self, d: i32) {
        self.speed_wrong = false;
        self.set_speed((self.speed_number + f64::from(d)).clamp(0.0, MAX_SPEED));
    }

    /// The focus left the field: a blank text becomes 0, else the value is shown again.
    pub fn speed_done(&mut self) {
        if self.speed_wrong {
            self.speed_wrong = false;
            self.set_speed(0.0);
        }
    }

    /// Another unit keeps the number.
    pub fn pick_unit(&mut self, unit: usize) {
        if unit < UNITS.len() {
            self.unit = unit;
            self.set_speed(self.speed_number);
        }
    }

    pub fn toggle_checksum(&mut self, on: bool) {
        self.checksum = on.then(|| (DEFAULT_ALGORITHM, String::new()));
    }

    pub fn algorithm_text(&self) -> &'static str {
        ALGORITHMS[self.checksum.as_ref().map_or(DEFAULT_ALGORITHM, |c| c.0)]
    }

    /// `FileChecksum.toString`: `algorithm:value`.
    pub fn checksum_text(&self) -> Option<String> {
        self.checksum
            .as_ref()
            .map(|(a, v)| format!("{}:{v}", ALGORITHMS[*a]))
    }

    pub fn threads_text(&self) -> String {
        self.threads.to_string()
    }

    pub fn threads_describe(&self) -> String {
        if self.threads == 0 {
            crate::tr::t("use_global_settings").to_string()
        } else {
            crate::tr::tf(
                "download_item_settings_thread_count_describe",
                &[("count", &self.threads.to_string())],
            )
        }
    }

    /// `preferredConnectionCount`: `None` for 0.
    pub fn connections(&self) -> Option<i32> {
        (self.threads >= 1).then_some(self.threads)
    }

    /// `IntTextField.onTextChange`, 0..256.
    pub fn edit_threads(&mut self, text: &str) -> Shown {
        if text.trim().is_empty() {
            self.threads_wrong = true;
            return Shown::Typed;
        }
        let Ok(v) = text.trim().parse::<i64>() else {
            return Shown::Text(self.threads_text());
        };
        self.threads_wrong = false;
        let clamped = v.clamp(0, MAX_THREADS);
        self.threads = clamped as i32;
        if clamped == v {
            Shown::Typed
        } else {
            Shown::Text(self.threads_text())
        }
    }

    pub fn step_threads(&mut self, d: i32) {
        self.threads_wrong = false;
        self.threads = (i64::from(self.threads) + i64::from(d)).clamp(0, MAX_THREADS) as i32;
    }

    pub fn threads_done(&mut self) {
        if self.threads_wrong {
            self.threads_wrong = false;
            self.threads = 0;
        }
    }
}

/// One change in the extra settings window.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Dismiss,
    SpeedToggled(bool),
    SpeedEdited(String),
    SpeedStep(i32),
    SpeedDone,
    Unit(i32),
    ChecksumToggled(bool),
    Algorithm(i32),
    ChecksumEdited(String),
    ThreadsEdited(String),
    ThreadsStep(i32),
    ThreadsDone,
    /// A text field: 0 user name, 1 password, 2 user agent, 3 download page.
    Text(i32, String),
}

impl Extra {
    /// The extra settings of a saved download (the edit window): its speed limit,
    /// `fileChecksum` (`FileChecksum.fromString`: `algorithm:value`, else none; the algorithm found by
    /// name) and
    /// `preferredConnectionCount`.
    pub fn of_item(speed_limit: i64, checksum: Option<&str>, connections: Option<i32>) -> Self {
        let mut e = Extra::default();
        if speed_limit > 0 {
            e.set_speed_limit(speed_limit);
        }
        e.checksum = checksum
            .and_then(|c| c.split_once(':'))
            .filter(|(_, v)| !v.contains(':'))
            .map(|(a, v)| {
                let algorithm = ALGORITHMS
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(a))
                    .unwrap_or(DEFAULT_ALGORITHM);
                (algorithm, v.to_string())
            });
        e.threads = connections.filter(|c| *c >= 1).unwrap_or(0);
        e
    }

    /// A change of a number or check field; `Text` and `Dismiss` are for the window that
    /// opened the settings. Gives what a number field shows after it (`None` shows the value).
    pub fn apply(&mut self, change: &Change) -> Option<Shown> {
        match change {
            Change::SpeedToggled(on) => self.toggle_speed(*on),
            Change::SpeedEdited(t) => return Some(self.edit_speed(t)),
            Change::SpeedStep(n) => self.step_speed(*n),
            Change::SpeedDone => self.speed_done(),
            Change::Unit(i) => self.pick_unit(usize::try_from(*i).unwrap_or(0)),
            Change::ChecksumToggled(on) => self.toggle_checksum(*on),
            Change::Algorithm(i) => {
                if let Some(c) = self.checksum.as_mut() {
                    c.0 = usize::try_from(*i).unwrap_or(0).min(ALGORITHMS.len() - 1);
                }
            }
            Change::ChecksumEdited(t) => {
                if let Some(c) = self.checksum.as_mut() {
                    c.1.clone_from(t);
                }
                return Some(Shown::Typed);
            }
            Change::ThreadsEdited(t) => return Some(self.edit_threads(t)),
            Change::ThreadsStep(n) => self.step_threads(*n),
            Change::ThreadsDone => self.threads_done(),
            Change::Dismiss | Change::Text(..) => {}
        }
        None
    }
}

/// The values into the extra settings window; `texts` are the user name, password, user agent
/// and download page.
pub fn fill(w: &crate::ui::ExtraConfigWindow, e: &Extra, texts: [Option<&str>; 4]) {
    w.set_speed_on(e.speed_on());
    w.set_speed_text(e.speed_text().into());
    w.set_speed_unit(e.unit_text().into());
    w.set_speed_describe(e.speed_describe().into());
    w.set_checksum_on(e.checksum.is_some());
    w.set_algorithm(e.algorithm_text().into());
    w.set_checksum(
        e.checksum
            .as_ref()
            .map(|c| c.1.clone())
            .unwrap_or_default()
            .into(),
    );
    w.set_threads_text(e.threads_text().into());
    w.set_threads_describe(e.threads_describe().into());
    let [user, password, agent, page] =
        texts.map(|t| slint::SharedString::from(t.unwrap_or_default()));
    w.set_username(user);
    w.set_password(password);
    w.set_user_agent(agent);
    w.set_download_page(page);
}

/// Shows the values again after a change; a typed number stays as it is until the focus goes.
pub fn refill(
    w: &crate::ui::ExtraConfigWindow,
    e: &Extra,
    texts: [Option<&str>; 4],
    shown: Option<Shown>,
) {
    let (speed, threads) = (w.get_speed_text(), w.get_threads_text());
    fill(w, e, texts);
    if shown == Some(Shown::Typed) {
        w.set_speed_text(speed);
        w.set_threads_text(threads);
    }
}

/// Every callback of the window as a `Change`.
pub fn wire(w: &crate::ui::ExtraConfigWindow, on: impl Fn(Change) + 'static) {
    let on = std::rc::Rc::new(on);
    let send = |change: Change| {
        let on = on.clone();
        move || on(change.clone())
    };
    w.on_dismiss(send(Change::Dismiss));
    w.on_speed_done(send(Change::SpeedDone));
    w.on_threads_done(send(Change::ThreadsDone));
    let to = |f: fn(i32) -> Change| {
        let on = on.clone();
        move |n| on(f(n))
    };
    w.on_speed_step(to(Change::SpeedStep));
    w.on_unit_picked(to(Change::Unit));
    w.on_algorithm_picked(to(Change::Algorithm));
    w.on_threads_step(to(Change::ThreadsStep));
    let flag = |f: fn(bool) -> Change| {
        let on = on.clone();
        move |v| on(f(v))
    };
    w.on_speed_toggled(flag(Change::SpeedToggled));
    w.on_checksum_toggled(flag(Change::ChecksumToggled));
    let text = |f: fn(String) -> Change| {
        let on = on.clone();
        move |t: slint::SharedString| on(f(t.to_string()))
    };
    w.on_speed_edited(text(Change::SpeedEdited));
    w.on_checksum_edited(text(Change::ChecksumEdited));
    w.on_threads_edited(text(Change::ThreadsEdited));
    let on_text = on.clone();
    w.on_text_edited(move |i, t| on_text(Change::Text(i, t.to_string())));
    w.on_drag({
        use slint::ComponentHandle;
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                crate::add::drag(w.window());
            }
        }
    });
}

/// `BaseOptionDialog` closes the window when it loses the focus: `timer` checks it.
pub fn close_on_blur(
    timer: &slint::Timer,
    w: &crate::ui::ExtraConfigWindow,
    on_blur: impl Fn() + 'static,
) {
    use slint::ComponentHandle;
    let weak = w.as_weak();
    let seen = std::cell::Cell::new(false);
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(150),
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
                on_blur();
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed() {
        let mut e = Extra::default();
        assert_eq!(e.speed_describe(), "Sınırsız");
        e.toggle_speed(true);
        assert_eq!(
            (e.speed_limit, e.speed_text(), e.unit_text()),
            (262_144, "256.0".into(), "KiB/s")
        );
        assert_eq!(e.speed_describe(), "256 KiB/s");
        assert_eq!(e.edit_speed("1.5"), Shown::Typed);
        assert_eq!(e.speed_limit, 1536);
        assert_eq!(e.edit_speed("x"), Shown::Text("1.5".into()));
        assert_eq!(e.edit_speed("5000"), Shown::Text("1000.0".into()));
        e.pick_unit(1);
        assert_eq!(e.speed_limit, 1000 * 1024 * 1024);
        e.step_speed(1);
        assert_eq!(e.speed_text(), "1000.0");
        assert_eq!(e.edit_speed(""), Shown::Typed);
        e.speed_done();
        assert!(!e.speed_on());
        e.set_speed_limit(1_572_864);
        assert_eq!((e.speed_text(), e.unit_text()), ("1.5".into(), "MiB/s"));
        e.set_speed_limit(1500);
        assert_eq!(
            (e.speed_limit, e.speed_text(), e.unit_text()),
            (1500, "1.46".into(), "KiB/s")
        );
    }

    /// The scroll bar at the end of the window moves the rows under the pointer.
    #[test]
    fn the_scroll_bar_moves_the_rows() {
        use crate::table::pointer::{click, drag};
        use slint::ComponentHandle;
        i_slint_backend_testing::init_no_event_loop();
        let window = crate::ui::ExtraConfigWindow::new().unwrap();
        fill(&window, &Extra::default(), [None; 4]);
        let clicks = std::rc::Rc::new(std::cell::Cell::new(0));
        window.on_speed_toggled({
            let clicks = clicks.clone();
            move |_| clicks.set(clicks.get() + 1)
        });
        window.show().unwrap();
        let w = window.window();
        w.set_size(slint::LogicalSize::new(350.0, 250.0));
        // The check box of the first row ends 32 px before the window does.
        let first = |n: i32| {
            for y in (40..80).step_by(8) {
                click(w, 309.0, y as f32);
            }
            assert_eq!(clicks.get() > 0, n > 0);
            clicks.set(0);
        };
        first(1);
        drag(w, (347.0, 45.0), (347.0, 400.0));
        first(0);
        drag(w, (347.0, 240.0), (347.0, 0.0));
        first(1);
    }

    #[test]
    fn of_item() {
        let e = Extra::of_item(1_572_864, Some("sha-1:ab"), Some(3));
        assert_eq!((e.speed_text(), e.unit_text()), ("1.5".into(), "MiB/s"));
        assert_eq!(e.checksum_text().as_deref(), Some("SHA-1:ab"));
        assert_eq!(Extra::of_item(0, Some("a:b:c"), None).checksum, None);
        assert_eq!(e.connections(), Some(3));
        let e = Extra::of_item(0, Some("crc:1"), Some(0));
        assert_eq!(e.checksum_text().as_deref(), Some("SHA-256:1"));
        assert_eq!((e.speed_on(), e.connections()), (false, None));
        let mut e = Extra::default();
        assert_eq!(
            e.apply(&Change::ThreadsEdited("9".into())),
            Some(Shown::Typed)
        );
        assert_eq!(e.apply(&Change::ChecksumToggled(true)), None);
        assert_eq!(e.apply(&Change::Algorithm(9)), None);
        assert_eq!((e.threads, e.algorithm_text()), (9, "SHA-512"));
    }

    #[test]
    fn threads_and_checksum() {
        let mut e = Extra::default();
        assert_eq!(e.threads_describe(), "Genel Ayarları Kullan");
        assert_eq!(e.connections(), None);
        assert_eq!(e.edit_threads("4"), Shown::Typed);
        assert_eq!(e.connections(), Some(4));
        assert_eq!(
            e.threads_describe(),
            "Bu indirme için 4 bağlantı kanalı kullanılacak"
        );
        assert_eq!(e.edit_threads("999"), Shown::Text("256".into()));
        e.step_threads(-300);
        assert_eq!(e.threads, 0);
        e.toggle_checksum(true);
        assert_eq!(e.algorithm_text(), "SHA-256");
        e.checksum.as_mut().unwrap().1 = "ab".into();
        assert_eq!(e.checksum_text().as_deref(), Some("SHA-256:ab"));
        e.toggle_checksum(false);
        assert_eq!(e.checksum_text(), None);
    }
}
