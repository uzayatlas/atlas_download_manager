//! The texts of the locale files, taken from Kotlin (`LanguageManager`, `MyLocale`): every
//! `rust/app/locales/*.properties` is built in; a key missing or blank in the chosen language takes the
//! `en_US` text, and a key missing there too is shown as it is.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, RwLock};

macro_rules! locales {
    ($($code:literal),* $(,)?) => {
        &[$((
            $code,
            include_str!(concat!(
                "../locales/",
                $code,
                ".properties"
            )),
        )),*]
    };
}

/// The locale files in `languageList` order.
const LOCALES: &[(&str, &str)] = locales!(
    "ar_SA", "bn_BD", "bqi_IR", "ckb_IR", "cs_CZ", "de_DE", "en_US", "es_ES", "fa_IR", "fi_FI",
    "fr_FR", "hu_HU", "id_ID", "it_IT", "ja_JP", "ka_GE", "ko_KR", "lt_LT", "pl_PL", "pt_BR",
    "ru_RU", "sq_AL", "th_TH", "tr_TR", "uk_UA", "vi_VN", "zh_CN", "zh_TW",
);

/// `DefaultLanguageInfo`.
const DEFAULT: &str = "en_US";

/// `rtlLanguages`: a locale starting with one of these runs right to left.
const RTL: [&str; 9] = ["ar", "bqi", "ckb", "fa", "he", "iw", "ji", "ur", "yi"];

type Messages = HashMap<&'static str, &'static str>;

/// `Properties.load`: `key=value` (or `:` or a space), `#` and `!` comments, a backslash at the
/// end joins the next line, `\uXXXX`, `\n`, `\t`, `\r`, `\f`, and any other escaped character
/// as itself.
pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut lines = text.lines();
    while let Some(first) = lines.next() {
        let mut line = first.trim_start().to_string();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
            continue;
        }
        while ends_with_escape(&line) {
            line.pop();
            match lines.next() {
                Some(next) => line.push_str(next.trim_start()),
                None => break,
            }
        }
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        let mut key = String::new();
        while i < chars.len() {
            match chars[i] {
                '\\' => {
                    i += unescape(&chars, i, &mut key);
                    continue;
                }
                '=' | ':' | ' ' | '\t' | '\u{c}' => break,
                c => key.push(c),
            }
            i += 1;
        }
        while i < chars.len() && matches!(chars[i], ' ' | '\t' | '\u{c}') {
            i += 1;
        }
        if i < chars.len() && matches!(chars[i], '=' | ':') {
            i += 1;
        }
        while i < chars.len() && matches!(chars[i], ' ' | '\t' | '\u{c}') {
            i += 1;
        }
        let mut value = String::new();
        while i < chars.len() {
            if chars[i] == '\\' {
                i += unescape(&chars, i, &mut value);
            } else {
                value.push(chars[i]);
                i += 1;
            }
        }
        out.push((key, value));
    }
    out
}

fn ends_with_escape(line: &str) -> bool {
    line.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1
}

/// Reads the escape at `chars[at]` (a backslash) into `out`; returns how many chars it took.
fn unescape(chars: &[char], at: usize, out: &mut String) -> usize {
    let Some(&c) = chars.get(at + 1) else {
        return 1;
    };
    match c {
        'u' => {
            let hex: String = chars.iter().skip(at + 2).take(4).collect();
            match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                Some(ch) if hex.len() == 4 => {
                    out.push(ch);
                    6
                }
                _ => {
                    out.push('u');
                    2
                }
            }
        }
        'n' => {
            out.push('\n');
            2
        }
        't' => {
            out.push('\t');
            2
        }
        'r' => {
            out.push('\r');
            2
        }
        'f' => {
            out.push('\u{c}');
            2
        }
        other => {
            out.push(other);
            2
        }
    }
}

/// A locale's messages, parsed once and kept for the life of the app.
fn messages(code: &str) -> Option<&'static Messages> {
    static CACHE: OnceLock<Mutex<HashMap<&'static str, &'static Messages>>> = OnceLock::new();
    let (code, text) = LOCALES.iter().find(|(c, _)| *c == code)?;
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    Some(cache.entry(code).or_insert_with(|| {
        let map: Messages = parse(text)
            .into_iter()
            .map(|(k, v)| (&*k.leak(), &*v.leak()))
            .collect();
        Box::leak(Box::new(map))
    }))
}

/// The locale in use (`selectedLanguage`, the best match in the list).
fn current() -> &'static RwLock<&'static str> {
    static CURRENT: OnceLock<RwLock<&'static str>> = OnceLock::new();
    CURRENT.get_or_init(|| RwLock::new(resolve(None)))
}

/// `bestLanguageInfo`: the locale itself when it is in the list, else `en_US`; no choice takes
/// the system's language (`systemLanguageOrDefault`).
fn resolve(chosen: Option<&str>) -> &'static str {
    let wanted = chosen.map_or_else(system_locale, str::to_string);
    LOCALES
        .iter()
        .find(|(c, _)| *c == wanted)
        .map_or(DEFAULT, |(c, _)| c)
}

/// `getSystemLocale`: the display language of the user (`tr_TR`).
#[cfg(all(windows, not(test)))]
fn system_locale() -> String {
    use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
    let mut buf = [0u16; 85];
    // SAFETY: the buffer is valid for its length, which is passed along.
    let n = unsafe {
        LCIDToLocaleName(
            u32::from(GetUserDefaultUILanguage()),
            buf.as_mut_ptr(),
            buf.len() as i32,
            0,
        )
    };
    let name = String::from_utf16_lossy(&buf[..(n.max(1) as usize - 1)]);
    // `ll-Script-CC` or `ll-CC`: the language and the country.
    let mut parts = name.split('-');
    let language = parts.next().unwrap_or_default().to_string();
    match parts.rfind(|p| p.len() == 2) {
        Some(country) => format!("{language}_{country}"),
        None => language,
    }
}

/// Tests read the Turkish texts the port was written with.
#[cfg(any(not(windows), test))]
fn system_locale() -> String {
    if cfg!(test) {
        "tr_TR".into()
    } else {
        std::env::var("LANG")
            .ok()
            .and_then(|l| l.split('.').next().map(str::to_string))
            .unwrap_or_default()
    }
}

/// Uses a locale (`language` of `appSettings.json`, `None` for the system's).
pub fn set_language(chosen: Option<&str>) {
    if let Ok(mut c) = current().write() {
        *c = resolve(chosen.filter(|s| !s.is_empty()));
    }
}

/// The locale in use, as `tr_TR`.
pub fn language() -> &'static str {
    current().read().map_or(DEFAULT, |c| *c)
}

/// The system's locale as the list has it (`systemLanguageOrDefault`).
pub fn system_language() -> &'static str {
    resolve(None)
}

/// `LanguageManager.isRtl`.
pub fn is_rtl() -> bool {
    let l = language();
    RTL.iter().any(|r| l.starts_with(r))
}

/// `getMessage`: the text of the chosen language, else `en_US`, else the key.
pub fn t(key: &'static str) -> &'static str {
    lookup(key).unwrap_or(key)
}

/// `t` for a key made at run time.
pub fn t_owned(key: &str) -> String {
    lookup(key).map_or_else(|| key.to_string(), str::to_string)
}

fn lookup(key: &str) -> Option<&'static str> {
    messages(language())
        .and_then(|m| m.get(key).copied())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| messages(DEFAULT).and_then(|m| m.get(key).copied()))
}

/// `asStringSourceWithARgs`: the text with each `{{name}}` replaced.
pub fn tf(key: &'static str, args: &[(&str, &str)]) -> String {
    let mut s = t(key).to_string();
    for (name, value) in args {
        s = s.replace(&format!("{{{{{name}}}}}", name = name), value);
    }
    s
}

/// The text of a key made at run time with every `{{name}}` replaced by `value`.
pub fn with_value(key: &str, value: &str) -> String {
    let text = t_owned(key);
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start..].find("}}") else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push_str(value);
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
/// `t` in another locale (the language list shows the system's own name).
pub fn t_in(code: &str, key: &'static str) -> &'static str {
    messages(code)
        .and_then(|m| m.get(key).copied())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| t(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_escapes_and_separators() {
        let p = parse("# c\n! c\na=1\nb : two words\nc\\=d=x\\ny\ne=\\u00e7\\\n   next\nf");
        assert_eq!(
            p,
            [
                ("a".into(), "1".into()),
                ("b".into(), "two words".into()),
                ("c=d".into(), "x\ny".into()),
                ("e".into(), "çnext".into()),
                ("f".into(), String::new()),
            ]
        );
    }

    #[test]
    fn every_locale_has_the_keys() {
        for (code, _) in LOCALES {
            assert!(messages(code).is_some_and(|m| m.len() > 500), "{code}");
        }
    }

    #[test]
    fn falls_back_and_formats() {
        assert_eq!(resolve(Some("xx_YY")), "en_US");
        assert_eq!(resolve(Some("de_DE")), "de_DE");
        assert_eq!(t_in("en_US", "name"), "Name");
        assert_eq!(t("no_such_key_here"), "no_such_key_here");
        assert_eq!(
            tf(
                "confirm_delete_download_items_description",
                &[("count", "3")]
            ),
            t("confirm_delete_download_items_description").replace("{{count}}", "3")
        );
        assert!(t_in("en_US", "confirm_delete_download_items_description").contains("{{count}}"));
    }
}
