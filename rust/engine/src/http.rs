//! HTTP access: `HttpDownloaderClient`, `OkHttpHttpDownloaderClient` and `HttpResponseInfo`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::header::{
    ACCEPT_ENCODING, AUTHORIZATION, COOKIE, HeaderMap, HeaderName, HeaderValue, LOCATION, RANGE, USER_AGENT,
};

use crate::auto_proxy::{Hop, Source};
use crate::error::DownloadError;
use crate::proxy::Route;

/// `UserAgent.DEFAULT_USER_AGENT`.
pub const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

/// What a request needs: the link and the extra headers of the download.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Credentials {
    pub link: String,
    pub headers: BTreeMap<String, String>,
    pub user_agent: Option<String>,
    /// The page the link came from; kept with the download, not sent.
    pub download_page: Option<String>,
    /// HTTP basic authentication, sent when both are not blank.
    pub username: Option<String>,
    pub password: Option<String>,
}

impl Credentials {
    pub fn new(link: impl Into<String>) -> Self {
        Credentials {
            link: link.into(),
            ..Default::default()
        }
    }
}

#[derive(Clone)]
pub struct Client {
    /// The client without a proxy (`Direct`, and links a rule excludes).
    direct: reqwest::Client,
    /// The other clients, by what they go through.
    others: Arc<Mutex<HashMap<Way, reqwest::Client>>>,
    /// Proxies of a list that did not answer, and when (`ProxyListFallbackSelector`).
    silent: Arc<Mutex<HashMap<String, Instant>>>,
    ignore_certificates: bool,
    default_user_agent: String,
    proxy: crate::proxy::Shared,
}

/// The proxy URL, `None` for a direct connection, and whether the client follows redirects.
type Way = (Option<String>, bool);

/// OkHttp follows up to 20 redirects; reqwest's default policy stops at 10.
const MAX_REDIRECTS: usize = 20;
/// Settings and scripts name few proxies: this many clients are one per proxy, not a leak.
const MOST_CLIENTS: usize = 16;
/// How long a proxy that did not answer is tried after the others.
const SILENT_FOR: Duration = Duration::from_secs(10 * 60);

/// TLS: rustls with the Mozilla roots (`webpki-roots`), the nearest match to the JDK's own
/// `cacerts` that OkHttp's platform trust manager uses; HTTP/1.1 only, as the Kotlin client.
/// `ignore_certificates` skips both the chain and the host name check, as Kotlin's
/// `ToggleableTrustManager` and `AppHostNameVerifier` do together.
/// A proxy URL reqwest does not take is an error, never a direct connection.
fn build(ignore_certificates: bool, (proxy, redirects): &Way) -> Result<reqwest::Client, DownloadError> {
    let builder = reqwest::Client::builder()
        .redirect(if *redirects {
            reqwest::redirect::Policy::limited(MAX_REDIRECTS)
        } else {
            reqwest::redirect::Policy::none()
        })
        .use_rustls_tls()
        .danger_accept_invalid_certs(ignore_certificates);
    // Never the `HTTP_PROXY` variables reqwest reads by default: OkHttp does not.
    let builder = match proxy {
        Some(p) => builder.proxy(
            // The address may hold a password: it stays out of the message.
            reqwest::Proxy::all(p).map_err(|_| DownloadError::UnsupportedProxy("this proxy address".into()))?,
        ),
        None => builder.no_proxy(),
    };
    Ok(builder.build().expect("reqwest client"))
}

impl Client {
    /// `applyProxy`: the client is picked per link from `proxy`, which `Engine::set_proxy`
    /// changes. reqwest's own per-request proxy hook sees the host only, not the whole link the
    /// exclude patterns match, so the choice is made here.
    pub fn new(default_user_agent: &str, ignore_certificates: bool, proxy: crate::proxy::Shared) -> Self {
        Client {
            direct: build(ignore_certificates, &(None, true)).expect("no proxy"),
            others: Arc::default(),
            silent: Arc::default(),
            ignore_certificates,
            default_user_agent: default_user_agent.to_string(),
            proxy,
        }
    }

    fn client_of(&self, way: Way) -> Result<reqwest::Client, DownloadError> {
        let mut others = self.others.lock().expect("clients lock");
        if let Some(client) = others.get(&way) {
            return Ok(client.clone());
        }
        let client = build(self.ignore_certificates, &way)?;
        if others.len() >= MOST_CLIENTS {
            others.clear();
        }
        others.insert(way, client.clone());
        Ok(client)
    }

    /// Sends the GET through the proxy of the settings.
    async fn send(&self, link: &str, headers: HeaderMap) -> Result<reqwest::Response, DownloadError> {
        let route = self.proxy.read().expect("proxy lock").route(link);
        let client = match route {
            Route::Direct => self.direct.clone(),
            Route::Via(proxy) => self.client_of((Some(proxy), true))?,
            Route::Auto(source) => return self.send_auto(source, link, headers).await,
            Route::Unsupported(what) => return Err(DownloadError::UnsupportedProxy(what)),
        };
        client
            .get(link)
            .headers(headers)
            .send()
            .await
            .map_err(DownloadError::from_reqwest)
    }

    /// A `ProxySelector` is asked again for the target of each redirect, so the redirects are
    /// followed here.
    async fn send_auto(
        &self,
        source: Source,
        link: &str,
        mut headers: HeaderMap,
    ) -> Result<reqwest::Response, DownloadError> {
        let mut url = url::Url::parse(link).map_err(|e| DownloadError::Other(e.to_string()))?;
        for _ in 0..=MAX_REDIRECTS {
            let (asked, target) = (source.clone(), url.clone());
            let hops = tokio::task::spawn_blocking(move || crate::auto_proxy::resolve(&asked, &target))
                .await
                .map_err(|e| DownloadError::Other(e.to_string()))?
                .map_err(DownloadError::ProxyScript)?;
            let response = self.send_by(hops, &url, &headers).await?;
            let Some(next) = redirect_of(&response, &url) else {
                return Ok(response);
            };
            // Another server gets none of the first one's secrets.
            let server = |u: &url::Url| (u.host_str().map(str::to_string), u.port_or_known_default());
            if server(&next) != server(&url) {
                headers.remove(AUTHORIZATION);
                headers.remove(COOKIE);
            }
            url = next;
        }
        Err(DownloadError::Io(format!("Too many follow-up requests: {}", MAX_REDIRECTS + 1)))
    }

    /// The first way that connects; proxies that did not answer lately come last.
    async fn send_by(
        &self,
        mut hops: Vec<Hop>,
        url: &url::Url,
        headers: &HeaderMap,
    ) -> Result<reqwest::Response, DownloadError> {
        {
            let mut silent = self.silent.lock().expect("silent lock");
            silent.retain(|_, at| at.elapsed() < SILENT_FOR);
            hops.sort_by_key(|h| matches!(h, Hop::Via(p) if silent.contains_key(p)));
        }
        let mut last = DownloadError::Other("no way to the server".into());
        for hop in hops {
            let proxy = match hop {
                Hop::Direct => None,
                Hop::Via(proxy) => Some(proxy),
            };
            let client = self.client_of((proxy.clone(), false))?;
            match client.get(url.clone()).headers(headers.clone()).send().await {
                Ok(response) => return Ok(response),
                Err(e) => {
                    let unreachable = e.is_connect();
                    last = DownloadError::from_reqwest(e);
                    // A refused certificate is not the proxy's fault.
                    if !unreachable || !last.is_network() {
                        break;
                    }
                    if let Some(proxy) = proxy {
                        self.silent.lock().expect("silent lock").insert(proxy, Instant::now());
                    }
                }
            }
        }
        Err(last)
    }

    /// `newCall` + `actualConnect`: a GET, with `Range: bytes=start-end` when `start` is set.
    pub async fn connect(
        &self,
        credentials: &Credentials,
        start: Option<u64>,
        end: Option<u64>,
    ) -> Result<(reqwest::Response, ResponseInfo), DownloadError> {
        let mut headers = HeaderMap::new();
        if credentials.user_agent.is_none() {
            headers.insert(USER_AGENT, value(&self.default_user_agent));
        }
        for (k, v) in &credentials.headers {
            // OkHttp manages Host itself, and a copied Host breaks redirects.
            if k.eq_ignore_ascii_case("host") {
                continue;
            }
            if let (Ok(name), Ok(v)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                headers.insert(name, v);
            }
        }
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        // After the download's own headers, so it replaces an `Authorization` among them.
        if let (Some(user), Some(pass)) = (&credentials.username, &credentials.password)
            && !user.trim().is_empty()
            && !pass.trim().is_empty()
        {
            headers.insert(AUTHORIZATION, value(&basic_auth(user, pass)));
        }
        if let Some(ua) = &credentials.user_agent {
            headers.insert(USER_AGENT, value(ua));
        }
        if let Some(start) = start {
            let range = match end {
                Some(end) => format!("bytes={start}-{end}"),
                None => format!("bytes={start}-"),
            };
            headers.insert(RANGE, value(&range));
        }
        let response = self.send(&credentials.link, headers).await?;
        let info = ResponseInfo::from_response(&response);
        Ok((response, info))
    }

    /// `head` (which is a GET whose body is dropped, as in Kotlin).
    pub async fn head(
        &self,
        credentials: &Credentials,
        start: Option<u64>,
        end: Option<u64>,
    ) -> Result<ResponseInfo, DownloadError> {
        self.connect(credentials, start, end).await.map(|(_, info)| info)
    }

    /// `HttpDownloaderClient.test`: ask for bytes 0-255 and keep the answer if it is a success
    /// whose total length is not 256; otherwise (or on any error) ask again without a range.
    pub async fn test(&self, credentials: &Credentials) -> Result<ResponseInfo, DownloadError> {
        if let Ok(info) = self.head(credentials, Some(0), Some(255)).await
            && info.is_successful()
            && info.total_length() != Some(256)
        {
            return Ok(info);
        }
        self.head(credentials, None, None).await
    }
}

/// Where a redirect leads: an http or https link.
fn redirect_of(response: &reqwest::Response, from: &url::Url) -> Option<url::Url> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = response.headers().get(LOCATION)?;
    let next = from.join(&String::from_utf8_lossy(location.as_bytes())).ok()?;
    matches!(next.scheme(), "http" | "https").then_some(next)
}

fn value(s: &str) -> HeaderValue {
    HeaderValue::from_str(s).unwrap_or_else(|_| HeaderValue::from_static(""))
}

/// OkHttp `Credentials.basic(username, password)`: `Basic ` and the base64 of `user:pass` in
/// ISO-8859-1, where a character outside it becomes `?`.
pub(crate) fn basic_auth(username: &str, password: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = format!("{username}:{password}")
        .chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
        .collect();
    let mut out = String::from("Basic ");
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `HttpResponseInfo`.
#[derive(Debug, Clone)]
pub struct ResponseInfo {
    pub status: u16,
    pub message: String,
    /// The URL after redirects.
    pub request_url: String,
    /// Lower-case names; a repeated header keeps its last value (Kotlin `associate`).
    pub headers: BTreeMap<String, String>,
}

/// `ContentRangeValue`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentRange {
    pub range: Option<(u64, u64)>,
    pub full_size: Option<u64>,
}

impl ResponseInfo {
    fn from_response(r: &reqwest::Response) -> Self {
        let mut headers = BTreeMap::new();
        for (k, v) in r.headers() {
            headers.insert(
                k.as_str().to_ascii_lowercase(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            );
        }
        ResponseInfo {
            status: r.status().as_u16(),
            message: r.status().canonical_reason().unwrap_or("").to_string(),
            request_url: r.url().to_string(),
            headers,
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    pub fn is_successful(&self) -> bool {
        (200..=299).contains(&self.status)
    }

    pub fn content_length(&self) -> Option<u64> {
        self.header("content-length")?.trim().parse().ok()
    }

    pub fn is_partial(&self) -> bool {
        self.status == 206
    }

    /// `getContentRange`.
    pub fn content_range(&self) -> Option<ContentRange> {
        parse_content_range(self.header("content-range")?)
    }

    /// The length of the whole file, also for a partial answer; only with `Content-Length`.
    pub fn total_length(&self) -> Option<u64> {
        let length = self.content_length()?;
        if self.is_partial() {
            Some(
                self.content_range()
                    .and_then(|r| r.full_size)
                    .unwrap_or(length),
            )
        } else {
            Some(length)
        }
    }

    pub fn resume_support(&self) -> bool {
        self.is_partial()
            && self.content_length().is_some()
            && self.content_range().and_then(|r| r.full_size).is_some()
    }

    pub fn is_web_page(&self) -> bool {
        self.header("content-type")
            .unwrap_or("")
            .to_ascii_lowercase()
            .contains("text/html")
    }

    /// `requireBasicAuth`: a 401 whose `WWW-Authenticate` names `basic`.
    pub fn require_basic_auth(&self) -> bool {
        self.status == 401
            && self
                .header("www-authenticate")
                .is_some_and(|v| v.to_ascii_lowercase().contains("basic"))
    }

    /// `HttpResponseInfo.fileName`: the name of `Content-Disposition`, else the one of the final
    /// URL; a web page gets the `html` extension. `None` when that leaves nothing.
    pub fn file_name(&self) -> Option<String> {
        let name = self
            .header("content-disposition")
            .and_then(crate::names::file_name_from_content_disposition)
            .or_else(|| crate::names::extract_name_from_link(&self.request_url))
            .unwrap_or_default();
        let name = if self.is_web_page() {
            crate::names::replace_extension(&name, "html")
        } else {
            name
        };
        Some(name).filter(|n| !n.is_empty())
    }

    pub fn etag(&self) -> Option<&str> {
        self.header("etag")
    }

    pub fn last_modified(&self) -> Option<&str> {
        self.header("last-modified")
    }

    /// `expectSuccess`.
    pub fn expect_success(&self) -> Result<(), DownloadError> {
        if self.is_successful() {
            Ok(())
        } else {
            Err(DownloadError::Response {
                code: self.status,
                message: self.message.clone(),
            })
        }
    }
}

pub fn parse_content_range(value: &str) -> Option<ContentRange> {
    let actual = value.strip_prefix("bytes ").unwrap_or(value);
    if actual.trim().is_empty() {
        return None;
    }
    let mut it = actual.split('/');
    let range_str = it.next()?;
    let size_str = it.next()?;
    let range = if range_str != "*" {
        let nums: Vec<&str> = range_str.split('-').collect();
        let a = nums.first()?.parse::<u64>().ok()?;
        let b = nums.get(1)?.parse::<u64>().ok()?;
        Some((a, b))
    } else {
        None
    };
    let full_size = if size_str != "*" {
        Some(size_str.parse::<u64>().ok()?)
    } else {
        None
    };
    Some(ContentRange { range, full_size })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_auth_like_okhttp() {
        assert_eq!(basic_auth("Aladdin", "open sesame"), "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
        assert_eq!(basic_auth("a", "b"), "Basic YTpi");
        assert_eq!(basic_auth("ab", "c"), "Basic YWI6Yw==");
        // ISO-8859-1: `\u{fc}` is one byte, `\u{15f}` becomes `?`.
        assert_eq!(basic_auth("\u{fc}", "\u{15f}"), "Basic /Do/");
    }

    #[test]
    fn content_range() {
        assert_eq!(
            parse_content_range("bytes 0-255/1000"),
            Some(ContentRange {
                range: Some((0, 255)),
                full_size: Some(1000)
            })
        );
        assert_eq!(
            parse_content_range("bytes */1000"),
            Some(ContentRange {
                range: None,
                full_size: Some(1000)
            })
        );
        assert_eq!(
            parse_content_range("0-1/*"),
            Some(ContentRange {
                range: Some((0, 1)),
                full_size: None
            })
        );
        assert_eq!(parse_content_range("bytes 0-1/x"), None);
        assert_eq!(parse_content_range("bytes 0-1"), None);
    }
}
