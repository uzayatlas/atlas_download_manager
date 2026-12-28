//! The about window (`AboutDialog`, `AboutPage`) and the links of the Kotlin build config
//! (`SharedConstants`, `shared/app/build.gradle.kts`) it opens.

use std::cell::RefCell;

use slint::ComponentHandle;

use crate::ui::AboutWindow;

/// `BuildConfig`, with the Atlas repositories; they open for others once they are public.
pub mod links {
    pub const WEBSITE: &str = "https://github.com/uzayatlas/atlas_download_manager";
    pub const SOURCE_CODE: &str = "https://github.com/uzayatlas/atlas_download_manager";
    /// `INTEGRATION_CHROME_LINK` (also Edge and Opera) and `INTEGRATION_FIREFOX_LINK`: the Atlas
    /// extension (ADR-017) is in no store yet, so both are its folder in the repository.
    pub const CHROME_EXTENSION: &str =
        "https://github.com/uzayatlas/atlas_download_manager/tree/HEAD/browser-extension";
    pub const FIREFOX_EXTENSION: &str = CHROME_EXTENSION;

    /// The links of the menu bar (`supportActionGroup`, `browserIntegrations`).
    pub fn for_menu(id: &str) -> Option<&'static str> {
        Some(match id {
            "website" => WEBSITE,
            "source-code" => SOURCE_CODE,
            "browser:firefox" => FIREFOX_EXTENSION,
            "browser:chrome" | "browser:edge" | "browser:opera" => CHROME_EXTENSION,
            _ => return None,
        })
    }
}

/// `AppInfo.displayName`.
pub const DISPLAY_NAME: &str = "Atlas Download Manager";

/// `AppInfo.version`.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

thread_local! {
    static OPEN: RefCell<Option<AboutWindow>> = const { RefCell::new(None) };
}

/// `HttpUrlUtils.getHost`: the host of a link, the link itself when it has none.
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = host.split(':').next().unwrap_or(host);
    if host.is_empty() { url } else { host }
}

/// `openAbout`: one window; a second call brings it back.
pub fn open() {
    if let Some(w) = OPEN.with(|o| o.borrow().as_ref().map(|w| w.clone_strong())) {
        w.window().set_minimized(false);
        let _ = w.show();
        return;
    }
    let Ok(w) = AboutWindow::new() else {
        return;
    };
    crate::ui::translate(&w);
    w.set_app_name(DISPLAY_NAME.into());
    w.set_version(version().into());
    w.set_website(host(links::WEBSITE).into());
    w.on_drag({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                crate::add::drag(w.window());
            }
        }
    });
    w.on_dismiss(close);
    w.on_open_link(|which| {
        let url = match which.as_str() {
            "website" => links::WEBSITE,
            "source" => links::SOURCE_CODE,
            _ => return,
        };
        crate::shell::open_url(url);
    });
    w.on_show_libraries(crate::credits::open_libraries);
    w.on_show_translators(crate::credits::open_translators);
    if w.show().is_ok() {
        crate::add::center(&w, 600.0, 310.0);
    }
    OPEN.with(|o| *o.borrow_mut() = Some(w));
}

fn close() {
    if let Some(w) = OPEN.with(|o| o.borrow_mut().take()) {
        let _ = w.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::host;

    #[test]
    fn menu_links_are_ours() {
        for id in ["website", "source-code"] {
            let link = super::links::for_menu(id).unwrap();
            assert!(link.starts_with(super::links::SOURCE_CODE), "{link}");
        }
        for id in ["donate", "telegram-channel", "telegram-group"] {
            assert_eq!(super::links::for_menu(id), None);
        }
    }

    #[test]
    fn host_of_links() {
        assert_eq!(host(super::links::WEBSITE), "github.com");
        for browser in ["firefox", "chrome", "edge", "opera"] {
            let link = super::links::for_menu(&format!("browser:{browser}")).unwrap();
            assert!(link.starts_with(super::links::SOURCE_CODE), "{link}");
        }
        assert_eq!(host("https://user@example.com:8080/a?b"), "example.com");
        assert_eq!(host("not a link"), "not a link");
    }
}
