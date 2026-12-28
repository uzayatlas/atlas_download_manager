//! The credit windows of the about window: the translators (`TranslatorsWindow`, from the
//! Kotlin resource `credits/translators.json`) and the open source libraries
//! (`ShowOpenSourceLibraries`). Kotlin lists the libraries of its Gradle build
//! (`aboutlibraries.json`); the Rust app lists the crates it links,
//! `credits/libraries.json`, written by `ui/tools/rust-libraries.mjs`.

use std::cell::RefCell;
use std::rc::Rc;

use serde::Deserialize;
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::sort::{Sort, utf16_cmp};
use crate::table::TableState;
use crate::ui::{
    LanguageLine, LibrariesWindow, LibraryLine, LinkPart, Translator, TranslatorsWindow,
};

const TRANSLATORS: &str = include_str!("../credits/translators.json");
const LIBRARIES: &str = include_str!("../credits/libraries.json");

#[derive(Deserialize, Clone)]
struct TranslatorEntry {
    name: String,
    link: Option<String>,
}

#[derive(Deserialize, Clone)]
struct Library {
    name: String,
    version: String,
    description: String,
    authors: Vec<String>,
    license: String,
    repository: String,
    homepage: String,
}

impl Library {
    /// The licenses of the SPDX expression (`MIT OR Apache-2.0`), as `Library.licenses`.
    fn licenses(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for part in self
            .license
            .split(|c: char| c == '/' || c == '(' || c == ')' || c.is_whitespace())
            .filter(|p| !p.is_empty() && !matches!(*p, "OR" | "AND" | "WITH"))
        {
            if !names.iter().any(|n| n == part) {
                names.push(part.to_string());
            }
        }
        names
    }

    fn id(&self) -> String {
        format!("crates.io/crates/{}", self.name)
    }
}

/// `LanguageNameProvider.getName` for the locales of `translators.json`: the name with the
/// country (`pt_BR`) first, then the language alone.
fn language_name(locale: &str) -> (&'static str, &'static str) {
    const NAMES: &[(&str, &str, &str)] = &[
        ("ar", "العربية", "Arabic"),
        ("bn", "বাংলা", "Bengali"),
        ("bqi", "لۊری بختیاری", "Luri Bakhtiari"),
        ("ckb", "کوردیی سۆرانی", "Kurdish (Sorani)"),
        ("cs", "Čeština", "Czech"),
        ("de", "Deutsch", "German"),
        ("en", "English", "English"),
        ("es", "Español", "Spanish"),
        ("fa", "فارسی", "Persian"),
        ("fi", "Suomi", "Finnish"),
        ("fr", "Français", "French"),
        ("hu", "Magyar", "Hungarian"),
        ("id", "Bahasa Indonesia", "Indonesian"),
        ("it", "Italiano", "Italian"),
        ("ja", "日本語", "Japanese"),
        ("ka", "ქართული", "Georgian"),
        ("ko", "한국어", "Korean"),
        ("lt", "Lietuvių", "Lithuanian"),
        ("pl", "Polski", "Polish"),
        ("pt", "Português", "Portuguese"),
        ("pt_BR", "Português do Brasil", "Brazilian Portuguese"),
        ("ru", "Русский", "Russian"),
        ("sq", "Shqip", "Albanian"),
        ("th", "ไทย", "Thai"),
        ("tr", "Türkçe", "Turkish"),
        ("uk", "Українська", "Ukrainian"),
        ("vi", "Tiếng Việt", "Vietnamese"),
        ("zh", "中文", "Chinese"),
        ("zh_CN", "简体中文", "Simplified Chinese"),
        ("zh_TW", "正體中文", "Traditional Chinese"),
    ];
    let find = |key: &str| {
        NAMES
            .iter()
            .find(|(k, _, _)| *k == key)
            .map(|(_, n, e)| (*n, *e))
    };
    let mut parts = locale.split('-');
    let language = parts.next().unwrap_or(locale);
    parts
        .next()
        .and_then(|country| find(&format!("{language}_{country}")))
        .or_else(|| find(language))
        .unwrap_or(("", ""))
}

/// `Sort.sorted`: a stable sort by the text `key` gives for the sorted cell; no sort leaves the
/// order of the file.
fn sort_by<T>(list: &mut [T], sort: Option<&Sort>, key: impl Fn(&str, &T) -> String) {
    if let Some(sort) = sort {
        list.sort_by(|a, b| {
            let order = utf16_cmp(&key(&sort.cell, a), &key(&sort.cell, b));
            if sort.descending {
                order.reverse()
            } else {
                order
            }
        });
    }
}

/// `LibraryCells`: the name, the first author, the first license. (Kotlin's author column
/// compares the first license.)
fn library_key(cell: &str, library: &Library) -> String {
    match cell {
        "Name" => library.name.clone(),
        "Author" => library.authors.first().cloned().unwrap_or_default(),
        _ => library.licenses().into_iter().next().unwrap_or_default(),
    }
}

thread_local! {
    static TRANSLATORS_OPEN: RefCell<Option<Rc<TranslatorsPage>>> = const { RefCell::new(None) };
    static LIBRARIES_OPEN: RefCell<Option<Rc<LibrariesPage>>> = const { RefCell::new(None) };
}

struct TranslatorsPage {
    window: TranslatorsWindow,
    languages: Vec<(String, Vec<TranslatorEntry>)>,
    /// `tableState`: not saved, each window starts with the default columns, unsorted.
    table: Rc<RefCell<TableState>>,
}

impl TranslatorsPage {
    fn fill(&self) {
        let mut languages = self.languages.clone();
        sort_by(&mut languages, self.table.borrow().sort.as_ref(), |_, l| {
            l.0.clone()
        });
        let lines: Vec<LanguageLine> = languages
            .into_iter()
            .map(|(locale, translators)| {
                let (native, english) = language_name(&locale);
                LanguageLine {
                    native_name: native.into(),
                    english_name: english.into(),
                    locale: locale.as_str().into(),
                    translators: ModelRc::new(VecModel::from(
                        translators
                            .into_iter()
                            .map(|t| Translator {
                                name: t.name.into(),
                                link: t.link.unwrap_or_default().into(),
                            })
                            .collect::<Vec<_>>(),
                    )),
                }
            })
            .collect();
        self.window
            .set_languages(ModelRc::new(VecModel::from(lines)));
    }
}

/// `openTranslatorsPage`.
pub fn open_translators() {
    if let Some(p) = TRANSLATORS_OPEN.with(|o| o.borrow().clone()) {
        p.window.window().set_minimized(false);
        let _ = p.window.show();
        return;
    }
    let Ok(window) = TranslatorsWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    // `TranslatorData` is a map: the languages in the order of the file.
    let languages: Vec<(String, Vec<TranslatorEntry>)> =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(TRANSLATORS)
            .map(|map| {
                map.into_iter()
                    .filter_map(|(k, v)| Some((k, serde_json::from_value(v).ok()?)))
                    .collect()
            })
            .unwrap_or_default();
    let p = Rc::new(TranslatorsPage {
        window,
        languages,
        table: Rc::new(RefCell::new(TableState::new(
            crate::table::TRANSLATORS,
            None,
        ))),
    });
    let w = &p.window;
    wire_frame(w.as_weak(), w, close_translators);
    crate::table::attach(w, &p.table, {
        let p = Rc::downgrade(&p);
        move || {
            if let Some(p) = p.upgrade() {
                p.fill();
            }
        }
    });
    w.on_open_link(|link| {
        crate::shell::open_url(&link);
    });
    p.fill();
    if p.window.show().is_ok() {
        crate::add::center(&p.window, 650.0, 500.0);
    }
    TRANSLATORS_OPEN.with(|o| *o.borrow_mut() = Some(p));
}

fn close_translators() {
    if let Some(p) = TRANSLATORS_OPEN.with(|o| o.borrow_mut().take()) {
        let _ = p.window.hide();
    }
}

struct LibrariesPage {
    window: LibrariesWindow,
    libraries: Vec<Library>,
    table: Rc<RefCell<TableState>>,
    /// The libraries in the order shown.
    shown: RefCell<Vec<Library>>,
}

impl LibrariesPage {
    fn fill(&self) {
        let mut list = self.libraries.clone();
        sort_by(&mut list, self.table.borrow().sort.as_ref(), library_key);
        let lines: Vec<LibraryLine> = list
            .iter()
            .map(|l| LibraryLine {
                name: l.name.as_str().into(),
                version: l.version.as_str().into(),
                id: l.id().into(),
                authors: l.authors.join(", ").into(),
                license: l.licenses().join(", ").into(),
            })
            .collect();
        self.window
            .set_libraries(ModelRc::new(VecModel::from(lines)));
        *self.shown.borrow_mut() = list;
    }

    fn show_dialog(&self, index: usize) {
        let Some(l) = self.shown.borrow().get(index).cloned() else {
            return;
        };
        let w = &self.window;
        let parts = |list: Vec<(String, String)>| {
            ModelRc::new(VecModel::from(
                list.into_iter()
                    .map(|(name, link)| LinkPart {
                        name: name.into(),
                        link: link.into(),
                    })
                    .collect::<Vec<_>>(),
            ))
        };
        w.set_dialog_title(format!("{} {}", l.name, l.version).into());
        w.set_dialog_id(l.id().into());
        w.set_dialog_description(l.description.as_str().into());
        w.set_dialog_developers(parts(
            l.authors
                .iter()
                .map(|a| (a.clone(), String::new()))
                .collect(),
        ));
        let mut links = Vec::new();
        if !l.repository.is_empty() {
            links.push((
                crate::tr::t("source_code").to_string(),
                l.repository.clone(),
            ));
        }
        if !l.homepage.is_empty() {
            links.push((crate::tr::t("website").to_string(), l.homepage.clone()));
        }
        w.set_dialog_links(parts(links));
        w.set_dialog_licenses(parts(
            l.licenses()
                .into_iter()
                .map(|n| {
                    let link = format!("https://spdx.org/licenses/{n}.html");
                    (n, link)
                })
                .collect(),
        ));
        w.set_dialog_open(true);
    }
}

/// `openOpenSourceLibrariesPage`.
pub fn open_libraries() {
    if let Some(p) = LIBRARIES_OPEN.with(|o| o.borrow().clone()) {
        p.window.window().set_minimized(false);
        let _ = p.window.show();
        return;
    }
    let Ok(window) = LibrariesWindow::new() else {
        return;
    };
    crate::ui::translate(&window);
    let p = Rc::new(LibrariesPage {
        window,
        libraries: serde_json::from_str(LIBRARIES).unwrap_or_default(),
        table: Rc::new(RefCell::new(TableState::new(crate::table::LIBRARIES, None))),
        shown: RefCell::new(Vec::new()),
    });
    let w = &p.window;
    wire_frame(w.as_weak(), w, close_libraries);
    crate::table::attach(w, &p.table, {
        let p = Rc::downgrade(&p);
        move || {
            if let Some(p) = p.upgrade() {
                p.fill();
            }
        }
    });
    w.on_pick({
        let p = Rc::downgrade(&p);
        move |index| {
            if let Some(p) = p.upgrade() {
                p.show_dialog(index.max(0) as usize);
            }
        }
    });
    w.on_close_dialog({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                w.set_dialog_open(false);
            }
        }
    });
    w.on_open_link(|link| {
        crate::shell::open_url(&link);
    });
    p.fill();
    if p.window.show().is_ok() {
        crate::add::center(&p.window, 650.0, 400.0);
    }
    LIBRARIES_OPEN.with(|o| *o.borrow_mut() = Some(p));
}

fn close_libraries() {
    if let Some(p) = LIBRARIES_OPEN.with(|o| o.borrow_mut().take()) {
        let _ = p.window.hide();
    }
}

/// The title bar of a resizable credit window: drag, minimize, maximize, close.
trait Frame: ComponentHandle + 'static {
    fn on_drag(&self, f: impl FnMut() + 'static);
    fn on_minimize(&self, f: impl FnMut() + 'static);
    fn on_maximize(&self, f: impl FnMut() + 'static);
    fn on_dismiss(&self, f: impl FnMut() + 'static);
}

macro_rules! frame {
    ($t:ty) => {
        impl Frame for $t {
            fn on_drag(&self, f: impl FnMut() + 'static) {
                <$t>::on_drag(self, f)
            }
            fn on_minimize(&self, f: impl FnMut() + 'static) {
                <$t>::on_minimize(self, f)
            }
            fn on_maximize(&self, f: impl FnMut() + 'static) {
                <$t>::on_maximize(self, f)
            }
            fn on_dismiss(&self, f: impl FnMut() + 'static) {
                <$t>::on_dismiss(self, f)
            }
        }
    };
}
frame!(TranslatorsWindow);
frame!(LibrariesWindow);

fn wire_frame<W: Frame>(weak: slint::Weak<W>, w: &W, close: fn()) {
    Frame::on_drag(w, {
        let weak = weak.clone();
        move || {
            if let Some(w) = weak.upgrade() {
                crate::add::drag(w.window());
            }
        }
    });
    Frame::on_minimize(w, {
        let weak = weak.clone();
        move || {
            if let Some(w) = weak.upgrade() {
                w.window().set_minimized(true);
            }
        }
    });
    Frame::on_maximize(w, move || {
        if let Some(w) = weak.upgrade() {
            let maximized = w.window().is_maximized();
            w.window().set_maximized(!maximized);
        }
    });
    Frame::on_dismiss(w, close);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn every_translated_language_has_a_name() {
        let map: BTreeMap<String, Vec<TranslatorEntry>> =
            serde_json::from_str(TRANSLATORS).expect("translators.json");
        for locale in map.keys() {
            assert_ne!(language_name(locale).0, "", "{locale}");
        }
        assert_eq!(language_name("es-ES"), ("Español", "Spanish"));
        assert_eq!(language_name("pt-BR").1, "Brazilian Portuguese");
    }

    #[test]
    fn libraries_list_parses_and_splits_licenses() {
        let list: Vec<Library> = serde_json::from_str(LIBRARIES).expect("libraries.json");
        assert!(list.iter().any(|l| l.name == "slint"));
        let l = Library {
            license: "(MIT OR Apache-2.0) AND Unicode-3.0".into(),
            ..list[0].clone()
        };
        assert_eq!(l.licenses(), ["MIT", "Apache-2.0", "Unicode-3.0"]);
    }

    /// Both windows as they open, with the pointer: 32 px of title bar, the header under it.
    #[test]
    fn the_columns_sort_and_resize() {
        use crate::table::pointer::{click, drag};
        use slint::Model;
        i_slint_backend_testing::init_no_event_loop();
        open_translators();
        let p = TRANSLATORS_OPEN.with(|o| o.borrow().clone()).unwrap();
        let w = p.window.window();
        w.set_size(slint::LogicalSize::new(650.0, 500.0));
        let first = || {
            let row = p.window.get_languages().row_data(0).unwrap();
            row.locale.to_string()
        };
        let unsorted = first();
        assert_eq!(unsorted, p.languages[0].0);
        let mut locales: Vec<String> = p.languages.iter().map(|l| l.0.clone()).collect();
        locales.sort();
        // The language column runs from 24 to 224, its handle in the last 16.
        click(w, 100.0, 48.0);
        assert_eq!(&first(), locales.last().unwrap());
        click(w, 100.0, 48.0);
        assert_eq!(first(), locales[0]);
        drag(w, (214.0, 48.0), (264.0, 48.0));
        assert_eq!(p.table.borrow().width("language"), 250.0);
        assert_eq!(first(), locales[0]);
        // The translators do not sort.
        click(w, 400.0, 48.0);
        assert_eq!(first(), locales[0]);
        close_translators();

        open_libraries();
        let p = LIBRARIES_OPEN.with(|o| o.borrow().clone()).unwrap();
        let w = p.window.window();
        w.set_size(slint::LogicalSize::new(650.0, 400.0));
        // The license column runs from 424 to 574, at most 200 wide.
        drag(w, (564.0, 56.0), (900.0, 56.0));
        assert_eq!(p.table.borrow().width("License"), 200.0);
        click(w, 500.0, 56.0);
        click(w, 500.0, 56.0);
        let licenses: Vec<String> = p
            .shown
            .borrow()
            .iter()
            .map(|l| library_key("License", l))
            .collect();
        assert!(licenses.is_sorted());
        // The first row under the header: its dialog.
        click(w, 100.0, 80.0);
        let l = p.shown.borrow()[0].clone();
        assert!(p.window.get_dialog_open());
        assert_eq!(
            p.window.get_dialog_title(),
            format!("{} {}", l.name, l.version)
        );
        close_libraries();
    }
}
