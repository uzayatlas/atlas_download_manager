//! The per-host settings (`PerHostSettingsManager`, `PerHostSettingsItem`,
//! `PerHostSettingsDatastoreStorage`): `config/options/perHostSettings.json`, a list of hosts
//! with the username, password, user agent, thread count and speed limit a new download to
//! that host starts with (`applyHostSettingsToExtraConfig`). Read at each use, so a change the
//! Kotlin settings page writes shows at the next link. A file that is missing or does not
//! decode is an empty list (`ReplaceFileCorruptionHandler`).

use std::path::Path;

use serde::{Deserialize, Serialize};

/// `PerHostSettingsItem`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostSettings {
    pub host: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub thread_count: Option<i32>,
    #[serde(default)]
    pub speed_limit: Option<i64>,
}

/// `DefinedPaths.perHostSettingsFile`, under `config/options`.
pub fn load(config_dir: &Path) -> Vec<HostSettings> {
    std::fs::read(config_dir.join("options").join("perHostSettings.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// `setSettingsData`: hosts that are not blank, the first of each host, written as
/// `Json { prettyPrint = true; encodeDefaults = true }` (four spaces, every key, nulls too) to
/// `<file>.tmp` and moved over the file, as `DataStore` does.
pub fn save(config_dir: &Path, list: &[HostSettings]) -> std::io::Result<()> {
    let mut seen = std::collections::HashSet::new();
    let kept: Vec<&HostSettings> = list
        .iter()
        .filter(|s| !s.host.trim().is_empty())
        .filter(|s| seen.insert(s.host.clone()))
        .collect();
    let text = if kept.is_empty() {
        // kotlinx writes an empty list as `[`, a new line, `]`.
        "[\n]".to_string()
    } else {
        let mut out = Vec::new();
        let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
        let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
        kept.serialize(&mut serializer)
            .map_err(std::io::Error::other)?;
        String::from_utf8(out).map_err(std::io::Error::other)?
    };
    let dir = config_dir.join("options");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("perHostSettings.json");
    let tmp = dir.join("perHostSettings.json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &file)
}

/// `getSettingsForHost`: hosts with fewer `*` first (a stable sort), then the first whose
/// pattern matches the whole host (`host_matches`).
pub fn for_host<'a>(list: &'a [HostSettings], host: &str) -> Option<&'a HostSettings> {
    let mut sorted: Vec<&HostSettings> = list.iter().collect();
    sorted.sort_by_key(|s| s.host.matches('*').count());
    sorted.into_iter().find(|s| host_matches(&s.host, host))
}

/// The pattern matches the whole host without case, `*` standing for any text.
/// Fix: Kotlin's `wildcardMatch` finds the pattern anywhere in the host (`containsMatchIn`),
/// so `example.com` also matched `example.com.evil.net` and `notexample.com`, and the
/// username and password went to those servers too.
pub fn host_matches(pattern: &str, host: &str) -> bool {
    let (pattern, host) = (pattern.to_lowercase(), host.to_lowercase());
    let mut pieces = pattern.split('*');
    let first = pieces.next().unwrap_or_default();
    let Some(mut rest) = host.strip_prefix(first) else {
        return false;
    };
    let pieces: Vec<&str> = pieces.collect();
    let Some((last, middle)) = pieces.split_last() else {
        return rest.is_empty();
    };
    for piece in middle {
        match rest.find(piece) {
            Some(i) => rest = &rest[i + piece.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// `toHttpUrlOrNull()?.host`: the host of an http or https link as OkHttp gives it
/// (lower case, IDN in punycode, IPv6 without brackets).
pub fn url_host(link: &str) -> Option<String> {
    let url = url::Url::parse(link.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    match url.host()? {
        url::Host::Domain(d) if !d.is_empty() => Some(d.to_string()),
        url::Host::Domain(_) => None,
        url::Host::Ipv4(ip) => Some(ip.to_string()),
        url::Host::Ipv6(ip) => Some(ip.to_string()),
    }
}

/// `getSettingsForURL` on the file in `config_dir`.
pub fn for_url(config_dir: &Path, link: &str) -> Option<HostSettings> {
    let host = url_host(link)?;
    for_host(&load(config_dir), &host).cloned()
}

impl HostSettings {
    /// `applyToHttpDownload`: each value that is set replaces the download's.
    pub fn apply(&self, source: &mut crate::add::Source, extra: &mut crate::extra::Extra) {
        if let Some(v) = &self.username {
            source.username = Some(v.clone());
        }
        if let Some(v) = &self.password {
            source.password = Some(v.clone());
        }
        if let Some(v) = &self.user_agent {
            source.user_agent = Some(v.clone());
        }
        if let Some(v) = self.thread_count {
            extra.threads = v;
        }
        if let Some(v) = self.speed_limit {
            extra.set_speed_limit(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_keeps_the_first_of_each_host() {
        let dir = std::env::temp_dir().join("atlas-per-host-save-test");
        let _ = std::fs::remove_dir_all(&dir);
        let list = [item("a.com"), item("  "), item("a.com"), item("b.com")];
        save(&dir, &list).unwrap();
        let text =
            std::fs::read_to_string(dir.join("options").join("perHostSettings.json")).unwrap();
        assert!(
            text.starts_with("[\n    {\n        \"host\": \"a.com\",\n        \"username\": null,")
        );
        assert_eq!(
            load(&dir)
                .iter()
                .map(|s| s.host.as_str())
                .collect::<Vec<_>>(),
            ["a.com", "b.com"]
        );
        save(&dir, &[]).unwrap();
        assert!(load(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn item(host: &str) -> HostSettings {
        HostSettings {
            host: host.into(),
            ..HostSettings::default()
        }
    }

    #[test]
    fn decodes_the_kotlin_file() {
        let list: Vec<HostSettings> = serde_json::from_str(
            r#"[{"host":"*.example.com","username":"u","threadCount":4,"speedLimit":2048,"x":1},{"host":"a.org"}]"#,
        )
        .unwrap();
        assert_eq!(list[0].username.as_deref(), Some("u"));
        assert_eq!(list[0].thread_count, Some(4));
        assert_eq!(list[0].speed_limit, Some(2048));
        assert_eq!(list[1], item("a.org"));
    }

    #[test]
    fn fewer_stars_first() {
        let list = vec![item("*.example.com"), item("cdn.example.com"), item("*")];
        assert_eq!(
            for_host(&list, "cdn.example.com").unwrap().host,
            "cdn.example.com"
        );
        assert_eq!(
            for_host(&list, "www.example.com").unwrap().host,
            "*.example.com"
        );
        assert_eq!(for_host(&list, "other.net").unwrap().host, "*");
        assert!(for_host(&[item("x.org")], "other.net").is_none());
    }

    #[test]
    fn whole_host_only() {
        assert!(host_matches("Example.com", "example.COM"));
        assert!(!host_matches("example.com", "example.com.evil.net"));
        assert!(!host_matches("example.com", "notexample.com"));
        assert!(host_matches("*.example.com", "a.b.example.com"));
        assert!(!host_matches("*.example.com", "example.com"));
        assert!(!host_matches("*.example.com", "a.example.com.evil.net"));
        assert!(host_matches("cdn*.example.com", "cdn12.example.com"));
        assert!(host_matches("a*b*c", "abc"));
        assert!(!host_matches("ab*ba", "aba"));
        assert!(host_matches("*", "anything"));
        assert!(!host_matches("", "anything"));
    }

    #[test]
    fn hosts_as_okhttp_gives_them() {
        assert_eq!(
            url_host("https://WWW.Example.com:8080/a").as_deref(),
            Some("www.example.com")
        );
        assert_eq!(url_host("http://[::1]/").as_deref(), Some("::1"));
        assert_eq!(url_host("ftp://example.com/").as_deref(), None);
        assert_eq!(url_host("not a url").as_deref(), None);
    }

    #[test]
    fn only_set_values_apply() {
        let mut s = item("h");
        s.user_agent = Some("UA".into());
        s.thread_count = Some(8);
        let mut source = crate::add::Source {
            username: Some("keep".into()),
            ..Default::default()
        };
        let mut extra = crate::extra::Extra::default();
        s.apply(&mut source, &mut extra);
        assert_eq!(source.username.as_deref(), Some("keep"));
        assert_eq!(source.user_agent.as_deref(), Some("UA"));
        assert_eq!((extra.threads, extra.speed_limit), (8, 0));
    }
}
