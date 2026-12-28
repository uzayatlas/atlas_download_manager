//! The proxies Windows gives for a link: the system settings (`DesktopSystemProxySelectorProvider`)
//! and a PAC script (`AutoConfigurableProxyProviderForDesktop`). Kotlin uses `proxy-vole` with a
//! JavaScript engine of its own; here WinHTTP reads the settings and runs the script, as for the
//! other programs of the computer.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use url::{Host, Url};

/// Where the proxies of a link come from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    System,
    /// The http or https address of the script.
    Pac(String),
}

/// One way to a link; `Via` holds a proxy URL for reqwest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Hop {
    Direct,
    Via(String),
}

/// `getProxyStrategyFor` asks at each connection; the answers are kept this long (Kotlin: an
/// hour, so a changed script or network stays unseen for that time).
const KEEP: Duration = Duration::from_secs(5 * 60);
/// After a script that could not be read.
const KEEP_FAILED: Duration = Duration::from_secs(30);
const MOST_KEPT: usize = 100;

/// The Windows proxy settings of the user (`WinHttpGetIEProxyConfigForCurrentUser`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct SystemSettings {
    pub auto_detect: bool,
    pub script: Option<String>,
    pub proxy: Option<String>,
    pub bypass: Option<String>,
}

type Key = (Source, SystemSettings, String);
static KEPT: Mutex<Option<HashMap<Key, (Instant, Vec<Hop>)>>> = Mutex::new(None);

/// The ways to `link`, in the order to try them; never empty. Blocks while a script is read.
///
/// A script the user chose that cannot be read is an error: Kotlin goes direct then, past the
/// proxy the user set. The system settings fall back as Windows does (script, fixed proxy, none).
pub(crate) fn resolve(source: &Source, link: &Url) -> Result<Vec<Hop>, String> {
    let settings = match source {
        Source::System if is_loopback(link) => return Ok(vec![Hop::Direct]),
        Source::System => os::settings(),
        Source::Pac(_) => SystemSettings::default(),
    };
    // What a script may see: no name, password or fragment.
    let mut asked = link.clone();
    let _ = asked.set_username("");
    let _ = asked.set_password(None);
    asked.set_fragment(None);
    let key = (source.clone(), settings, asked.to_string());
    if let Some((until, hops)) = KEPT
        .lock()
        .expect("proxy answers")
        .get_or_insert_default()
        .get(&key)
        && *until > Instant::now()
    {
        return Ok(hops.clone());
    }
    let (hops, keep) = match source {
        Source::Pac(script) => (os::run_script(Some(script), asked.as_str())?, KEEP),
        Source::System => system(&key.1, &asked, os::run_script),
    };
    let mut kept = KEPT.lock().expect("proxy answers");
    let kept = kept.get_or_insert_default();
    if kept.len() >= MOST_KEPT {
        kept.clear();
    }
    kept.insert(key, (Instant::now() + keep, hops.clone()));
    Ok(hops)
}

/// Windows' order: automatic detection, the script, the fixed proxy. `run` gets the script's
/// address, or `None` to look for one in the network.
fn system(
    s: &SystemSettings,
    link: &Url,
    run: impl Fn(Option<&str>, &str) -> Result<Vec<Hop>, String>,
) -> (Vec<Hop>, Duration) {
    if s.auto_detect
        && let Ok(hops) = run(None, link.as_str())
    {
        return (hops, KEEP);
    }
    let mut keep = KEEP;
    if let Some(script) = &s.script {
        match run(Some(script), link.as_str()) {
            Ok(hops) => return (hops, KEEP),
            Err(_) => keep = KEEP_FAILED,
        }
    }
    let hop = match &s.proxy {
        Some(list) if !bypassed(s.bypass.as_deref().unwrap_or(""), link) => {
            fixed(list, link.scheme())
        }
        _ => Hop::Direct,
    };
    (vec![hop], keep)
}

/// `host:port` for every link, or `http=a:80;https=b:81;socks=c:1080`.
fn fixed(list: &str, scheme: &str) -> Hop {
    let entries = || {
        list.split(|c: char| c == ';' || c.is_whitespace())
            .filter(|e| !e.is_empty())
    };
    let of = |name: &str| {
        entries()
            .filter_map(|e| e.split_once('='))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    };
    let every = || entries().find(|e| !e.contains('='));
    match (of(scheme).or_else(every), of("socks")) {
        (Some(proxy), _) if proxy.contains("://") => Hop::Via(proxy.to_string()),
        (Some(proxy), _) => Hop::Via(format!("http://{proxy}")),
        (None, Some(proxy)) => {
            let host = proxy.rsplit("://").next().unwrap_or(proxy);
            Hop::Via(format!("socks5h://{host}"))
        }
        (None, None) => Hop::Direct,
    }
}

/// The exceptions of the fixed proxy: `*` is any text, `<local>` a name without a dot; an entry
/// may start with a scheme and end with a port.
fn bypassed(list: &str, link: &Url) -> bool {
    let host = link.host_str().unwrap_or("").to_ascii_lowercase();
    let port = link.port_or_known_default().unwrap_or(0);
    list.split(|c: char| c == ';' || c.is_whitespace())
        .filter(|e| !e.is_empty())
        .any(|entry| {
            let entry = entry.to_ascii_lowercase();
            if entry == "<local>" {
                return !host.contains(['.', ':']);
            }
            let entry = match entry.split_once("://") {
                Some((scheme, _)) if scheme != link.scheme() => return false,
                Some((_, rest)) => rest,
                None => &entry,
            };
            matches(entry, &host) || matches(entry, &format!("{host}:{port}"))
        })
}

/// The whole text against a pattern with `*`.
fn matches(pattern: &str, text: &str) -> bool {
    let Some((first, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(mut text) = text.strip_prefix(first) else {
        return false;
    };
    let mut pieces: Vec<&str> = rest.split('*').collect();
    let last = pieces.pop().unwrap_or("");
    for piece in pieces {
        match text.find(piece) {
            Some(at) => text = &text[at + piece.len()..],
            None => return false,
        }
    }
    text.ends_with(last)
}

/// This computer, which Windows never asks a proxy for.
fn is_loopback(link: &Url) -> bool {
    match link.host() {
        Some(Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

#[cfg(windows)]
mod os {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;
    use std::sync::mpsc::{Sender, channel};
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, GlobalFree};
    use windows_sys::Win32::Networking::WinHttp::*;
    use windows_sys::core::PWSTR;

    use super::{Hop, SystemSettings};

    /// Longer than WinHTTP waits for a script itself.
    const PATIENCE: Duration = Duration::from_secs(90);

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// # Safety
    /// `p` is null or a string that ends with a zero.
    unsafe fn text(p: PWSTR) -> Option<String> {
        if p.is_null() {
            return None;
        }
        let mut len = 0;
        // SAFETY: up to and with the zero, as the caller promises.
        let units = unsafe {
            while *p.add(len) != 0 {
                len += 1;
            }
            std::slice::from_raw_parts(p, len)
        };
        Some(String::from_utf16_lossy(units)).filter(|s| !s.trim().is_empty())
    }

    pub(super) fn settings() -> SystemSettings {
        let mut c = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
        // SAFETY: the call fills the struct with strings that are ours to free.
        unsafe {
            if WinHttpGetIEProxyConfigForCurrentUser(&mut c) == 0 {
                return SystemSettings::default();
            }
            let settings = SystemSettings {
                auto_detect: c.fAutoDetect != 0,
                script: text(c.lpszAutoConfigUrl),
                proxy: text(c.lpszProxy),
                bypass: text(c.lpszProxyBypass),
            };
            for p in [c.lpszAutoConfigUrl, c.lpszProxy, c.lpszProxyBypass] {
                if !p.is_null() {
                    GlobalFree(p.cast());
                }
            }
            settings
        }
    }

    /// The one WinHTTP session, 0 when there is none.
    fn session() -> usize {
        static SESSION: OnceLock<usize> = OnceLock::new();
        *SESSION.get_or_init(|| {
            // SAFETY: plain calls; the session lives as long as the program.
            unsafe {
                let session = WinHttpOpen(
                    null(),
                    WINHTTP_ACCESS_TYPE_NO_PROXY,
                    null(),
                    null(),
                    WINHTTP_FLAG_ASYNC,
                );
                if !session.is_null() {
                    WinHttpSetStatusCallback(
                        session,
                        Some(done),
                        WINHTTP_CALLBACK_FLAG_GETPROXYFORURL_COMPLETE
                            | WINHTTP_CALLBACK_FLAG_REQUEST_ERROR,
                        0,
                    );
                }
                session as usize
            }
        })
    }

    /// The end of a `WinHttpGetProxyForUrlEx`, called once for each that was pending: `context`
    /// is the boxed sender of its error code, 0 for success.
    unsafe extern "system" fn done(
        _: *mut c_void,
        context: usize,
        status: u32,
        info: *mut c_void,
        _: u32,
    ) {
        if context == 0 {
            return;
        }
        let code = match status {
            WINHTTP_CALLBACK_STATUS_GETPROXYFORURL_COMPLETE => 0,
            // SAFETY: this status comes with a `WINHTTP_ASYNC_RESULT`.
            WINHTTP_CALLBACK_STATUS_REQUEST_ERROR => unsafe {
                (*info.cast::<WINHTTP_ASYNC_RESULT>()).dwError
            },
            _ => return,
        };
        // SAFETY: `ask` gave the box away with the pending call.
        let sender = unsafe { Box::from_raw(context as *mut Sender<u32>) };
        let _ = sender.send(code);
    }

    struct Resolver(*mut c_void);

    impl Drop for Resolver {
        fn drop(&mut self) {
            // SAFETY: a handle of this struct only.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }

    /// `FindProxyForURL` of the script at `script`, or of the one the network announces.
    pub(super) fn run_script(script: Option<&str>, link: &str) -> Result<Vec<Hop>, String> {
        let result = match ask(script, link, false) {
            // The script's server wants the Windows account.
            Err(ERROR_WINHTTP_LOGIN_FAILURE) => ask(script, link, true),
            other => other,
        };
        result.map_err(|code| match code {
            ERROR_WINHTTP_UNABLE_TO_DOWNLOAD_SCRIPT => "it cannot be downloaded".into(),
            ERROR_WINHTTP_BAD_AUTO_PROXY_SCRIPT | ERROR_WINHTTP_SCRIPT_EXECUTION_ERROR => {
                "it has an error".into()
            }
            code => std::io::Error::from_raw_os_error(code as i32).to_string(),
        })
    }

    fn ask(script: Option<&str>, link: &str, log_on: bool) -> Result<Vec<Hop>, u32> {
        let script = script.map(wide);
        let link = wide(link);
        let options = WINHTTP_AUTOPROXY_OPTIONS {
            dwFlags: match script {
                Some(_) => WINHTTP_AUTOPROXY_CONFIG_URL,
                None => WINHTTP_AUTOPROXY_AUTO_DETECT,
            },
            dwAutoDetectFlags: match script {
                Some(_) => 0,
                None => WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A,
            },
            lpszAutoConfigUrl: script.as_ref().map_or(null(), |s| s.as_ptr()),
            fAutoLogonIfChallenged: i32::from(log_on),
            ..Default::default()
        };
        let session = session() as *const c_void;
        if session.is_null() {
            return Err(ERROR_WINHTTP_AUTO_PROXY_SERVICE_ERROR);
        }
        let mut handle = null_mut();
        // SAFETY: a live session and a place for the handle.
        let code = unsafe { WinHttpCreateProxyResolver(session, &mut handle) };
        if code != 0 {
            return Err(code);
        }
        let resolver = Resolver(handle);
        let (sender, receiver) = channel::<u32>();
        let context = Box::into_raw(Box::new(sender));
        // SAFETY: the strings outlive the call, which copies them; `done` takes the box.
        let code = unsafe {
            WinHttpGetProxyForUrlEx(resolver.0, link.as_ptr(), &options, context as usize)
        };
        if code != ERROR_IO_PENDING {
            // SAFETY: nothing is pending, so `done` never sees the box.
            drop(unsafe { Box::from_raw(context) });
            return Err(code);
        }
        match receiver.recv_timeout(PATIENCE) {
            Ok(0) => {}
            Ok(code) => return Err(code),
            Err(_) => return Err(ERROR_WINHTTP_TIMEOUT),
        }
        let mut result = WINHTTP_PROXY_RESULT::default();
        // SAFETY: the resolver has an answer; its entries are read before they are freed.
        unsafe {
            let code = WinHttpGetProxyResult(resolver.0, &mut result);
            if code != 0 {
                return Err(code);
            }
            let mut hops = Vec::new();
            if !result.pEntries.is_null() {
                for e in std::slice::from_raw_parts(result.pEntries, result.cEntries as usize) {
                    hops.push(hop(e));
                }
            }
            WinHttpFreeProxyResult(&mut result);
            if hops.is_empty() {
                hops.push(Hop::Direct);
            }
            Ok(hops)
        }
    }

    /// # Safety
    /// `e` is an entry of a result that is not freed yet.
    unsafe fn hop(e: &WINHTTP_PROXY_RESULT_ENTRY) -> Hop {
        // SAFETY: as the caller promises.
        let host = match unsafe { text(e.pwszProxy) } {
            Some(host) if e.fProxy != 0 && e.fBypass == 0 => host,
            _ => return Hop::Direct,
        };
        let scheme = match e.ProxyScheme {
            WINHTTP_INTERNET_SCHEME_SOCKS => "socks5h",
            WINHTTP_INTERNET_SCHEME_HTTPS => "https",
            _ => "http",
        };
        let host = crate::proxy::url_host(&host);
        Hop::Via(format!("{scheme}://{host}:{}", e.ProxyPort))
    }
}

/// Elsewhere `ProxyConfig::route` refuses these modes before they get here.
#[cfg(not(windows))]
mod os {
    use super::{Hop, SystemSettings};

    pub(super) fn settings() -> SystemSettings {
        SystemSettings::default()
    }

    pub(super) fn run_script(_: Option<&str>, _: &str) -> Result<Vec<Hop>, String> {
        Err("this system has no script runner".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn via(text: &str) -> Hop {
        Hop::Via(text.into())
    }

    #[test]
    fn fixed_proxies() {
        assert_eq!(fixed("p:80", "https"), via("http://p:80"));
        let each = "http=a:80;HTTPS=b:81;socks=c:1080";
        assert_eq!(fixed(each, "http"), via("http://a:80"));
        assert_eq!(fixed(each, "https"), via("http://b:81"));
        assert_eq!(fixed("socks=c:1080", "https"), via("socks5h://c:1080"));
        assert_eq!(fixed("http=a:80", "https"), Hop::Direct);
        assert_eq!(fixed("https://p:443", "http"), via("https://p:443"));
    }

    #[test]
    fn exceptions() {
        let list = "<local>;*.corp.example;192.168.*;https://only.tls;h.example:8080";
        let hit = |link| bypassed(list, &url(link));
        assert!(hit("http://printer/a"));
        assert!(hit("http://A.corp.example/a"));
        assert!(!hit("http://corp.example.org/a"));
        assert!(hit("http://192.168.1.5/a"));
        assert!(hit("https://only.tls/a"));
        assert!(!hit("http://only.tls/a"));
        assert!(hit("http://h.example:8080/a"));
        assert!(!hit("http://h.example/a"));
        assert!(!bypassed("", &url("http://printer/a")));
    }

    #[test]
    fn system_settings_in_the_order_of_windows() {
        let link = url("http://h.example/a");
        let s = SystemSettings {
            auto_detect: true,
            script: Some("http://s/p.pac".into()),
            proxy: Some("fixed:80".into()),
            bypass: None,
        };
        let detected = |script: Option<&str>, _: &str| match script {
            None => Ok(vec![via("http://detected:1")]),
            Some(_) => Ok(vec![via("http://script:1")]),
        };
        assert_eq!(system(&s, &link, detected).0, [via("http://detected:1")]);
        let no_network = |script: Option<&str>, _: &str| match script {
            None => Err(String::new()),
            Some(_) => Ok(vec![via("http://script:1"), Hop::Direct]),
        };
        assert_eq!(
            system(&s, &link, no_network).0,
            [via("http://script:1"), Hop::Direct]
        );
        let neither = |_: Option<&str>, _: &str| Err(String::new());
        assert_eq!(
            system(&s, &link, neither),
            (vec![via("http://fixed:80")], KEEP_FAILED)
        );
        assert_eq!(
            system(&SystemSettings::default(), &link, neither),
            (vec![Hop::Direct], KEEP)
        );
    }

    #[test]
    fn this_computer_needs_no_system_proxy() {
        for link in [
            "http://localhost:1/a",
            "http://127.0.0.1/a",
            "http://[::1]/a",
        ] {
            assert_eq!(resolve(&Source::System, &url(link)), Ok(vec![Hop::Direct]));
        }
        // Reads the real settings; what they are depends on the computer.
        let _ = os::settings();
    }
}
