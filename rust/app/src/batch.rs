//! The batch download window (`BaseBatchDownloadComponent`, `DesktopBatchDownloadComponent`):
//! a link with `*`, a range and the wildcard length make up to 1000 links (`WildcardString`);
//! Tamam opens them in the add window (one link) or the multi add window.

use std::cell::RefCell;
use std::rc::Rc;

use slint::ComponentHandle;

use crate::ui::BatchWindow;

/// `MAX_ALLOWED_RANGE`.
const MAX_ALLOWED_RANGE: i64 = 1000;

/// `WildcardLength`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WildcardLength {
    Auto,
    Unspecified,
    Custom(i32),
}

/// `WildcardString`: the link with each `*` replaced by the number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wildcard {
    link: String,
    first: i64,
    last: i64,
    length: WildcardLength,
    minimum: usize,
}

impl Wildcard {
    /// `batch`: `None` while start or end is not a number, negative, or end < start.
    pub fn new(link: &str, start: &str, end: &str, length: WildcardLength) -> Option<Self> {
        let minimum = start.chars().count().max(end.chars().count());
        let first: i32 = start.parse().ok()?;
        let last: i32 = end.parse().ok()?;
        if first < 0 || last < 0 || last < first {
            return None;
        }
        Some(Self {
            link: link.trim().to_string(),
            first: first.into(),
            last: last.into(),
            length,
            minimum,
        })
    }

    fn number(&self, index: i64) -> String {
        let text = index.to_string();
        let width = match self.length {
            WildcardLength::Unspecified => return text,
            WildcardLength::Auto => self.minimum,
            WildcardLength::Custom(v) => usize::try_from(v).unwrap_or(0).max(self.minimum),
        };
        format!("{text:0>width$}")
    }

    pub fn get(&self, index: i64) -> String {
        self.link.replace('*', &self.number(index))
    }

    pub fn first(&self) -> String {
        self.get(self.first)
    }

    pub fn last(&self) -> String {
        self.get(self.last)
    }

    pub fn size(&self) -> i64 {
        self.last - self.first + 1
    }

    pub fn links(&self) -> Vec<String> {
        (self.first..=self.last).map(|i| self.get(i)).collect()
    }
}

/// `BatchDownloadValidationResult`.
#[derive(Debug, PartialEq, Eq)]
pub enum Validation {
    Ok,
    Others,
    MaxRangeExceed,
    UrlInvalid,
}

pub fn validate(batch: Option<&Wildcard>) -> Validation {
    let Some(b) = batch else {
        return Validation::Others;
    };
    let size = b.size();
    if size < 1 {
        Validation::Others
    } else if size > MAX_ALLOWED_RANGE {
        Validation::MaxRangeExceed
    } else if !crate::add::is_valid_url(&b.first()) {
        Validation::UrlInvalid
    } else {
        Validation::Ok
    }
}

struct Batch {
    window: BatchWindow,
    length: RefCell<WildcardLength>,
    /// `customLength`: kept while another choice is picked.
    custom: RefCell<i32>,
}

thread_local! {
    static OPEN: RefCell<Option<Rc<Batch>>> = const { RefCell::new(None) };
}

impl Batch {
    fn current(&self) -> Option<Wildcard> {
        let w = &self.window;
        Wildcard::new(
            &w.get_link(),
            &w.get_range_from(),
            &w.get_range_to(),
            *self.length.borrow(),
        )
    }

    fn refresh(&self) {
        let w = &self.window;
        let batch = self.current();
        let validation = validate(batch.as_ref());
        w.set_first_link(
            batch
                .as_ref()
                .map(Wildcard::first)
                .unwrap_or_default()
                .into(),
        );
        w.set_last_link(
            batch
                .as_ref()
                .map(Wildcard::last)
                .unwrap_or_default()
                .into(),
        );
        w.set_error(
            match validation {
                Validation::UrlInvalid => crate::tr::t("invalid_url").to_string(),
                Validation::MaxRangeExceed => crate::tr::tf(
                    "list_is_too_large_maximum_n_items_allowed",
                    &[("count", &MAX_ALLOWED_RANGE.to_string())],
                ),
                _ => String::new(),
            }
            .into(),
        );
        w.set_can_confirm(validation == Validation::Ok);
        w.set_wildcard(match *self.length.borrow() {
            WildcardLength::Auto => 0,
            WildcardLength::Unspecified => 1,
            WildcardLength::Custom(_) => 2,
        });
    }

    /// `IntTextField` with `1..10`.
    fn set_custom(&self, value: i32) {
        let value = value.clamp(1, 10);
        *self.custom.borrow_mut() = value;
        *self.length.borrow_mut() = WildcardLength::Custom(value);
        self.window.set_custom_length(value.to_string().into());
        self.refresh();
    }
}

/// `openBatchDownloadPage`: one window; a second call brings it to the front.
pub fn open() {
    if let Some(p) = OPEN.with(|o| o.borrow().clone()) {
        p.window.window().set_minimized(false);
        let _ = p.window.show();
        p.window.invoke_focus_link();
        return;
    }
    let Ok(window) = BatchWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    let p = Rc::new(Batch {
        window,
        length: RefCell::new(WildcardLength::Auto),
        custom: RefCell::new(2),
    });
    let w = &p.window;
    w.set_custom_length("2".into());
    // `fillLinkIfUrlIsInClipboard`.
    #[cfg(windows)]
    if let Some(text) = crate::shell::read_text()
        && crate::add::is_valid_url(&text)
    {
        w.set_link(text.trim().into());
    }
    w.on_drag({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                crate::add::drag(w.window());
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
                let maximized = w.window().is_maximized();
                w.window().set_maximized(!maximized);
            }
        }
    });
    w.on_dismiss(close);
    let weak_p = Rc::downgrade(&p);
    w.on_changed_input({
        let p = weak_p.clone();
        move || {
            if let Some(p) = p.upgrade() {
                p.refresh();
            }
        }
    });
    w.on_paste({
        let p = weak_p.clone();
        move || {
            #[cfg(windows)]
            if let (Some(p), Some(text)) = (p.upgrade(), crate::shell::read_text()) {
                p.window.set_link(text.into());
                p.refresh();
            }
        }
    });
    w.on_pick_wildcard({
        let p = weak_p.clone();
        move |i| {
            if let Some(p) = p.upgrade() {
                let custom = *p.custom.borrow();
                *p.length.borrow_mut() = match i {
                    0 => WildcardLength::Auto,
                    1 => WildcardLength::Unspecified,
                    _ => WildcardLength::Custom(custom),
                };
                p.refresh();
            }
        }
    });
    w.on_custom_edited({
        let p = weak_p.clone();
        move |text| {
            if let Some(p) = p.upgrade()
                && let Ok(v) = text.trim().parse::<i32>()
                && (1..=10).contains(&v)
            {
                *p.custom.borrow_mut() = v;
                *p.length.borrow_mut() = WildcardLength::Custom(v);
                p.refresh();
            }
        }
    });
    w.on_custom_step({
        let p = weak_p.clone();
        move |d| {
            if let Some(p) = p.upgrade() {
                let v = *p.custom.borrow() + d;
                p.set_custom(v);
            }
        }
    });
    w.on_custom_done({
        let p = weak_p.clone();
        move || {
            if let Some(p) = p.upgrade() {
                let v = *p.custom.borrow();
                p.set_custom(v);
            }
        }
    });
    w.on_confirm({
        let p = weak_p;
        move || {
            let Some(p) = p.upgrade() else {
                return;
            };
            let Some(batch) = p.current() else {
                return;
            };
            if validate(Some(&batch)) != Validation::Ok {
                return;
            }
            let links = batch.links();
            close();
            crate::add::open_links(links);
        }
    });
    p.refresh();
    if p.window.show().is_ok() {
        crate::add::center(&p.window, 500.0, 420.0);
        p.window.invoke_focus_link();
    }
    OPEN.with(|o| *o.borrow_mut() = Some(p));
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
    fn auto_pads_to_the_longest_typed_number() {
        let b = Wildcard::new(" https://a.com/p-*.png ", "001", "12", WildcardLength::Auto)
            .expect("batch");
        assert_eq!(b.first(), "https://a.com/p-001.png");
        assert_eq!(b.last(), "https://a.com/p-012.png");
        assert_eq!(b.size(), 12);
    }

    #[test]
    fn unspecified_and_custom_lengths() {
        let u = Wildcard::new("h*", "8", "10", WildcardLength::Unspecified).expect("batch");
        assert_eq!(u.links(), ["h8", "h9", "h10"]);
        let c = Wildcard::new("h*", "8", "10", WildcardLength::Custom(4)).expect("batch");
        assert_eq!(c.first(), "h0008");
        // `coerceAtLeast(minimumAllowed)`.
        let c = Wildcard::new("h*", "8", "100", WildcardLength::Custom(1)).expect("batch");
        assert_eq!(c.first(), "h008");
    }

    #[test]
    fn every_star_is_replaced() {
        let b = Wildcard::new("http://x/*/*.jpg", "1", "1", WildcardLength::Auto).expect("b");
        assert_eq!(b.first(), "http://x/1/1.jpg");
    }

    #[test]
    fn bad_ranges_and_validation() {
        assert!(Wildcard::new("h*", "", "3", WildcardLength::Auto).is_none());
        assert!(Wildcard::new("h*", "-1", "3", WildcardLength::Auto).is_none());
        assert!(Wildcard::new("h*", "5", "3", WildcardLength::Auto).is_none());
        assert_eq!(validate(None), Validation::Others);
        let big = Wildcard::new("https://a/*", "0", "1000", WildcardLength::Auto);
        assert_eq!(validate(big.as_ref()), Validation::MaxRangeExceed);
        let max = Wildcard::new("https://a/*", "1", "1000", WildcardLength::Auto);
        assert_eq!(validate(max.as_ref()), Validation::Ok);
        let bad = Wildcard::new("a/*", "1", "2", WildcardLength::Auto);
        assert_eq!(validate(bad.as_ref()), Validation::UrlInvalid);
        // Kotlin's Int size overflows here (no error shown); the size is an i64.
        let all = Wildcard::new("https://a/*", "0", "2147483647", WildcardLength::Auto);
        assert_eq!(validate(all.as_ref()), Validation::MaxRangeExceed);
    }
}
