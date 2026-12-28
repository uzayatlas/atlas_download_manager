//! Proxy settings (`ProxyStrategy`, `ProxyManager`, `OkHttpHttpDownloaderClient.applyProxy`).
//!
//! `Direct` uses no proxy (and, unlike reqwest's default, not the `HTTP_PROXY` variables:
//! OkHttp does not read them). `Manual` sends every link through the proxy unless one of the
//! exclude patterns matches it (`wildcardMatch`). An HTTP proxy with a user name gets
//! `Proxy-Authorization: Basic`.
//!
//! A SOCKS proxy is version 5 and gets the host names (OkHttp leaves them unresolved for it).
//! The system proxy and a PAC script are asked per link (`auto_proxy`), on Windows only; a PAC
//! address that is not a URL is direct, as in Kotlin.
//!
//! What cannot be followed is refused instead of going direct, so a download never leaves past a
//! proxy the user set.

use std::sync::{Arc, RwLock};

use crate::auto_proxy::Source;

/// `ProxyType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyType {
    Http,
    Socks,
}

/// `Proxy` with its `ProxyRules`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualProxy {
    pub kind: ProxyType,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub exclude_url_patterns: Vec<String>,
}

/// `ProxyData` by its `ProxyMode`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ProxyConfig {
    #[default]
    Direct,
    System,
    Manual(ManualProxy),
    Pac(String),
}

/// What a link goes through (`ProxyStrategy`, resolved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Route {
    Direct,
    /// `http://[user:pass@]host:port` or `socks5h://...`, for reqwest.
    Via(String),
    /// Each link of the way asks for its proxies (`auto_proxy::resolve`).
    Auto(Source),
    Unsupported(String),
}

/// `wildcardMatch`: `*` is any text, the rest is literal, ASCII letters match either case
/// (`RegexOption.IGNORE_CASE` without `UNICODE_CASE`), and the pattern may match anywhere in
/// the input (`containsMatchIn`).
pub fn wildcard_match(pattern: &str, input: &str) -> bool {
    let input = input.to_ascii_lowercase();
    let mut at = 0;
    for piece in pattern.to_ascii_lowercase().split('*') {
        match input[at..].find(piece) {
            Some(i) => at += i + piece.len(),
            None => return false,
        }
    }
    true
}

/// `HttpUrlUtils.isValidUrl`: an http or https URL.
fn is_valid_url(text: &str) -> bool {
    url::Url::parse(text).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

/// A host as it stands in a URL: an IPv6 address in brackets.
pub(crate) fn url_host(host: &str) -> String {
    let host = host.trim();
    if host.parse::<std::net::Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

fn auto(source: Source) -> Route {
    if cfg!(windows) {
        Route::Auto(source)
    } else {
        Route::Unsupported("the system's proxy settings".into())
    }
}

impl ProxyConfig {
    /// `getProxyStrategyFor(url)`.
    pub(crate) fn route(&self, link: &str) -> Route {
        match self {
            ProxyConfig::Direct => Route::Direct,
            ProxyConfig::System => auto(Source::System),
            ProxyConfig::Pac(uri) if is_valid_url(uri) => auto(Source::Pac(uri.clone())),
            ProxyConfig::Pac(_) => Route::Direct,
            ProxyConfig::Manual(p) => {
                if p.exclude_url_patterns
                    .iter()
                    .any(|pat| wildcard_match(pat, link))
                {
                    return Route::Direct;
                }
                let scheme = match p.kind {
                    ProxyType::Socks => "socks5h",
                    ProxyType::Http => "http",
                };
                let address = format!("{scheme}://{}:{}", url_host(&p.host), p.port);
                let Ok(mut u) = url::Url::parse(&address) else {
                    return Route::Unsupported(format!("the proxy \"{}\"", p.host));
                };
                if let Some(user) = &p.username {
                    // `Credentials.basic(username, password.orEmpty())`.
                    let _ = u.set_username(user);
                    let _ = u.set_password(Some(p.password.as_deref().unwrap_or("")));
                    return Route::Via(u.to_string());
                }
                Route::Via(address)
            }
        }
    }
}

/// The settings every request reads, changed by `Engine::set_proxy`.
pub(crate) type Shared = Arc<RwLock<ProxyConfig>>;

#[cfg(test)]
mod tests {
    use super::*;

    fn manual(kind: ProxyType, user: Option<&str>, excludes: &[&str]) -> ProxyConfig {
        ProxyConfig::Manual(ManualProxy {
            kind,
            host: "127.0.0.1".into(),
            port: 2080,
            username: user.map(str::to_string),
            password: None,
            exclude_url_patterns: excludes.iter().map(|s| s.to_string()).collect(),
        })
    }

    #[test]
    fn wildcards_like_kotlin() {
        assert!(wildcard_match("example.com", "https://EXAMPLE.com/a"));
        assert!(wildcard_match(
            "*.example.com/*",
            "https://cdn.example.com/a"
        ));
        assert!(wildcard_match("http*bin", "http://h/x.bin?q"));
        assert!(!wildcard_match("ftp*", "http://h/x"));
        assert!(wildcard_match("", "anything"));
        // The dot is literal.
        assert!(!wildcard_match("a.c", "abc"));
    }

    #[test]
    fn routes() {
        assert_eq!(ProxyConfig::Direct.route("http://h/a"), Route::Direct);
        assert_eq!(
            manual(ProxyType::Http, None, &[]).route("http://h/a"),
            Route::Via("http://127.0.0.1:2080".into())
        );
        assert_eq!(
            manual(ProxyType::Http, Some("u"), &[]).route("http://h/a"),
            // An empty password leaves no `:`; reqwest still sends `u:`.
            Route::Via("http://u@127.0.0.1:2080/".into())
        );
        assert_eq!(
            manual(ProxyType::Http, None, &["h/a"]).route("http://h/a"),
            Route::Direct
        );
        assert_eq!(
            manual(ProxyType::Socks, None, &[]).route("http://h/a"),
            Route::Via("socks5h://127.0.0.1:2080".into())
        );
        assert_eq!(
            manual(ProxyType::Socks, None, &["h"]).route("http://h/a"),
            Route::Direct
        );
        assert_eq!(
            ProxyConfig::Pac("not a url".into()).route("http://h/a"),
            Route::Direct
        );
        let script = "http://localhost/some.pac";
        assert_eq!(
            ProxyConfig::Pac(script.into()).route("http://h/a"),
            auto(Source::Pac(script.into()))
        );
        assert_eq!(
            ProxyConfig::System.route("http://h/a"),
            auto(Source::System)
        );
        // An address that is no URL must not end in a direct connection.
        let at = |host: &str| {
            let ProxyConfig::Manual(mut p) = manual(ProxyType::Http, None, &[]) else {
                unreachable!()
            };
            p.host = host.into();
            ProxyConfig::Manual(p).route("http://h/a")
        };
        assert_eq!(at("::1"), Route::Via("http://[::1]:2080".into()));
        assert!(matches!(at("not a host"), Route::Unsupported(_)));
    }
}
