//! Error kinds of the engine. Each kind stands for one Kotlin exception class of
//! `downloader/core` (`exception/`, `ExceptionUtils`), because the retry rules branch on them.
//! ADR-007: the text may differ from Kotlin, the kind may not.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    /// `CancellationException`: a normal stop. Ends in `Paused`, never retried.
    Cancelled,
    /// `UnknownHostException`, `SocketException`, `SocketTimeoutException`.
    Network(String),
    /// Any other `IOException`, such as a body that ends early.
    Io(String),
    /// `UnSuccessfulResponseException`: a status outside 200..299.
    Response { code: u16, message: String },
    /// `FileChangedException.GotAWebPage` (critical).
    GotAWebPage,
    /// `FileChangedException.LengthChangedException` (critical).
    LengthChanged { old: i64, new: i64 },
    /// `FileChangedException.ETagChangedException` (critical).
    ETagChanged { old: String, new: String },
    /// `ServerResumeSupportChangeException` (not critical).
    ServerResumeSupportChanged,
    /// `ServerPartIsNotTheSameAsWeExpectException` (not critical).
    ServerPartMismatch {
        start: u64,
        end: Option<u64>,
        expected: Option<u64>,
        actual: Option<u64>,
    },
    /// `PrepareDestinationFailedException` (critical).
    PrepareDestinationFailed(String),
    /// `DestinationWriteException` (critical).
    DestinationWrite(String),
    /// `BadHLSResponseException` (an `IOException`).
    BadHls(String),
    /// `UnsupportedOperationException` thrown for HLS playlists the engine cannot handle.
    UnsupportedHls(String),
    /// `PartTooManyErrorException`.
    PartTooManyErrors(Box<DownloadError>),
    /// `TooManyErrorException`: the job gave up after its retries.
    TooManyErrors(Box<DownloadError>),
    /// A proxy setting that cannot be followed (an address that is none; the system proxy and PAC
    /// outside Windows). Not a Kotlin class: critical, so the download stops instead of going past
    /// the proxy.
    UnsupportedProxy(String),
    /// The PAC script of the settings gave no answer. Kotlin goes direct then; here the download
    /// tries again, as after another `IOException`.
    ProxyScript(String),
    /// Anything else (`IllegalArgumentException`, ...).
    Other(String),
}

impl DownloadError {
    /// `Some(critical)` for a `DownloadValidationException`, `None` for other exceptions.
    pub fn validation_critical(&self) -> Option<bool> {
        use DownloadError::*;
        match self {
            GotAWebPage
            | LengthChanged { .. }
            | ETagChanged { .. }
            | PrepareDestinationFailed(_)
            | DestinationWrite(_)
            | UnsupportedProxy(_) => Some(true),
            ServerResumeSupportChanged | ServerPartMismatch { .. } => Some(false),
            _ => None,
        }
    }

    pub fn is_critical(&self) -> bool {
        self.validation_critical() == Some(true)
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, DownloadError::Cancelled)
    }

    pub fn is_network(&self) -> bool {
        matches!(self, DownloadError::Network(_))
    }

    pub fn is_response(&self) -> bool {
        matches!(self, DownloadError::Response { .. })
    }

    pub(crate) fn from_reqwest(e: reqwest::Error) -> Self {
        // A TLS failure is an `SSLHandshakeException` in Kotlin: an `IOException`, not a
        // network error, so the first try is retried instead of stopping at once.
        if is_tls_error(&e) {
            return DownloadError::Io(e.to_string());
        }
        if e.is_connect() || e.is_timeout() {
            DownloadError::Network(e.to_string())
        } else {
            DownloadError::Io(e.to_string())
        }
    }
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use DownloadError::*;
        match self {
            Cancelled => write!(f, "cancelled"),
            Network(m) | Io(m) | Other(m) => write!(f, "{m}"),
            Response { code, message } => write!(f, "{code} | {message}"),
            GotAWebPage => write!(f, "link is a webpage"),
            LengthChanged { old, new } => write!(
                f,
                "File size changed since last download! last time was {old} now it's {new}"
            ),
            ETagChanged { old, new } => write!(
                f,
                "File content changed since last download! last time was {old} now it's {new}"
            ),
            ServerResumeSupportChanged => write!(
                f,
                "Server resume support changed, please restart the download manually"
            ),
            ServerPartMismatch {
                start,
                end,
                expected,
                actual,
            } => write!(
                f,
                "Response Length not match.expecting '{}',but we got '{}',requested range is range is {start}-{}",
                opt(expected),
                opt(actual),
                opt(end)
            ),
            PrepareDestinationFailed(m) => write!(f, "Problem in preparing output: {m}"),
            UnsupportedProxy(what) => write!(f, "Downloading through {what} is not possible"),
            ProxyScript(m) => write!(f, "The proxy script (PAC) gave no proxy: {m}"),
            DestinationWrite(m) => {
                write!(f, "There is a problem when writing to the destination: {m}")
            }
            BadHls(m) | UnsupportedHls(m) => write!(f, "{m}"),
            PartTooManyErrors(e) => write!(f, "this part have too many errors: {e}"),
            TooManyErrors(e) => write!(
                f,
                "Download is stopped because all parts exceeds max retries: {e}"
            ),
        }
    }
}

fn is_tls_error(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(e);
    while let Some(err) = next {
        if err.downcast_ref::<rustls::Error>().is_some() {
            return true;
        }
        // `io::Error::source` skips the error it wraps (hyper-rustls wraps twice), so step
        // into the wrapped error itself.
        next = match err.downcast_ref::<std::io::Error>().and_then(|io| io.get_ref()) {
            Some(inner) => Some(inner as &(dyn std::error::Error + 'static)),
            None => err.source(),
        };
    }
    false
}

fn opt(v: &Option<u64>) -> String {
    v.map_or_else(|| "null".to_string(), |v| v.to_string())
}

impl std::error::Error for DownloadError {}

/// Why `add` refused a new download (`require` in `DownloadManager.addDownload`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddError {
    InvalidLink(String),
    InvalidFolder(String),
    InvalidName(String),
}

impl fmt::Display for AddError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // `HttpDownloadCredentials.validate`: Kotlin does not name the link.
            AddError::InvalidLink(_) => write!(f, "url is not valid"),
            AddError::InvalidFolder(d) => write!(f, "folder of new download is not valid: {d}"),
            AddError::InvalidName(n) => write!(f, "name of new download is not valid: {n}"),
        }
    }
}

impl std::error::Error for AddError {}

/// Why `Engine::edit` changed nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    NotFound,
    InvalidLink(String),
    InvalidName(String),
    /// `moveOutput`: the output file or its `.part` file could not be moved.
    Move(String),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::NotFound => write!(f, "download not found"),
            EditError::InvalidLink(_) => write!(f, "url is not valid"),
            EditError::InvalidName(n) => write!(f, "name of download is not valid: {n}"),
            EditError::Move(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for EditError {}
