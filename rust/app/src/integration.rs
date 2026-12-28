//! The browser integration API (`integration/server`: `Endpoints.kt`, `IntegrationHandlerImp`),
//! and the settings it reads (`AppSettingsModel`: `apiEnabled`, `apiPort`, `apiAuthKey`,
//! `apiAuthEnabled`, `defaultDownloadFolder`).
//!
//! The routes are answered by `units::atlas_engine` through the context `main` installs here:
//! the engine the CLI also drives, so there is one engine (not one per entry point).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use atlas_engine::Engine;
use atlas_engine::queue::QueueManager;
use serde::Deserialize;
use serde_json::Value;

use crate::ipc::{self, AddFailure, AddRequest};
use crate::original::Original;

/// `apiPort` when it is not set, as the Atlas extension has it.
pub const DEFAULT_PORT: u16 = 15152;

/// The integration part of `config/appSettings.json` (`createSchemaBasedDatastore`).
///
/// Each key falls back to its default on its own when it is missing or of the wrong type
/// (`S.boolean().catch(...)`); a file that is not a JSON object gives every default. Kotlin
/// replaces a corrupted file with the defaults; the port only reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub api_enabled: bool,
    pub api_port: u16,
    /// `apiAuthKey.takeIf { ApiKeyUtil.isValidKey(it) }`: `None` when blank. When the file has
    /// no key, Kotlin makes a random one for the run (`ApiKeyUtil.generateKey()`) that no
    /// client knows; `None` refuses every key the same way.
    pub api_key: Option<String>,
    /// `apiAuthEnabled`: `/add`, `/queues` and `/ping` need the key too.
    pub api_key_enforced: bool,
    pub default_download_folder: PathBuf,
    /// Bytes per second for all downloads together; 0 is no limit.
    pub global_speed_limit: i64,
    /// The limit while the computer is in use (`EnabledWhenBessy`, `usage.rs`); `None` in the
    /// other modes.
    pub busy_speed_limit: Option<i64>,
    /// `maxConcurrentDownloads` (`S.int()`, 3 when missing or not a number): how many
    /// downloads the user starts run at once; 0 or less is no limit.
    pub max_concurrent_downloads: i32,
    /// `useCategoryByDefault` (true by default): the add window turns the category on when
    /// the file has one.
    pub use_category_by_default: bool,
    /// `blockAddWhenLoading` (true by default): no adding while the link is checked.
    pub block_add_when_loading: bool,
    /// `showDownloadProgressDialog` (true): a download the user starts shows its progress.
    pub show_progress_dialog: bool,
    /// `showDownloadCompletionDialog` (true): a finished download shows the completion window.
    pub show_completion_dialog: bool,
    /// `deletePartialFileOnDownloadCancellation` (false): İptal of the progress window resets.
    pub delete_partial_on_cancel: bool,
    /// `extractArchivesOnFinish` (false, not in Kotlin): a finished archive is unpacked.
    pub extract_archives: bool,
}

impl Settings {
    pub fn load(config: &Path) -> Self {
        let text = std::fs::read_to_string(config.join("appSettings.json")).unwrap_or_default();
        Self::parse(&text)
    }

    fn parse(text: &str) -> Self {
        let object = serde_json::from_str::<Value>(text).ok();
        let get = |key: &str| object.as_ref().and_then(|o| o.get(key));
        let speed_mode = get("useSpeedLimit").and_then(Value::as_str);
        let speed_limit = get("speedLimit")
            .and_then(Value::as_i64)
            .filter(|l| *l >= 1)
            .unwrap_or(256 * 1024);
        Settings {
            api_enabled: get("apiEnabled").and_then(Value::as_bool).unwrap_or(true),
            // `S.int().range(0, 65000)`.
            api_port: get("apiPort")
                .and_then(Value::as_i64)
                .filter(|p| (0..=65000).contains(p))
                .and_then(|p| u16::try_from(p).ok())
                .unwrap_or(DEFAULT_PORT),
            api_key: get("apiAuthKey")
                .and_then(Value::as_str)
                .filter(|k| !k.trim().is_empty())
                .map(str::to_string),
            api_key_enforced: get("apiAuthEnabled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            default_download_folder: get("defaultDownloadFolder")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(crate::paths::default_download_folder),
            // `BaseAppRepository`: `useSpeedLimit` (`SpeedLimitMode`) and `speedLimit`
            // (`S.long().min(1)`, 256 KiB by default) give `limitGlobalSpeed`. `EnabledWhenBessy`
            // starts without a limit (`stateIn(..., false)`); `usage.rs` turns it on and off.
            global_speed_limit: if speed_mode == Some("Enabled") {
                speed_limit
            } else {
                0
            },
            busy_speed_limit: (speed_mode == Some("EnabledWhenBessy")).then_some(speed_limit),
            max_concurrent_downloads: get("maxConcurrentDownloads")
                .and_then(Value::as_i64)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(3),
            use_category_by_default: get("useCategoryByDefault")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            block_add_when_loading: get("blockAddWhenLoading")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            show_progress_dialog: get("showDownloadProgressDialog")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            show_completion_dialog: get("showDownloadCompletionDialog")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            delete_partial_on_cancel: get("deletePartialFileOnDownloadCancellation")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            extract_archives: get("extractArchivesOnFinish")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
}

/// What the routes need from the running app.
pub struct Context {
    pub engine: Engine,
    pub queues: std::sync::Arc<QueueManager>,
    pub categories: std::sync::Arc<crate::categories::CategoryManager>,
    pub manual: std::sync::Arc<atlas_engine::manual::ManualQueue>,
    /// Read again when the settings window changes a key (`reload_settings`).
    pub settings: std::sync::RwLock<Settings>,
    /// Answers what only the Kotlin GUI can do yet (`/add` with downloads in it).
    pub original: Original,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

/// `appRepository.saveLocation` once "remember as default" changed it in this run.
static SAVE_LOCATION: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

/// `appRepository.saveLocation`: the default download folder, the read setting unless it was
/// changed since.
pub fn save_location(read: &Path) -> PathBuf {
    SAVE_LOCATION
        .read()
        .ok()
        .and_then(|s| s.clone())
        .unwrap_or_else(|| read.to_path_buf())
}

/// `appRepository.saveLocation.value = folder`: in memory and in `config/appSettings.json`
/// (`defaultDownloadFolder`), the other keys kept.
pub fn set_save_location(config: &Path, folder: &str) -> std::io::Result<()> {
    if let Ok(mut s) = SAVE_LOCATION.write() {
        *s = Some(PathBuf::from(folder));
    }
    write_save_location(config, folder)
}

fn write_save_location(config: &Path, folder: &str) -> std::io::Result<()> {
    let file = config.join("appSettings.json");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let mut object = match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(o)) => o,
        _ => serde_json::Map::new(),
    };
    object.insert("defaultDownloadFolder".into(), Value::String(folder.into()));
    std::fs::create_dir_all(config)?;
    std::fs::write(&file, pretty(&Value::Object(object)))
}

pub fn install(context: Context) {
    // INFALLIBLE: `main` installs the context once, before serving.
    assert!(
        CONTEXT.set(context).is_ok(),
        "integration context installed twice"
    );
}

pub fn context() -> &'static Context {
    // INFALLIBLE: `main` installs the context before the router serves a request.
    CONTEXT.get().expect("integration context not installed")
}

impl Context {
    /// The settings as last read.
    pub fn settings(&self) -> Settings {
        match self.settings.read() {
            Ok(s) => s.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }
}

/// Reads `config/appSettings.json` again for the routes (the API key and its switch).
pub fn reload_settings(config: &Path) {
    if let Some(ctx) = CONTEXT.get() {
        let fresh = Settings::load(config);
        match ctx.settings.write() {
            Ok(mut s) => *s = fresh,
            Err(poisoned) => *poisoned.into_inner() = fresh,
        }
    }
}

/// `authenticate(AuthOptional)` (skipped unless `apiAuthEnabled`) and `authenticate(AuthRequired)`:
/// the `X-Api-Key` header must equal the saved key.
pub fn authorized(settings: &Settings, key: Option<&[u8]>, required: bool) -> bool {
    if !required && !settings.api_key_enforced {
        return true;
    }
    match (key, settings.api_key.as_deref()) {
        (Some(given), Some(saved)) => given == saved.as_bytes(),
        _ => false,
    }
}

/// `listQueues`: `ApiQueueModel` (id and name) of every queue, in `getAll` order.
pub fn queues_json(queues: &[atlas_engine::queue::QueueModel]) -> String {
    let list: Vec<Value> = queues
        .iter()
        .map(|q| serde_json::json!({ "id": q.id, "name": q.name }))
        .collect();
    pretty(&Value::Array(list))
}

/// `Json { prettyPrint = true }`: four spaces.
pub fn pretty(value: &Value) -> String {
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    serde::Serialize::serialize(value, &mut serializer)
        .expect("INFALLIBLE: a JSON value always serializes");
    String::from_utf8(out).expect("INFALLIBLE: serde_json writes UTF-8")
}

/// `IDownloadCredentialsFromIntegration`: class discriminator `type`, unknown keys ignored, and
/// the `defaultDeserializer` of the app's `Json`: any other type, or none, is `http`.
#[derive(Debug, Clone)]
pub enum Source {
    Http(SourceFields),
    Hls(SourceFields),
}

impl<'de> Deserialize<'de> for Source {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(d)?;
        let hls = value.get("type").and_then(Value::as_str) == Some("hls");
        let fields = object::<SourceFields>(value, if hls { "hls" } else { "http" })
            .map_err(serde::de::Error::custom)?;
        Ok(if hls {
            Source::Hls(fields)
        } else {
            Source::Http(fields)
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceFields {
    pub link: String,
    pub headers: Option<std::collections::BTreeMap<String, String>>,
    pub download_page: Option<String>,
    pub suggested_name: Option<String>,
}

impl Source {
    pub fn fields(&self) -> &SourceFields {
        match self {
            Source::Http(f) | Source::Hls(f) => f,
        }
    }
}

/// `AddDownloadOptionsFromIntegration`.
#[derive(Debug, Clone, Default)]
pub struct AddOptions {
    pub silent_add: bool,
    pub silent_start: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddOptionsFields {
    #[serde(default)]
    silent_add: bool,
    #[serde(default)]
    silent_start: bool,
}

impl<'de> Deserialize<'de> for AddOptions {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = object::<AddOptionsFields>(Value::deserialize(d)?, OPTIONS_NAME)
            .map_err(serde::de::Error::custom)?;
        Ok(AddOptions {
            silent_add: f.silent_add,
            silent_start: f.silent_start,
        })
    }
}

const ADD_NAME: &str = "com.atlasdownloadmanager.integration.model.AddDownloadsFromIntegration";
const OPTIONS_NAME: &str =
    "com.atlasdownloadmanager.integration.model.AddDownloadOptionsFromIntegration";
const TASK_NAME: &str = "com.atlasdownloadmanager.integration.model.NewDownloadTask";

/// `AddDownloadsFromIntegration`.
#[derive(Debug, Clone, Deserialize)]
pub struct AddDownloads {
    pub items: Vec<Source>,
    #[serde(default)]
    pub options: AddOptions,
}

/// `HttpDownloadCredentialsFromIntegration` (serial name `http`), an item of the old body of
/// `/add`: a bare list.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyItem {
    link: String,
    headers: Option<std::collections::BTreeMap<String, String>>,
    download_page: Option<String>,
    suggested_name: Option<String>,
}

/// `NewDownloadTask`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewDownloadTask {
    pub download_source: Source,
    pub folder: Option<String>,
    pub name: Option<String>,
    pub queue_id: Option<i64>,
    pub category_id: Option<i64>,
    #[serde(default)]
    pub start_download: bool,
    #[serde(default)]
    pub start_queue: bool,
}

/// A class decoded from a JSON object, as kotlinx does: anything else is refused (serde would
/// take an array as the fields in order), and a missing field gets the text of
/// `MissingFieldException`.
fn object<T: for<'de> Deserialize<'de>>(value: Value, serial_name: &str) -> Result<T, String> {
    if !value.is_object() {
        return Err(format!(
            "Expected JsonObject, but had {value} as the serialized body of {serial_name}"
        ));
    }
    serde_json::from_value(value).map_err(|e| {
        let text = e.to_string();
        match text
            .strip_prefix("missing field `")
            .and_then(|f| f.strip_suffix('`'))
        {
            Some(field) => format!(
                "Field '{field}' is required for type with serial name '{serial_name}', but it was missing"
            ),
            None => text,
        }
    })
}

/// The body without the whitespace kotlinx skips.
fn trimmed(body: &str) -> &str {
    body.trim_start_matches([' ', '\n', '\r', '\t'])
}

/// `json.decodeFromString<T>` for a class: one JSON value, nothing after it, an object. Parsing
/// to a tree first lets a repeated key keep its last value, as the Kotlin decoder does.
fn decode<T: for<'de> Deserialize<'de>>(body: &str, serial_name: &str) -> Result<T, String> {
    if !trimmed(body).starts_with('{') {
        return Err(decoding_error(body, '{', "object", None));
    }
    let value = serde_json::from_str::<Value>(body)
        .map_err(|e| decoding_error(body, '{', "object", Some(e.to_string())))?;
    object(value, serial_name).map_err(|e| format!("{e} at path: $"))
}

/// `AddDownloadsFromIntegration.createFromRequest`: the object, or else the old bare list.
/// `Ok(n)` is the number of downloads in the request; `Err` is the text Ktor answers with 500.
#[cfg(test)]
pub fn parse_add(body: &str) -> Result<usize, String> {
    add_items(body).map(|(items, _)| items.len())
}

/// `json.decodeFromString<AddDownloadsFromIntegration>`, the payload of the native messaging host.
pub fn add_request(body: &str) -> Result<(Vec<Source>, AddOptions), String> {
    decode::<AddDownloads>(body, ADD_NAME).map(|request| (request.items, request.options))
}

/// The downloads and options of a `/add` body: `AddDownloadsFromIntegration`, or the old bare
/// list of HTTP items.
pub fn add_items(body: &str) -> Result<(Vec<Source>, AddOptions), String> {
    if let Ok(request) = add_request(body) {
        return Ok(request);
    }
    if !trimmed(body).starts_with('[') {
        return Err(decoding_error(body, '[', "array", None));
    }
    let list = match serde_json::from_str::<Value>(body) {
        Ok(Value::Array(list)) => list,
        Ok(_) => return Err(decoding_error(body, '[', "array", None)),
        Err(e) => return Err(decoding_error(body, '[', "array", Some(e.to_string()))),
    };
    let mut items = Vec::with_capacity(list.len());
    for (i, item) in list.iter().enumerate() {
        let legacy = object::<LegacyItem>(item.clone(), "http")
            .map_err(|e| format!("{e} at path: $[{i}]"))?;
        items.push(Source::Http(SourceFields {
            link: legacy.link,
            headers: legacy.headers,
            download_page: legacy.download_page,
            suggested_name: legacy.suggested_name,
        }));
    }
    Ok((items, AddOptions::default()))
}

/// `json.decodeFromString<NewDownloadTask>`; `Err` is the text Ktor answers with 500.
pub fn parse_task(body: &str) -> Result<NewDownloadTask, String> {
    decode::<NewDownloadTask>(body, TASK_NAME)
}

/// The message of kotlinx.serialization's `JsonDecodingException`. When the first token is
/// not the one expected the text is Kotlin's, word for word
/// (`AbstractJsonLexer.consumeNextToken`); other errors keep serde's text (ADR-007).
fn decoding_error(body: &str, open: char, what: &str, error: Option<String>) -> String {
    let units: Vec<u16> = body.encode_utf16().collect();
    let first = units
        .iter()
        .position(|&u| !matches!(u, 0x20 | 0x0A | 0x0D | 0x09));
    let (offset, message) = match first {
        None => (
            -2,
            format!("Expected start of the {what} '{open}', but had 'EOF' instead"),
        ),
        Some(i) if units[i] != open as u16 => {
            let had = java_text(&units[i..=i]);
            let offset = i64::try_from(i).unwrap_or(i64::MAX);
            (
                offset,
                format!("Expected start of the {what} '{open}', but had '{had}' instead"),
            )
        }
        Some(_) => (-2, error.unwrap_or_default()),
    };
    let message = format!("{message} at path: $");
    let message = if offset >= 0 {
        format!("Unexpected JSON token at offset {offset}: {message}")
    } else {
        message
    };
    format!("{message}\nJSON input: {}", minify(&units, offset))
}

/// `CharSequence.minify(offset)`: long input is cut around the offset.
fn minify(units: &[u16], offset: i64) -> String {
    let len = i64::try_from(units.len()).unwrap_or(i64::MAX);
    if len < 200 {
        return java_text(units);
    }
    if offset == -1 {
        let start = len - 60;
        return format!(
            ".....{}",
            java_text(&units[usize::try_from(start).unwrap_or(0)..])
        );
    }
    let start = offset - 30;
    let end = offset + 30;
    let prefix = if start <= 0 { "" } else { "....." };
    let suffix = if end >= len { "" } else { "....." };
    let from = usize::try_from(start.max(0)).unwrap_or(0);
    let to = usize::try_from(end.min(len)).unwrap_or(units.len());
    format!("{prefix}{}{suffix}", java_text(&units[from..to]))
}

/// UTF-16 to the UTF-8 Java writes: a lone surrogate becomes `?`.
fn java_text(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .map(|c| c.unwrap_or('?'))
        .collect()
}

/// `IntegrationHandlerImp.addDownload`: add the download (into its queue), then start the queue
/// or the download if asked.
pub fn add_download(
    engine: &Engine,
    queues: &QueueManager,
    categories: &crate::categories::CategoryManager,
    manual: &std::sync::Arc<atlas_engine::manual::ManualQueue>,
    default_folder: &Path,
    task: NewDownloadTask,
) -> Result<u64, AddFailure> {
    let fields = task.download_source.fields().clone();
    let request = AddRequest {
        kind: match task.download_source {
            Source::Http(_) => "http".to_string(),
            Source::Hls(_) => "hls".to_string(),
        },
        link: fields.link,
        headers: fields.headers.unwrap_or_default().into_iter().collect(),
        download_page: fields.download_page,
        folder: task.folder,
        // `task.name ?: suggestedName ?: link.substringAfterLast("/")` (the engine does the last).
        name: task.name.or(fields.suggested_name),
        start: task.start_download,
        queue: task.queue_id,
        category: task.category_id,
        start_queue: task.start_queue,
        length: None,
        duration: None,
        ..AddRequest::default()
    };
    ipc::add_download(engine, queues, categories, manual, default_folder, request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_speed_limit() {
        assert_eq!(Settings::parse("").global_speed_limit, 0);
        assert_eq!(
            Settings::parse(r#"{"useSpeedLimit":"Enabled"}"#).global_speed_limit,
            262_144
        );
        assert_eq!(
            Settings::parse(r#"{"useSpeedLimit":"Enabled","speedLimit":1000}"#).global_speed_limit,
            1000
        );
        assert_eq!(
            Settings::parse(r#"{"useSpeedLimit":"Enabled","speedLimit":0}"#).global_speed_limit,
            262_144
        );
        assert_eq!(
            Settings::parse(r#"{"useSpeedLimit":"EnabledWhenBessy","speedLimit":1000}"#)
                .global_speed_limit,
            0
        );
        let busy = |text: &str| Settings::parse(text).busy_speed_limit;
        assert_eq!(
            busy(r#"{"useSpeedLimit":"EnabledWhenBessy","speedLimit":1000}"#),
            Some(1000)
        );
        assert_eq!(busy(r#"{"useSpeedLimit":"Enabled","speedLimit":1000}"#), None);
    }

    #[test]
    fn settings_defaults_and_wrong_types() {
        let d = Settings::parse("");
        assert!(d.api_enabled);
        assert_eq!(d.api_port, DEFAULT_PORT);
        assert_eq!(d.api_key, None);
        assert!(!d.api_key_enforced);
        let s = Settings::parse(
            r#"{"apiPort":70000,"apiAuthKey":"  ","apiAuthEnabled":"yes","apiEnabled":false}"#,
        );
        assert_eq!(s.api_port, DEFAULT_PORT);
        assert_eq!(s.api_key, None);
        assert!(!s.api_key_enforced);
        assert!(!s.api_enabled);
        let k = Settings::parse(r#"{"apiPort":8080,"apiAuthKey":"abc","apiAuthEnabled":true}"#);
        assert_eq!(k.api_port, 8080);
        assert_eq!(k.api_key.as_deref(), Some("abc"));
        assert!(k.api_key_enforced);
    }

    #[test]
    fn auth() {
        let mut s = Settings::parse(r#"{"apiAuthKey":"abc"}"#);
        assert!(authorized(&s, None, false));
        assert!(!authorized(&s, None, true));
        assert!(!authorized(&s, Some(b"wrong"), true));
        assert!(authorized(&s, Some(b"abc"), true));
        s.api_key_enforced = true;
        assert!(!authorized(&s, None, false));
        s.api_key = None;
        assert!(!authorized(&s, Some(b""), true));
    }

    #[test]
    fn add_bodies() {
        assert_eq!(parse_add("[]"), Ok(0));
        assert_eq!(
            parse_add(r#"{"items":[],"options":{"silentAdd":true,"silentStart":false}}"#),
            Ok(0)
        );
        assert_eq!(parse_add(r#"[{"link":"http://a/b"}]"#), Ok(1));
        assert_eq!(
            parse_add(r#"{"items":[{"type":"hls","link":"x","extra":1}]}"#),
            Ok(1)
        );
        assert_eq!(
            parse_add("not json"),
            Err("Unexpected JSON token at offset 0: Expected start of the array '[', but had 'n' instead at path: $\nJSON input: not json".to_string())
        );
        assert_eq!(
            parse_add(""),
            Err(
                "Expected start of the array '[', but had 'EOF' instead at path: $\nJSON input: "
                    .to_string()
            )
        );
        assert_eq!(
            parse_add("  spaced"),
            Err("Unexpected JSON token at offset 2: Expected start of the array '[', but had 's' instead at path: $\nJSON input:   spaced".to_string())
        );
        // An unknown type, or none, is `http` (`defaultDeserializer`).
        assert_eq!(
            parse_add(r#"{"items":[{"type":"ftp","link":"x"},{"link":"y"}]}"#),
            Ok(2)
        );
        // An item without its link fails the object; the list fallback then refuses the `{`.
        assert!(
            parse_add(r#"{"items":[{"type":"hls"}]}"#)
                .unwrap_err()
                .contains("had '{'")
        );
        // serde would read an array as the fields in order; kotlinx refuses it.
        assert!(parse_add("[[]]").is_err());
        assert_eq!(
            parse_add(r#"[{"type":"x"}]"#),
            Err("Field 'link' is required for type with serial name 'http', but it was missing at path: $[0]".to_string())
        );
        // A non-BMP first character: Java prints its high surrogate as `?`.
        assert!(parse_add("👍").unwrap_err().contains("had '?'"));
    }

    #[test]
    fn long_input_is_minified() {
        let body = format!("x{}", "a".repeat(300));
        let message = parse_add(&body).unwrap_err();
        assert!(
            message.ends_with(&format!("JSON input: {}.....", &body[..30])),
            "{message}"
        );
    }

    #[test]
    fn tasks() {
        let task = parse_task(r#"{"downloadSource":{"type":"http","link":"http://h/f.bin","suggestedName":"s.bin"},"startDownload":true}"#).unwrap();
        assert!(task.start_download);
        assert_eq!(
            task.download_source.fields().suggested_name.as_deref(),
            Some("s.bin")
        );
        assert_eq!(
            parse_task("not json").unwrap_err(),
            "Unexpected JSON token at offset 0: Expected start of the object '{', but had 'n' instead at path: $\nJSON input: not json"
        );
        assert!(matches!(
            parse_task(r#"{"downloadSource":{"link":"x"}}"#)
                .unwrap()
                .download_source,
            Source::Http(_)
        ));
        assert_eq!(
            parse_task(r#"{"zebra":1}"#).unwrap_err(),
            "Field 'downloadSource' is required for type with serial name 'com.atlasdownloadmanager.integration.model.NewDownloadTask', but it was missing at path: $"
        );
        assert!(
            parse_task("")
                .unwrap_err()
                .starts_with("Expected start of the object '{', but had 'EOF' instead at path: $")
        );
    }

    #[test]
    fn queues() {
        assert_eq!(
            queues_json(&[atlas_engine::queue::QueueModel::new(0, "Main")]),
            "[\n    {\n        \"id\": 0,\n        \"name\": \"Main\"\n    }\n]"
        );
    }
}
