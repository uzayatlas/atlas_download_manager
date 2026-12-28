//! `config/options/dnsSettings.json` (`DnsSettings`: `mode` System or DnsOverHttps, `address`).
//! The settings window edits it; the engine resolves with the system DNS (DNS over HTTPS is
//! kept, not used yet).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

fn file(config: &Path) -> PathBuf {
    config.join("options").join("dnsSettings.json")
}

/// `(over_https, address)`.
pub fn read(config: &Path) -> (bool, String) {
    let v = std::fs::read_to_string(file(config))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .unwrap_or(Value::Null);
    (
        v["mode"].as_str() == Some("DnsOverHttps"),
        v["address"].as_str().unwrap_or_default().to_string(),
    )
}

/// `DNSOption.DnsOverHttps.isValid`: an https link.
pub fn can_save(over_https: bool, address: &str) -> bool {
    !over_https || (address.starts_with("https://") && crate::add::is_valid_url(address))
}

pub fn write(config: &Path, over_https: bool, address: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(config.join("options"))?;
    let v = json!({
        "mode": if over_https { "DnsOverHttps" } else { "System" },
        "address": address,
    });
    std::fs::write(file(config), v.to_string())
}

/// The describe line: the mode's name for the system DNS, else the address.
pub fn describe(config: &Path) -> String {
    match read(config) {
        (true, address) => address,
        _ => crate::tr::t("settings_dns_system").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join("atlas-dns-test");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(describe(&dir), "Sistem DNS'i");
        assert!(!can_save(true, "http://x.com/dns"));
        assert!(can_save(true, "https://dns.example/dns-query"));
        write(&dir, true, "https://dns.example/dns-query").unwrap();
        assert_eq!(read(&dir), (true, "https://dns.example/dns-query".into()));
    }
}
