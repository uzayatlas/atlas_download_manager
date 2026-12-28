//! `FontManager`: the fonts of the font setting. `default` first, then every font family of
//! the system (`GraphicsEnvironment.availableFontFamilyNames`, the Java logical families
//! included), each with the id `system:<name>` that `URI(SYSTEM_PROTOCOL, name, null)` gives and
//! `appSettings.json` keeps. An id that is not in the list (a `file:` or `resource:` font, a
//! family that is gone) falls back to the default font.

use std::sync::OnceLock;

/// The Java logical families and the Windows fonts they stand for (`fontconfig.properties`).
const LOGICAL: &[(&str, &str)] = &[
    ("Dialog", "Arial"),
    ("DialogInput", "Courier New"),
    ("Monospaced", "Courier New"),
    ("SansSerif", "Arial"),
    ("Serif", "Times New Roman"),
];

struct Font {
    id: &'static str,
    name: &'static str,
    family: &'static str,
    /// What the list draws the name with: the default is `FontFamily.Default`, the family
    /// Slint falls back to (`system-ui`), not the chosen font.
    look: &'static str,
}

fn fonts() -> &'static [Font] {
    static FONTS: OnceLock<Vec<Font>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut collection = fontique::Collection::new(fontique::CollectionOptions {
            shared: false,
            system_fonts: true,
        });
        let mut names: Vec<(String, String)> = collection
            .family_names()
            // An empty name fails `URI(...)`: Kotlin leaves it out.
            .filter(|n| !n.trim().is_empty())
            .map(|n| (n.to_owned(), n.to_owned()))
            .collect();
        for (logical, family) in LOGICAL {
            names.push(((*logical).to_owned(), (*family).to_owned()));
        }
        names.sort_by_cached_key(|(n, _)| n.to_lowercase());
        names.dedup_by(|a, b| a.0 == b.0);
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let system_ui = collection
            .generic_families(fontique::GenericFamily::SystemUi)
            .next();
        let system_ui = system_ui
            .and_then(|id| collection.family_name(id).map(str::to_owned))
            .map_or("", leak);
        std::iter::once(Font {
            id: "",
            name: "default",
            family: "",
            look: system_ui,
        })
        .chain(names.into_iter().map(|(name, family)| Font {
            id: leak(uri(&name)),
            name: leak(name),
            look: "",
            family: leak(family),
        }))
        .map(|f| Font {
            look: if f.id.is_empty() { f.look } else { f.family },
            ..f
        })
        .collect()
    })
}

/// `(id, title)` of every choice, the default (`""`, translated `default`) first.
pub fn choices() -> &'static [(&'static str, &'static str)] {
    static CHOICES: OnceLock<Vec<(&'static str, &'static str)>> = OnceLock::new();
    CHOICES.get_or_init(|| fonts().iter().map(|f| (f.id, f.name)).collect())
}

/// The family Slint draws the font id with; `""` (Slint's default) when unknown.
pub fn family(id: &str) -> &'static str {
    fonts().iter().find(|f| f.id == id).map_or("", |f| f.family)
}

/// The family the list draws each choice with, in the order of `choices()`.
pub fn families() -> Vec<&'static str> {
    fonts().iter().map(|f| f.look).collect()
}

/// `URI(SYSTEM_PROTOCOL, name, null).toString()`: the characters a URI does not allow are
/// written as `%XX` of their UTF-8 bytes; other non-ASCII characters stay as they are.
fn uri(name: &str) -> String {
    let mut out = String::from("system:");
    for c in name.chars() {
        let allowed = c.is_ascii_alphanumeric()
            || "-_.!~*'();/?:@&=+$,[]".contains(c)
            || (!c.is_ascii() && !c.is_control() && !c.is_whitespace());
        if allowed {
            out.push(c);
        } else {
            let mut buf = [0; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_quotes_as_java() {
        assert_eq!(uri("Segoe UI"), "system:Segoe%20UI");
        assert_eq!(uri("A%B#C"), "system:A%25B%23C");
        assert_eq!(uri("Yu Gothic"), "system:Yu%20Gothic");
        assert_eq!(uri("微软雅黑"), "system:微软雅黑");
    }

    #[test]
    fn default_first_and_logical_families() {
        let c = choices();
        assert_eq!(c[0], ("", "default"));
        assert!(c.iter().any(|(id, _)| *id == "system:Monospaced"));
        assert_eq!(family("system:Monospaced"), "Courier New");
        assert_eq!(family("file:/x.ttf"), "");
        assert_eq!(families().len(), c.len());
    }
}
