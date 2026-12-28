//! The download database (`downloader/core/.../db/`, ADR-015): `DownloadListFileStorage`,
//! `PartListFileStorage` and `TransactionalFileSaver`, in the Kotlin format.
//!
//! `<dir>/downloadlist/<id>.json` holds a download, `<dir>/downloadlist/last_id.txt` the
//! highest id given, `<dir>/parts/<id>.json` the parts (HTTP ranges or HLS segments). Files are
//! pretty JSON with 4 spaces, written to `<file>.tmp` and moved over the file. A file that does
//! not read is skipped, as Kotlin's `readObject` returns null.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::parts::RangedPart;
use crate::{ItemStatus, Kind, MediaSegment};

/// `IDownloadItem` type names: `HttpDownloadItem` has `@SerialName("http")`, the HLS item has
/// none, so kotlinx writes its class name.
const HTTP_TYPE: &str = "http";
const HLS_TYPE: &str = "ir.amirab.downloader.downloaditem.hls.HLSDownloadItem";

/// What a download keeps, in the order `HttpDownloadItem` writes its fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HttpItem {
    pub link: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub download_page: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default, rename = "serverETag")]
    pub server_etag: Option<String>,
    pub id: i64,
    pub folder: String,
    pub name: String,
    #[serde(default = "unknown_length")]
    pub content_length: i64,
    #[serde(default)]
    pub date_added: i64,
    #[serde(default)]
    pub start_time: Option<i64>,
    #[serde(default)]
    pub complete_time: Option<i64>,
    pub status: Status,
    #[serde(default)]
    pub preferred_connection_count: Option<i32>,
    #[serde(default)]
    pub speed_limit: i64,
    #[serde(default)]
    pub file_checksum: Option<String>,
}

/// `HLSDownloadItem`, in its field order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HlsItem {
    pub id: i64,
    pub folder: String,
    pub name: String,
    pub link: String,
    #[serde(default = "unknown_length")]
    pub content_length: i64,
    #[serde(default)]
    pub download_page: Option<String>,
    #[serde(default)]
    pub date_added: i64,
    #[serde(default)]
    pub start_time: Option<i64>,
    #[serde(default)]
    pub complete_time: Option<i64>,
    pub status: Status,
    #[serde(default)]
    pub preferred_connection_count: Option<i32>,
    #[serde(default)]
    pub speed_limit: i64,
    #[serde(default)]
    pub file_checksum: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
}

fn unknown_length() -> i64 {
    -1
}

/// `DownloadStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Status {
    Added,
    Paused,
    Downloading,
    Error,
    Completed,
}

impl From<ItemStatus> for Status {
    fn from(s: ItemStatus) -> Self {
        match s {
            ItemStatus::Added => Status::Added,
            ItemStatus::Paused => Status::Paused,
            ItemStatus::Downloading => Status::Downloading,
            ItemStatus::Error => Status::Error,
            ItemStatus::Completed => Status::Completed,
        }
    }
}

impl From<Status> for ItemStatus {
    fn from(s: Status) -> Self {
        match s {
            Status::Added => ItemStatus::Added,
            Status::Paused => ItemStatus::Paused,
            Status::Downloading => ItemStatus::Downloading,
            Status::Error => ItemStatus::Error,
            Status::Completed => ItemStatus::Completed,
        }
    }
}

/// A download item as stored: `type` first, then the item's fields.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Item {
    Http(HttpItem),
    Hls(HlsItem),
}

impl Serialize for Item {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Tagged<'a, T> {
            #[serde(rename = "type")]
            kind: &'a str,
            #[serde(flatten)]
            item: &'a T,
        }
        match self {
            Item::Http(i) => Tagged { kind: HTTP_TYPE, item: i }.serialize(s),
            Item::Hls(i) => Tagged { kind: HLS_TYPE, item: i }.serialize(s),
        }
    }
}

impl Item {
    /// The `defaultDeserializer` of the app's `Json`: any type but the HLS one is HTTP.
    fn parse(text: &str) -> Option<Item> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let hls = value.get("type").and_then(serde_json::Value::as_str) == Some(HLS_TYPE);
        if hls {
            serde_json::from_value(value).ok().map(Item::Hls)
        } else {
            serde_json::from_value(value).ok().map(Item::Http)
        }
    }

    pub fn id(&self) -> i64 {
        match self {
            Item::Http(i) => i.id,
            Item::Hls(i) => i.id,
        }
    }
}

/// `RangedPart` as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredRange {
    pub from: i64,
    pub to: Option<i64>,
    pub current: i64,
}

/// `MediaSegment` as stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredSegment {
    pub segment_index: i64,
    pub link: String,
    pub duration: f64,
    pub is_completed: bool,
    pub length: Option<i64>,
}

/// `Parts`: `RangedParts` (`ranges`) or `MediaSegments` (`mediaSegments`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "list")]
pub(crate) enum Parts {
    #[serde(rename = "ranges")]
    Ranges(Vec<StoredRange>),
    #[serde(rename = "mediaSegments")]
    Segments(Vec<StoredSegment>),
}

impl Parts {
    pub fn of_ranges(parts: &[RangedPart]) -> Parts {
        Parts::Ranges(
            parts
                .iter()
                .map(|p| StoredRange {
                    from: p.from,
                    to: p.to,
                    current: p.current,
                })
                .collect(),
        )
    }

    pub fn of_segments(segments: &[MediaSegment]) -> Parts {
        Parts::Segments(
            segments
                .iter()
                .map(|s| StoredSegment {
                    segment_index: s.index,
                    link: s.link.clone(),
                    duration: s.duration,
                    is_completed: s.completed,
                    length: s.length,
                })
                .collect(),
        )
    }

    pub fn ranges(&self) -> Vec<RangedPart> {
        match self {
            Parts::Ranges(list) => list
                .iter()
                .map(|r| {
                    let mut p = RangedPart::new(r.from, r.to);
                    p.current = r.current;
                    p.safe_zone = r.current - 1;
                    p
                })
                .collect(),
            Parts::Segments(_) => Vec::new(),
        }
    }

    pub fn segments(&self) -> Vec<MediaSegment> {
        match self {
            Parts::Segments(list) => list
                .iter()
                .map(|s| MediaSegment {
                    index: s.segment_index,
                    link: s.link.clone(),
                    duration: s.duration,
                    completed: s.is_completed,
                    length: s.length,
                    current: if s.is_completed { s.length.unwrap_or(0) } else { 0 },
                    active: false,
                    injured: false,
                })
                .collect(),
            Parts::Ranges(_) => Vec::new(),
        }
    }
}

/// One download read back: its item and its parts, if any.
pub(crate) struct Loaded {
    pub item: Item,
    pub parts: Option<Parts>,
}

/// The database folder (`DefinedPaths.downloadDbDir`).
#[derive(Debug, Clone)]
pub(crate) struct Store {
    dir: PathBuf,
}

/// `Json { prettyPrint = true }`: four spaces.
pub(crate) fn pretty<T: Serialize>(value: &T) -> std::io::Result<String> {
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    value.serialize(&mut serializer).map_err(std::io::Error::other)?;
    String::from_utf8(out).map_err(std::io::Error::other)
}

/// `TransactionalFileSaver.writeText`: write `<file>.tmp`, then move it over the file.
pub(crate) fn write_text(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, file)
}

/// `<id>.json` names: the id, or `None` for any other file.
fn json_id(path: &Path) -> Option<i64> {
    path.file_name()?
        .to_str()?
        .strip_suffix(".json")?
        .parse()
        .ok()
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Store { dir: dir.into() }
    }

    fn list_dir(&self) -> PathBuf {
        self.dir.join("downloadlist")
    }

    fn item_file(&self, id: u64) -> PathBuf {
        self.list_dir().join(format!("{id}.json"))
    }

    fn parts_file(&self, id: u64) -> PathBuf {
        self.dir.join("parts").join(format!("{id}.json"))
    }

    fn last_id_file(&self) -> PathBuf {
        self.list_dir().join("last_id.txt")
    }

    pub fn write_item(&self, item: &Item) -> std::io::Result<()> {
        let id = u64::try_from(item.id()).map_err(std::io::Error::other)?;
        write_text(&self.item_file(id), &pretty(item)?)
    }

    pub fn write_parts(&self, id: u64, parts: &Parts) -> std::io::Result<()> {
        write_text(&self.parts_file(id), &pretty(parts)?)
    }

    /// `setLastId`: the number as JSON.
    pub fn write_last_id(&self, id: i64) -> std::io::Result<()> {
        write_text(&self.last_id_file(), &id.to_string())
    }

    /// `getLastId`: the file, or else the highest `<id>.json`, or else -1.
    pub fn last_id(&self) -> i64 {
        if let Some(id) = std::fs::read_to_string(self.last_id_file())
            .ok()
            .and_then(|t| t.trim().parse().ok())
        {
            return id;
        }
        std::fs::read_dir(self.list_dir())
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_file())
            .filter_map(|e| json_id(&e.path()))
            .max()
            .unwrap_or(-1)
    }

    /// `removeById` and `removeParts`.
    pub fn remove(&self, id: u64) {
        let _ = std::fs::remove_file(self.item_file(id));
        let _ = std::fs::remove_file(self.parts_file(id));
    }

    /// `getAll` and `getParts`: every download that reads, by id.
    pub fn load(&self) -> Vec<Loaded> {
        let mut loaded: Vec<Loaded> = std::fs::read_dir(self.list_dir())
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let path = e.path();
                let id = json_id(&path)?;
                let item = Item::parse(&std::fs::read_to_string(&path).ok()?)?;
                // The file name is the id `getAll` reads by.
                let id = u64::try_from(id).ok()?;
                let parts = std::fs::read_to_string(self.parts_file(id))
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok());
                Some(Loaded { item, parts })
            })
            .collect();
        loaded.sort_by_key(|l| l.item.id());
        loaded
    }
}

/// `Kind` of a stored item.
pub(crate) fn kind_of(item: &Item) -> Kind {
    match item {
        Item::Http(_) => Kind::Http,
        Item::Hls(_) => Kind::Hls,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http_item() -> HttpItem {
        HttpItem {
            link: "http://h/f.bin".into(),
            headers: BTreeMap::new(),
            username: None,
            password: None,
            download_page: None,
            user_agent: None,
            server_etag: None,
            id: 0,
            folder: "C:\\d".into(),
            name: "f.bin".into(),
            content_length: 10,
            date_added: 1,
            start_time: Some(2),
            complete_time: None,
            status: Status::Paused,
            preferred_connection_count: None,
            speed_limit: 0,
            file_checksum: None,
        }
    }

    #[test]
    fn writes_items_as_kotlin_does() {
        let text = pretty(&Item::Http(http_item())).unwrap();
        assert!(text.starts_with("{\n    \"type\": \"http\",\n    \"link\": \"http://h/f.bin\",\n    \"headers\": {},"), "{text}");
        assert!(text.contains("\n    \"serverETag\": null,\n    \"id\": 0,"));
        assert!(text.ends_with("\n    \"fileChecksum\": null\n}"));
        let parts = pretty(&Parts::Ranges(vec![StoredRange { from: 0, to: None, current: 0 }])).unwrap();
        assert_eq!(
            parts,
            "{\n    \"type\": \"ranges\",\n    \"list\": [\n        {\n            \"from\": 0,\n            \"to\": null,\n            \"current\": 0\n        }\n    ]\n}"
        );
    }

    #[test]
    fn reads_back_and_skips_what_does_not_read() {
        let dir = std::env::temp_dir().join(format!("atlas-db-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::new(&dir);
        assert_eq!(store.last_id(), -1);
        store.write_item(&Item::Http(http_item())).unwrap();
        let mut hls = HlsItem {
            id: 3,
            folder: "C:\\d".into(),
            name: "v.ts".into(),
            link: "http://h/i.m3u8".into(),
            content_length: -1,
            download_page: None,
            date_added: 1,
            start_time: None,
            complete_time: None,
            status: Status::Added,
            preferred_connection_count: None,
            speed_limit: 0,
            file_checksum: None,
            headers: BTreeMap::new(),
            username: None,
            password: None,
            user_agent: None,
            duration: Some(12.0),
        };
        store.write_item(&Item::Hls(hls.clone())).unwrap();
        store
            .write_parts(3, &Parts::Segments(vec![StoredSegment {
                segment_index: 0,
                link: "seg0.ts".into(),
                duration: 4.0,
                is_completed: true,
                length: Some(5),
            }]))
            .unwrap();
        std::fs::write(dir.join("downloadlist/7.json"), "not json").unwrap();
        assert_eq!(store.last_id(), 7, "from the file names when last_id.txt is missing");
        store.write_last_id(3).unwrap();
        assert_eq!(store.last_id(), 3);
        let loaded = store.load();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].item, Item::Http(http_item()));
        assert!(loaded[0].parts.is_none());
        hls.duration = Some(12.0);
        assert_eq!(loaded[1].item, Item::Hls(hls));
        let segments = loaded[1].parts.as_ref().unwrap().segments();
        assert_eq!((segments[0].completed, segments[0].current), (true, 5));
        assert!(std::fs::read_to_string(dir.join("downloadlist/3.json")).unwrap().contains("\"duration\": 12.0"));
        store.remove(3);
        assert_eq!(store.load().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_type_reads_as_http() {
        let text = pretty(&Item::Http(http_item())).unwrap().replace("\"http\"", "\"other\"");
        assert_eq!(Item::parse(&text), Some(Item::Http(http_item())));
    }
}
