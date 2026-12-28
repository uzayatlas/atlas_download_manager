//! `DownloadErrorMapperRegistry`: the reason the windows show for a failed link check or
//! download (title, description, suggestion), in the order of
//! `DownloadErrorMapperRegistryFactory` (Turkish texts of `tr_TR.properties`). The engine has
//! no Java exception classes, so the kind is read from its `DownloadError` and, for network
//! failures, from the text of the I/O error; `throwableName` is the Kotlin class it stands for.

use atlas_engine::DownloadError;
use atlas_engine::http::ResponseInfo;
use serde::Serialize;

/// `DownloadErrorReason`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reason {
    pub title: String,
    pub description: String,
    pub suggestion: String,
    pub throwable_name: String,
    pub throwable_message: Option<String>,
}

/// The kinds the mappers tell apart.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Http(u16),
    UnknownHost,
    WebPage,
    Reset,
    Destination,
    NoSpace { required: i64, available: i64 },
    ETag,
    Size,
    ResumeChanged,
    Timeout,
    Ssl,
    Default,
}

/// `lastErrorReason` of a link check: the failure, or the status of an answer that is not a
/// success (`unsuccessFullException`); `None` for a success.
pub fn check_error(result: &Result<ResponseInfo, DownloadError>) -> Option<DownloadError> {
    match result {
        Ok(info) => info.expect_success().err(),
        Err(e) => Some(e.clone()),
    }
}

/// `lastErrorReason.title` of a link check.
pub fn check_error_title(result: &Result<ResponseInfo, DownloadError>) -> Option<&'static str> {
    check_error(result).map(|e| texts(kind(actual(&e))).0)
}

/// `TooManyErrorException` is read through to its cause (`findActualDownloadErrorCause`).
fn actual(error: &DownloadError) -> &DownloadError {
    match error {
        DownloadError::TooManyErrors(cause) => actual(cause),
        e => e,
    }
}

fn kind(error: &DownloadError) -> Kind {
    use DownloadError::*;
    match error {
        Response { code, .. } => Kind::Http(*code),
        GotAWebPage => Kind::WebPage,
        ETagChanged { .. } => Kind::ETag,
        LengthChanged { .. } => Kind::Size,
        ServerResumeSupportChanged => Kind::ResumeChanged,
        PrepareDestinationFailed(m) => no_space(m).unwrap_or(Kind::Destination),
        Network(m) | Io(m) => io_kind(m),
        _ => Kind::Default,
    }
}

/// `NoSpaceInStorageException`, read from its text (`check_space` of the engine). Kotlin has the
/// texts for it but never shows them: it asks the mapper of the wrapping exception first.
fn no_space(message: &str) -> Option<Kind> {
    let (required, available) = message
        .strip_prefix("No space available required=")?
        .split_once(" , available=")?;
    Some(Kind::NoSpace {
        required: required.parse().ok()?,
        available: available.parse().ok()?,
    })
}

/// `UnknownHostException`, `ConnectionReset`, `SocketTimeoutException` and the TLS failures,
/// told apart by the text reqwest and the OS give them; the rest is the default.
fn io_kind(message: &str) -> Kind {
    let m = message.to_ascii_lowercase();
    if m.contains("dns error")
        || m.contains("failed to lookup address")
        || m.contains("no such host")
    {
        Kind::UnknownHost
    } else if m.contains("timed out") || m.contains("timeout") {
        Kind::Timeout
    } else if m.contains("connection reset") || m.contains("forcibly closed") {
        Kind::Reset
    } else if m.contains("certificate") || m.contains("tls") || m.contains("ssl") {
        Kind::Ssl
    } else {
        Kind::Default
    }
}

/// `throwable::class.qualifiedName` of the Kotlin exception an error stands for.
fn class_name(error: &DownloadError) -> &'static str {
    use DownloadError::*;
    match error {
        Response { .. } => "ir.amirab.downloader.exception.UnSuccessfulResponseException",
        GotAWebPage => "ir.amirab.downloader.exception.FileChangedException.GotAWebPage",
        LengthChanged { .. } => {
            "ir.amirab.downloader.exception.FileChangedException.LengthChangedException"
        }
        ETagChanged { .. } => {
            "ir.amirab.downloader.exception.FileChangedException.ETagChangedException"
        }
        ServerResumeSupportChanged => {
            "ir.amirab.downloader.exception.ServerResumeSupportChangeException"
        }
        ServerPartMismatch { .. } => {
            "ir.amirab.downloader.exception.ServerPartIsNotTheSameAsWeExpectException"
        }
        PrepareDestinationFailed(_) => {
            "ir.amirab.downloader.exception.PrepareDestinationFailedException"
        }
        DestinationWrite(_) => "ir.amirab.downloader.exception.DestinationWriteException",
        BadHls(_) => "ir.amirab.downloader.downloaditem.hls.BadHLSResponseException",
        UnsupportedHls(_) => "java.lang.UnsupportedOperationException",
        PartTooManyErrors(_) => "ir.amirab.downloader.exception.PartTooManyErrorException",
        TooManyErrors(_) => "ir.amirab.downloader.exception.TooManyErrorException",
        Cancelled => "kotlinx.coroutines.CancellationException",
        Network(m) | Io(m) => match io_kind(m) {
            Kind::UnknownHost => "java.net.UnknownHostException",
            Kind::Timeout => "java.net.SocketTimeoutException",
            Kind::Reset => "java.net.SocketException",
            Kind::Ssl => "javax.net.ssl.SSLHandshakeException",
            _ => "java.io.IOException",
        },
        UnsupportedProxy(_) | ProxyScript(_) => "java.io.IOException",
        Other(_) => "java.lang.IllegalStateException",
    }
}

fn simple_name(error: &DownloadError) -> &'static str {
    let name = class_name(error);
    name.rsplit('.').next().unwrap_or(name)
}

/// Title, description and suggestion of a kind; the description may hold `{{...}}` arguments.
fn texts(kind: Kind) -> (&'static str, &'static str, &'static str) {
    match kind {
        Kind::Http(401) => (
            crate::tr::t("download_error_reason_http_401_title"),
            crate::tr::t("download_error_reason_http_401_description"),
            crate::tr::t("download_error_reason_http_401_suggestion"),
        ),
        Kind::Http(403) => (
            crate::tr::t("download_error_reason_http_403_title"),
            crate::tr::t("download_error_reason_http_403_description"),
            crate::tr::t("download_error_reason_http_403_suggestion"),
        ),
        Kind::Http(404) => (
            crate::tr::t("download_error_reason_http_404_title"),
            crate::tr::t("download_error_reason_http_404_description"),
            crate::tr::t("download_error_reason_http_404_suggestion"),
        ),
        Kind::Http(407) => (
            crate::tr::t("download_error_reason_http_407_title"),
            crate::tr::t("download_error_reason_http_407_description"),
            crate::tr::t("download_error_reason_http_407_suggestion"),
        ),
        Kind::Http(429) => (
            crate::tr::t("download_error_reason_http_429_title"),
            crate::tr::t("download_error_reason_http_429_description"),
            crate::tr::t("download_error_reason_http_429_suggestion"),
        ),
        Kind::Http(400..=499) => (
            crate::tr::t("download_error_reason_http_4xx_title"),
            crate::tr::t("download_error_reason_http_4xx_description"),
            crate::tr::t("download_error_reason_http_4xx_suggestion"),
        ),
        Kind::Http(503) => (
            crate::tr::t("download_error_reason_http_503_title"),
            crate::tr::t("download_error_reason_http_503_description"),
            crate::tr::t("download_error_reason_http_503_suggestion"),
        ),
        Kind::Http(500..=599) => (
            crate::tr::t("download_error_reason_http_5xx_title"),
            crate::tr::t("download_error_reason_http_5xx_description"),
            crate::tr::t("download_error_reason_http_5xx_suggestion"),
        ),
        Kind::Http(_) => (
            crate::tr::t("download_error_reason_http_default_title"),
            crate::tr::t("download_error_reason_http_default_description"),
            crate::tr::t("download_error_reason_http_default_suggestion"),
        ),
        Kind::UnknownHost => (
            crate::tr::t("download_error_reason_unknown_host_title"),
            crate::tr::t("download_error_reason_unknown_host_description"),
            crate::tr::t("download_error_reason_unknown_host_suggestion"),
        ),
        Kind::WebPage => (
            crate::tr::t("download_error_reason_changed_web_title"),
            crate::tr::t("download_error_reason_changed_web_description"),
            crate::tr::t("download_error_reason_changed_web_suggestion"),
        ),
        Kind::Reset => (
            crate::tr::t("download_error_reason_connection_reset_title"),
            crate::tr::t("download_error_reason_connection_reset_description"),
            crate::tr::t("download_error_reason_connection_reset_suggestion"),
        ),
        Kind::Destination => (
            crate::tr::t("download_error_reason_destination_title"),
            crate::tr::t("download_error_reason_destination_description"),
            crate::tr::t("download_error_reason_destination_suggestion"),
        ),
        Kind::NoSpace { .. } => (
            crate::tr::t("download_error_reason_no_space_title"),
            crate::tr::t("download_error_reason_no_space_description"),
            crate::tr::t("download_error_reason_no_space_suggestion"),
        ),
        Kind::ETag => (
            crate::tr::t("download_error_reason_changed_etag_title"),
            crate::tr::t("download_error_reason_changed_etag_description"),
            crate::tr::t("download_error_reason_changed_etag_suggestion"),
        ),
        Kind::Size => (
            crate::tr::t("download_error_reason_changed_size_title"),
            crate::tr::t("download_error_reason_changed_size_description"),
            crate::tr::t("download_error_reason_changed_size_suggestion"),
        ),
        Kind::ResumeChanged => (
            crate::tr::t("download_error_reason_server_resume_change_title"),
            crate::tr::t("download_error_reason_server_resume_change_description"),
            crate::tr::t("download_error_reason_server_resume_change_suggestion"),
        ),
        Kind::Timeout => (
            crate::tr::t("download_error_reason_timeout_title"),
            crate::tr::t("download_error_reason_timeout_description"),
            crate::tr::t("download_error_reason_timeout_suggestion"),
        ),
        Kind::Ssl => (
            crate::tr::t("download_error_reason_ssl_verification_failed_title"),
            crate::tr::t("download_error_reason_ssl_verification_failed_description"),
            crate::tr::t("download_error_reason_ssl_verification_failed_suggestion"),
        ),
        Kind::Default => (
            crate::tr::t("download_error_reason_default_title"),
            crate::tr::t("download_error_reason_default_description"),
            crate::tr::t("download_error_reason_default_suggestion"),
        ),
    }
}

/// `localizedMessage`, `Bilinmiyor` when there is none.
fn message_or_unknown(message: &str) -> String {
    if message.is_empty() {
        crate::tr::t("unknown").to_string()
    } else {
        message.to_string()
    }
}

/// `getReason(throwable)`; `None` for a normal stop.
pub fn reason(error: &DownloadError) -> Option<Reason> {
    let error = actual(error);
    if matches!(error, DownloadError::Cancelled) {
        return None;
    }
    let kind = kind(error);
    let (title, description, suggestion) = texts(kind);
    let size = |n: i64| crate::ui::human_size(n);
    let args: Vec<(&str, String)> = match (kind, error) {
        (Kind::Http(_), DownloadError::Response { code, message }) => {
            vec![
                ("statusCode", code.to_string()),
                ("statusMessage", message.clone()),
            ]
        }
        (Kind::ETag, DownloadError::ETagChanged { old, new }) => {
            vec![("oldETag", old.clone()), ("newETag", new.clone())]
        }
        (Kind::Size, DownloadError::LengthChanged { old, new }) => {
            vec![("oldSize", size(*old)), ("newSize", size(*new))]
        }
        (Kind::NoSpace { required, available }, _) => vec![
            ("required", size(required)),
            ("available", size(available)),
        ],
        // The cause of `PrepareDestinationFailedException`: the engine keeps its text only.
        (Kind::Destination, DownloadError::PrepareDestinationFailed(m)) => vec![
            ("exceptionName", "IOException".to_string()),
            ("exceptionMessage", message_or_unknown(m)),
        ],
        _ => vec![
            ("exceptionName", simple_name(error).to_string()),
            ("exceptionMessage", message_or_unknown(&error.to_string())),
        ],
    };
    let mut description = description.to_string();
    for (name, value) in args {
        description = description.replace(&format!("{{{{{name}}}}}"), &value);
    }
    let message = error.to_string();
    Some(Reason {
        title: title.to_string(),
        description,
        suggestion: suggestion.to_string(),
        throwable_name: class_name(error).to_string(),
        throwable_message: (!message.is_empty()).then_some(message),
    })
}

/// `DownloadErrorComponent.onRequestCopyToClipboard`: the link and the reason as JSON.
pub fn clipboard_text(link: &str, reason: &Reason) -> String {
    #[derive(Serialize)]
    struct ClipboardData<'a> {
        link: &'a str,
        reason: &'a Reason,
    }
    serde_json::to_string(&ClipboardData { link, reason }).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(e: DownloadError) -> String {
        reason(&e).map(|r| r.title).unwrap_or_default()
    }

    #[test]
    fn titles() {
        let http = |code| DownloadError::Response {
            code,
            message: "Not Found".into(),
        };
        assert_eq!(title(http(404)), "Dosya Bulunamadı");
        assert_eq!(title(http(418)), "İstek Başarısız Oldu");
        assert_eq!(title(http(502)), "Sunucu Hatası");
        assert_eq!(title(http(302)), "İndirme Başarısız Oldu");
        assert_eq!(
            title(DownloadError::TooManyErrors(Box::new(http(403)))),
            "Erişim Engellendi"
        );
        assert_eq!(
            title(DownloadError::Network(
                "error sending request: dns error: failed to lookup address information".into()
            )),
            "Sunucu Bulunamadı"
        );
        assert_eq!(
            title(DownloadError::Network("connection refused".into())),
            "Bir Şeyler Ters Gitti"
        );
        assert_eq!(reason(&DownloadError::Cancelled), None);
    }

    #[test]
    fn a_full_disk_says_how_much_is_missing() {
        let r = reason(&DownloadError::PrepareDestinationFailed(
            "No space available required=2048 , available=1024".into(),
        ))
        .unwrap();
        assert_eq!(r.title, "Yetersiz Disk Alanı");
        assert!(r.description.contains("2 KiB") && r.description.contains("1 KiB"));
        assert!(!r.description.contains("{{"));
        let other = DownloadError::PrepareDestinationFailed("Access is denied".into());
        assert_ne!(title(other), "Yetersiz Disk Alanı");
    }

    #[test]
    fn descriptions() {
        let r = reason(&DownloadError::Response {
            code: 302,
            message: "Found".into(),
        })
        .unwrap();
        assert_eq!(
            r.description,
            "Sunucu beklenmeyen bir yanıt kodu döndürdü: 302 - Found"
        );
        assert_eq!(
            r.throwable_name,
            "ir.amirab.downloader.exception.UnSuccessfulResponseException"
        );
        assert_eq!(r.throwable_message.as_deref(), Some("302 | Found"));
        let r = reason(&DownloadError::Other("boom".into())).unwrap();
        assert!(
            r.description
                .ends_with("Hata: IllegalStateException\nDetay: boom")
        );
        let r = reason(&DownloadError::LengthChanged {
            old: 1024,
            new: 2048,
        })
        .unwrap();
        assert!(
            r.description
                .ends_with("Önceki boyut: 1 KiB\nGüncel boyut: 2 KiB")
        );
        let json = clipboard_text("http://x/a", &r);
        assert!(
            json.starts_with(r#"{"link":"http://x/a","reason":{"title":"Dosya Boyutu Değişti""#)
        );
        assert!(json.contains(r#""throwableName":"ir.amirab.downloader.exception.FileChangedException.LengthChangedException""#));
    }
}
