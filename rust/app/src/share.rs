//! The Kopyala menu's json and cURL: `DownloadCredentialsFromJson.credentialsAsJson` and
//! `DownloadCredentialsFromCurl.generateCurlCommands`.

use atlas_engine::{Credentials, Engine, Kind};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Image, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::cell::RefCell;
use std::collections::BTreeMap;

/// The credentials of the downloads that still exist, in the given order.
pub fn credentials_of(engine: &Engine, ids: &[u64]) -> Vec<(Kind, Credentials)> {
    ids.iter()
        .filter_map(|id| {
            let kind = engine.snapshot(*id)?.kind;
            Some((kind, engine.edit_of(*id)?.credentials))
        })
        .collect()
}

/// `HttpDownloadCredentials` / `HLSDownloadCredentials` as kotlinx writes them with
/// `encodeDefaults = false`: the `type` first, no null field.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Exported<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    link: &'a str,
    headers: &'a BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    download_page: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_agent: Option<&'a str>,
}

/// One download as an object, more as an array; compact.
pub fn credentials_json(items: &[(Kind, Credentials)]) -> String {
    let exported: Vec<Exported> = items
        .iter()
        .map(|(kind, c)| Exported {
            kind: match kind {
                Kind::Http => "http",
                Kind::Hls => "hls",
            },
            link: &c.link,
            headers: &c.headers,
            username: c.username.as_deref(),
            password: c.password.as_deref(),
            download_page: c.download_page.as_deref(),
            user_agent: c.user_agent.as_deref(),
        })
        .collect();
    let text = if exported.len() == 1 {
        serde_json::to_string(&exported[0])
    } else {
        serde_json::to_string(&exported)
    };
    text.unwrap_or_else(|_| "[]".to_string())
}

/// `generateCurlCommands`, one line per HTTP download.
pub fn curl_commands(items: &[(Kind, Credentials)]) -> String {
    items
        .iter()
        .filter(|(kind, _)| *kind == Kind::Http)
        .map(|(_, c)| {
            let mut command = format!("curl \"{}\"", c.link);
            for (name, value) in &c.headers {
                command.push_str(&format!(" -H \"{name}: {value}\""));
            }
            match (&c.username, &c.password) {
                (Some(u), Some(p)) => command.push_str(&format!(" -u \"{u}:{p}\"")),
                (Some(u), None) => command.push_str(&format!(" -u \"{u}\"")),
                _ => {}
            }
            command
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `IDownloadCredentials` as `DownloadCredentialsFromJson.extract` reads it: the `type` names
/// the kind (`http` or `hls`), unknown keys ignored.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Imported {
    #[serde(rename = "type")]
    kind: String,
    link: String,
    #[serde(default)]
    headers: Option<BTreeMap<String, String>>,
    #[serde(default)]
    username: Option<String>,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    download_page: Option<String>,
    #[serde(default)]
    user_agent: Option<String>,
}

impl Imported {
    fn source(self) -> Option<crate::add::Source> {
        let hls = match self.kind.as_str() {
            "http" => false,
            "hls" => true,
            _ => return None,
        };
        Some(crate::add::Source {
            link: self.link,
            headers: self.headers.unwrap_or_default(),
            download_page: self.download_page,
            hls,
            username: self.username,
            password: self.password,
            user_agent: self.user_agent,
            ..crate::add::Source::default()
        })
    }
}

/// `DownloadCredentialsFromJson.extract`: one object, else a list.
fn from_json(text: &str) -> Vec<crate::add::Source> {
    if let Ok(one) = serde_json::from_str::<Imported>(text) {
        return one.source().into_iter().collect();
    }
    serde_json::from_str::<Vec<Imported>>(text)
        .ok()
        .and_then(|list| list.into_iter().map(Imported::source).collect())
        .unwrap_or_default()
}

/// `DownloadCredentialsFromCurl.extract`: each line that starts with `curl`; the quoted link,
/// the `-H "name: value"` headers and `-u`/`--user` `name:password`.
fn from_curl(text: &str) -> Vec<crate::add::Source> {
    let quoted_after = |line: &str, flag: &str| -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = line;
        while let Some(at) = rest.find(flag) {
            let after = &rest[at + flag.len()..];
            let trimmed = after.trim_start();
            if trimmed.len() < after.len()
                && let Some(body) = trimmed.strip_prefix('"')
                && let Some(end) = body.find('"')
                && end > 0
            {
                found.push(body[..end].to_string());
            }
            rest = after;
        }
        found
    };
    text.split('\n')
        .filter(|l| l.trim().starts_with("curl"))
        .map(|line| {
            let link = quoted_after(line, "curl")
                .into_iter()
                .next()
                .unwrap_or_default();
            let headers = quoted_after(line, "-H")
                .into_iter()
                .filter_map(|h| {
                    let (k, v) = h.split_once(':')?;
                    Some((k.trim().to_string(), v.trim().to_string()))
                })
                .collect();
            // `(?:-u|--user)\s+([^:]+):(.*)`: the rest of the line after the colon.
            let user = ["-u", "--user"].iter().find_map(|flag| {
                let at = line.find(&format!("{flag} "))?;
                let after = line[at + flag.len()..].trim_start();
                let (name, password) = after.split_once(':')?;
                (!name.is_empty()).then(|| (name.trim().to_string(), password.trim().to_string()))
            });
            crate::add::Source {
                link,
                headers,
                username: user.as_ref().map(|u| u.0.clone()),
                password: user.map(|u| u.1),
                ..crate::add::Source::default()
            }
        })
        .collect()
}

/// `DefaultDownloadCredentialsExtractor.extract`: json, else cURL, else the links in the text;
/// one download per link.
pub fn sources_in(text: &str) -> Vec<crate::add::Source> {
    let mut found = from_json(text);
    if found.is_empty() {
        found = from_curl(text);
    }
    if found.is_empty() {
        found = crate::add::links_in(text)
            .into_iter()
            .map(|link| crate::add::Source {
                link,
                ..crate::add::Source::default()
            })
            .collect();
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|s| seen.insert(s.link.clone()));
    found
}

thread_local! {
    static QR: RefCell<Option<crate::ui::QrWindow>> = const { RefCell::new(None) };
}

/// One QR code as an image, a square of pixels per module (at least 600 pixels wide), so the
/// window scales it down without losing a module.
fn qr_image(text: &str) -> Option<Image> {
    let code = crate::qr::QrCode::encode(text)?;
    let scale = 600usize.div_ceil(code.size);
    let side = code.size * scale;
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(side as u32, side as u32);
    for (i, pixel) in buffer.make_mut_slice().iter_mut().enumerate() {
        let dark = code.dark(i % side / scale, i / side / scale);
        let v = if dark { 0 } else { 255 };
        *pixel = Rgb8Pixel { r: v, g: v, b: v };
    }
    Some(Image::from_rgb8(buffer))
}

/// `requestOpenQRCodeScreen`: the json of the downloads as QR codes; one window, a new
/// request replaces it.
pub fn open_qr(engine: &Engine, ids: &[u64]) {
    let items = credentials_of(engine, ids);
    if items.is_empty() {
        return;
    }
    let title = if items.len() == 1 {
        ids.first()
            .and_then(|id| engine.snapshot(*id))
            .map(|s| s.name)
            .unwrap_or_default()
    } else {
        crate::tr::tf("n_items_selected", &[("count", &items.len().to_string())])
    };
    let json = credentials_json(&items);
    let codes: Vec<Image> = crate::qr::chunks(&json)
        .iter()
        .filter_map(|c| qr_image(c))
        .collect();
    close_qr();
    let Ok(w) = crate::ui::QrWindow::new() else {
        return;
    };
    crate::ui::translate(&w);
    w.set_heading(title.into());
    w.set_codes(ModelRc::new(VecModel::from(codes)));
    w.on_copy(move || {
        #[cfg(windows)]
        crate::shell::copy_text(&json);
        #[cfg(not(windows))]
        let _ = &json;
    });
    w.on_dismiss(close_qr);
    w.window().on_close_requested(|| {
        slint::Timer::single_shot(std::time::Duration::ZERO, close_qr);
        slint::CloseRequestResponse::HideWindow
    });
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
    if w.show().is_ok() {
        crate::add::center(&w, 400.0, 450.0);
        QR.with(|q| *q.borrow_mut() = Some(w));
    }
}

fn close_qr() {
    if let Some(w) = QR.with(|q| q.borrow_mut().take()) {
        let _ = w.hide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(link: &str) -> (Kind, Credentials) {
        (Kind::Http, Credentials::new(link))
    }

    #[test]
    fn json_one_and_many() {
        let mut one = http("https://a/b.bin");
        one.1.username = Some("u".into());
        assert_eq!(
            credentials_json(std::slice::from_ref(&one)),
            r#"{"type":"http","link":"https://a/b.bin","headers":{},"username":"u"}"#
        );
        let hls = (Kind::Hls, Credentials::new("https://a/i.m3u8"));
        assert_eq!(
            credentials_json(&[one, hls]),
            r#"[{"type":"http","link":"https://a/b.bin","headers":{},"username":"u"},{"type":"hls","link":"https://a/i.m3u8","headers":{}}]"#
        );
    }

    #[test]
    fn clipboard_json_curl_and_links() {
        let one = sources_in(
            r#"{"type":"http","link":"https://a/b.bin","headers":{"C":"1"},"username":"u"}"#,
        );
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].headers.get("C").map(String::as_str), Some("1"));
        assert_eq!(one[0].username.as_deref(), Some("u"));
        let many = sources_in(
            r#"[{"type":"hls","link":"https://a/i.m3u8"},{"type":"http","link":"https://a/i.m3u8"},{"type":"http","link":"https://a/2"}]"#,
        );
        assert_eq!(many.len(), 2);
        assert!(many[0].hls);
        let curl =
            sources_in("curl \"https://a/1\" -H \"Cookie: x=1\" -u \"u:p\"\ncurl \"https://a/2\"");
        assert_eq!(curl.len(), 2);
        assert_eq!(
            curl[0].headers.get("Cookie").map(String::as_str),
            Some("x=1")
        );
        // Kotlin's `(.*)` keeps the closing quote of the password, and the name's opening one.
        assert_eq!(curl[0].username.as_deref(), Some("\"u"));
        assert_eq!(curl[0].password.as_deref(), Some("p\""));
        assert_eq!(sources_in("see https://a.com/x.zip").len(), 1);
        assert!(sources_in("nothing").is_empty());
    }

    #[test]
    fn curl_lines() {
        let mut a = http("https://a/1");
        a.1.headers.insert("Cookie".into(), "x=1".into());
        a.1.username = Some("u".into());
        a.1.password = Some("p".into());
        let b = http("https://a/2");
        let hls = (Kind::Hls, Credentials::new("https://a/i.m3u8"));
        assert_eq!(
            curl_commands(&[a, b, hls]),
            "curl \"https://a/1\" -H \"Cookie: x=1\" -u \"u:p\"\ncurl \"https://a/2\""
        );
    }
}
