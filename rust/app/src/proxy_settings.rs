//! `config/options/proxySettings.json` (`ProxyDatastoreStorage`, `ProxyData`): read once at
//! start. A file that is missing or does not decode gives the default, `Direct`.

use std::path::Path;

use atlas_engine::proxy::{ManualProxy, ProxyConfig, ProxyType};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProxyData {
    proxy_mode: Mode,
    proxy_with_rules: ProxyWithRules,
    pac: Pac,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mode {
    Direct,
    System,
    Manual,
    Pac,
}

#[derive(Deserialize)]
struct ProxyWithRules {
    proxy: Proxy,
    rules: Rules,
}

#[derive(Deserialize)]
struct Proxy {
    #[serde(rename = "type")]
    kind: Kind,
    host: String,
    port: i32,
    username: Option<String>,
    password: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Http,
    Socks,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rules {
    #[serde(rename = "excludeURLPatterns")]
    exclude_url_patterns: Vec<String>,
}

#[derive(Deserialize)]
struct Pac {
    uri: String,
}

pub fn load(config: &Path) -> ProxyConfig {
    std::fs::read_to_string(config.join("options/proxySettings.json"))
        .ok()
        .and_then(|text| parse(&text))
        .unwrap_or_default()
}

fn parse(text: &str) -> Option<ProxyConfig> {
    let data: ProxyData = serde_json::from_str(text).ok()?;
    Some(match data.proxy_mode {
        Mode::Direct => ProxyConfig::Direct,
        Mode::System => ProxyConfig::System,
        Mode::Pac => ProxyConfig::Pac(data.pac.uri),
        Mode::Manual => {
            let p = data.proxy_with_rules.proxy;
            ProxyConfig::Manual(ManualProxy {
                kind: match p.kind {
                    Kind::Http => ProxyType::Http,
                    Kind::Socks => ProxyType::Socks,
                },
                host: p.host,
                // `InetSocketAddress` refuses a port outside 0..=65535.
                port: u16::try_from(p.port).ok()?,
                username: p.username,
                password: p.password,
                exclude_url_patterns: data.proxy_with_rules.rules.exclude_url_patterns,
            })
        }
    })
}

/// What the proxy dialog edits (`ProxyEditState`): mode 0 direct, 1 system, 2 manual, 3 PAC;
/// type 0 HTTP, 1 SOCKS.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub mode: i32,
    pub kind: i32,
    pub host: String,
    pub port: i32,
    pub use_auth: bool,
    pub username: String,
    pub password: String,
    /// `excludeURLPatterns` joined by spaces.
    pub excludes: String,
    pub pac: String,
}

impl Default for Edit {
    /// `ProxyData.default()`: direct, an HTTP proxy at `127.0.0.1:8080`.
    fn default() -> Self {
        Edit {
            mode: 0,
            kind: 0,
            host: "127.0.0.1".into(),
            port: 8080,
            use_auth: false,
            username: String::new(),
            password: String::new(),
            excludes: String::new(),
            pac: String::new(),
        }
    }
}

fn file(config: &Path) -> std::path::PathBuf {
    config.join("options").join("proxySettings.json")
}

/// The saved data as the dialog shows it.
pub fn read_edit(config: &Path) -> Edit {
    let Some(v) = std::fs::read_to_string(file(config))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    else {
        return Edit::default();
    };
    let p = &v["proxyWithRules"]["proxy"];
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    Edit {
        mode: match v["proxyMode"].as_str() {
            Some("system") => 1,
            Some("manual") => 2,
            Some("pac") => 3,
            _ => 0,
        },
        kind: i32::from(p["type"].as_str() == Some("socks")),
        host: text(&p["host"]),
        port: p["port"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .unwrap_or(8080),
        use_auth: !p["username"].is_null(),
        username: text(&p["username"]),
        password: text(&p["password"]),
        excludes: v["proxyWithRules"]["rules"]["excludeURLPatterns"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default(),
        pac: text(&v["pac"]["uri"]),
    }
}

/// `canSave`: a manual proxy needs a host, PAC a valid link.
pub fn can_save(e: &Edit) -> bool {
    match e.mode {
        2 => !e.host.trim().is_empty(),
        3 => crate::add::is_valid_url(&e.pac),
        _ => true,
    }
}

/// `save`: written as `ProxyData` (pretty JSON, 4 spaces).
pub fn save_edit(config: &Path, e: &Edit) -> std::io::Result<()> {
    const MODES: [&str; 4] = ["direct", "system", "manual", "pac"];
    let auth = |s: &str| {
        if e.use_auth && !s.is_empty() {
            serde_json::Value::String(s.to_string())
        } else {
            serde_json::Value::Null
        }
    };
    let value = serde_json::json!({
        "proxyMode": MODES[e.mode.clamp(0, 3) as usize],
        "proxyWithRules": {
            "proxy": {
                "type": if e.kind == 1 { "socks" } else { "http" },
                "host": e.host.trim(),
                "port": e.port,
                "username": auth(&e.username),
                "password": auth(&e.password),
            },
            "rules": {
                "excludeURLPatterns": e.excludes.split(' ').map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>(),
            },
        },
        "pac": { "uri": e.pac },
    });
    std::fs::create_dir_all(config.join("options"))?;
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, formatter);
    serde::Serialize::serialize(&value, &mut ser).map_err(std::io::Error::other)?;
    std::fs::write(file(config), out)
}

/// The describe line of the proxy setting.
pub fn describe(config: &Path) -> String {
    let e = read_edit(config);
    match e.mode {
        1 => crate::tr::t("settings_use_proxy_describe_system_proxy").into(),
        2 => crate::tr::tf(
            "settings_use_proxy_describe_manual_proxy",
            &[(
                "value",
                &format!(
                    "{} {}:{}",
                    if e.kind == 1 { "SOCKS" } else { "HTTP" },
                    e.host,
                    e.port
                ),
            )],
        ),
        3 => crate::tr::tf(
            "settings_use_proxy_describe_pac_proxy",
            &[("value", &e.pac)],
        ),
        _ => crate::tr::t("settings_use_proxy_describe_no_proxy").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANUAL: &str = r#"{
    "proxyMode": "manual",
    "proxyWithRules": {
        "proxy": {
            "type": "http",
            "host": "10.0.0.1",
            "port": 3128,
            "username": "u",
            "password": null
        },
        "rules": {
            "excludeURLPatterns": [
                "*.local*"
            ]
        }
    },
    "pac": {
        "uri": "http://localhost/some.pac"
    }
}"#;

    #[test]
    fn reads_the_kotlin_file() {
        assert_eq!(
            parse(MANUAL),
            Some(ProxyConfig::Manual(ManualProxy {
                kind: ProxyType::Http,
                host: "10.0.0.1".into(),
                port: 3128,
                username: Some("u".into()),
                password: None,
                exclude_url_patterns: vec!["*.local*".into()],
            }))
        );
        let pac = MANUAL.replace("\"manual\"", "\"pac\"");
        assert_eq!(
            parse(&pac),
            Some(ProxyConfig::Pac("http://localhost/some.pac".into()))
        );
        assert_eq!(
            parse(&MANUAL.replace("\"manual\"", "\"system\"")),
            Some(ProxyConfig::System)
        );
        assert_eq!(parse("{}"), None);
        assert_eq!(load(Path::new("Z:\\does-not-exist")), ProxyConfig::Direct);
    }

    #[test]
    fn edits_round_trip() {
        let dir = std::env::temp_dir().join("atlas-proxy-edit-test");
        let _ = std::fs::remove_dir_all(&dir);
        let e = Edit {
            mode: 2,
            kind: 1,
            host: " 10.0.0.2 ".into(),
            port: 1080,
            use_auth: true,
            username: "u".into(),
            excludes: "a.com  *.local".into(),
            ..Edit::default()
        };
        save_edit(&dir, &e).unwrap();
        let back = read_edit(&dir);
        assert_eq!(
            (back.mode, back.kind, back.host.as_str(), back.port),
            (2, 1, "10.0.0.2", 1080)
        );
        assert_eq!(
            (
                back.username.as_str(),
                back.password.as_str(),
                back.excludes.as_str()
            ),
            ("u", "", "a.com *.local")
        );
        assert!(matches!(load(&dir), ProxyConfig::Manual(_)));
        assert_eq!(
            describe(&dir),
            "Özel proxy kullanılacak: \"SOCKS 10.0.0.2:1080\""
        );
    }
}
