//! The browser's native messaging host (`desktop/.../nativemessaging`, and its CLI commands): a
//! browser starts this exe and talks to it over stdin and stdout, each message a 4-byte length
//! and JSON. It answers `ping`, and passes `add` to the app, which it starts when needed.
//!
//! One exe for the app, the CLI and the host (ADR-016): a manifest names a program without
//! arguments, so the host is known by those the browsers add (`started_by_browser`).
//!
//! Better than Kotlin: an error of the router carries the id of its request (Kotlin makes a new
//! one, and the browser waits for the answer it does not know), and a message that is too long
//! is skipped (Kotlin reads its text as the next lengths).

use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ipc::Client;
use crate::paths::Paths;

/// The name of the host, as the Atlas extension asks for it.
const HOST: &str = "com.atlasdownloadmanager";
const FIREFOX_EXTENSION: &str = "browser-integration@atlas-download-manager";
/// The unpacked extension (its id comes from the `key` in its manifest). The one of the Chrome Web
/// Store gets another id: add it here.
const CHROME_ORIGINS: [&str; 1] = ["chrome-extension://hmepbjgogegkpkiigeomlimppidelmmp/"];
/// 4 MB, the limit of Firefox.
const MAX_MESSAGE_SIZE: u32 = 4 * 1024 * 1024;
/// Another program for the manifests, for places where a browser cannot reach this one.
const EXEC_OVERRIDE: &str = "ATLAS_NATIVE_MESSAGING_EXEC";

/// Chrome adds its extension's origin, Firefox the path of the manifest and the extension's id.
pub fn started_by_browser(args: &[String]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    first.starts_with("chrome-extension://")
        || Path::new(first)
            .file_name()
            .is_some_and(|name| name == manifest_name().as_str())
}

// The protocol.

/// `NativeMessagingMessage`.
#[derive(Debug, Serialize, Deserialize)]
struct Message {
    id: String,
    content: Content,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Content {
    /// Set in a request.
    action: Option<String>,
    is_error: bool,
    /// JSON in a string.
    payload: String,
}

impl Content {
    fn done() -> Self {
        Content {
            action: None,
            is_error: false,
            payload: "true".to_string(),
        }
    }

    /// `ErrorPayload`; an absent field is left out.
    fn error(kind: Option<&str>, message: &str) -> Self {
        let mut payload = json!({ "message": message });
        if let Some(kind) = kind {
            payload["errorType"] = kind.into();
        }
        Content {
            action: None,
            is_error: true,
            payload: payload.to_string(),
        }
    }
}

/// `NativeMessagingMessage.generateId`: `N_` and a random UUID.
fn new_id() -> String {
    let half = || {
        std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish()
    };
    let bits = (u128::from(half()) << 64) | u128::from(half());
    let bits = bits & !(0xf << 76) & !(0x3 << 62) | (0x4 << 76) | (0x2 << 62);
    let hex = format!("{bits:032x}");
    format!(
        "N_{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

enum Received {
    Message(String),
    /// A length outside the limits; the message was skipped.
    BadSize(u32),
    /// `NativeMessagingFinished`: the browser closed the input between two messages.
    End,
}

/// `StdioProtocol.readMessage`.
fn receive(input: &mut impl Read) -> io::Result<Received> {
    let mut length = Vec::with_capacity(4);
    input.by_ref().take(4).read_to_end(&mut length)?;
    let length = match <[u8; 4]>::try_from(length.as_slice()) {
        Ok(bytes) => u32::from_ne_bytes(bytes),
        Err(_) if length.is_empty() => return Ok(Received::End),
        Err(_) => {
            return Err(ended(
                "Unexpected end of stream while reading message length",
            ));
        }
    };
    let mut content = input.by_ref().take(u64::from(length));
    if !(1..=MAX_MESSAGE_SIZE).contains(&length) {
        io::copy(&mut content, &mut io::sink())?;
        return Ok(Received::BadSize(length));
    }
    let mut bytes = Vec::new();
    let got = content.read_to_end(&mut bytes)?;
    if got < length as usize {
        return Err(ended(&format!(
            "Unexpected end of stream while reading message content (expected: {length}, got: {got})"
        )));
    }
    Ok(Received::Message(
        String::from_utf8_lossy(&bytes).into_owned(),
    ))
}

fn ended(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, message)
}

/// `StdioProtocol.writeMessage`.
fn send(output: &mut impl Write, id: String, content: Content) -> io::Result<()> {
    let text = serde_json::to_string(&Message { id, content })?;
    let length = u32::try_from(text.len()).map_err(io::Error::other)?;
    output.write_all(&length.to_ne_bytes())?;
    output.write_all(text.as_bytes())?;
    output.flush()
}

/// `NativeMessagingHost.runMessageLoop`, until the browser closes the input. `add` gets the
/// payload of an `add` request and gives the reason of a failure.
async fn serve(
    input: &mut impl Read,
    output: &mut impl Write,
    add: impl AsyncFn(String) -> Result<(), String>,
) -> io::Result<()> {
    loop {
        let text = match receive(input) {
            Ok(Received::Message(text)) => text,
            Ok(Received::End) => return Ok(()),
            Ok(Received::BadSize(size)) => {
                let message = format!("Invalid message size: {size} (max: {MAX_MESSAGE_SIZE})");
                send(output, new_id(), Content::error(None, &message))?;
                continue;
            }
            Err(e) => {
                let _ = send(output, new_id(), Content::error(None, &e.to_string()));
                return Err(e);
            }
        };
        let request: Message = match serde_json::from_str(&text) {
            Ok(request) => request,
            Err(e) => {
                send(output, new_id(), Content::error(None, &e.to_string()))?;
                continue;
            }
        };
        let answer = match request.content.action.as_deref() {
            Some("add") => match add(request.content.payload).await {
                Ok(()) => Content::done(),
                Err(e) => Content::error(Some("java.lang.IllegalStateException"), &e),
            },
            Some("ping") => Content::done(),
            action => {
                let action = action.unwrap_or("<null>");
                Content::error(None, &format!("Handler for '{action}' not found"))
            }
        };
        send(output, request.id, answer)?;
    }
}

/// `NativeMessagingHostLauncher.main`: the exit code.
pub async fn run_host(paths: &Paths) -> i32 {
    let config = paths.config();
    crate::extension::mark_seen(&config);
    let add = async |payload: String| -> Result<(), String> {
        // Read here too: a body that is wrong starts no app.
        crate::integration::add_request(&payload)?;
        let client = Client::connect(&config).await?;
        let (_, error): (u16, Option<String>) = client.call("/add-by-gui", &payload).await?;
        error.map_or(Ok(()), Err)
    };
    match serve(&mut io::stdin().lock(), &mut io::stdout().lock(), add).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

// The manifests.

fn manifest_name() -> String {
    format!("{HOST}.json")
}

/// A manifest: its file, its content, and on Windows the key under `HKEY_CURRENT_USER` whose
/// default value is the file.
#[derive(Debug, PartialEq)]
struct Manifest {
    file: PathBuf,
    content: String,
    key: Option<String>,
}

/// `NativeMessaging.create...Manifest` and the paths of `NativeMessagingManifestApplier`.
fn manifests(exec: &str, config: &Path, home: &Path) -> Vec<Manifest> {
    let content = |allowed: &str, extensions: &[&str]| {
        json!({
            "name": HOST,
            "description": crate::about::DISPLAY_NAME,
            "path": exec,
            "type": "stdio",
            allowed: extensions,
        })
        .to_string()
    };
    let firefox = content("allowed_extensions", &[FIREFOX_EXTENSION]);
    let chrome = content("allowed_origins", &CHROME_ORIGINS);
    if cfg!(windows) {
        let one = |browser: &str, vendor: &str, content: String| Manifest {
            file: config
                .join("native_messaging")
                .join(browser)
                .join(manifest_name()),
            content,
            key: Some(format!(r"SOFTWARE\{vendor}\NativeMessagingHosts\{HOST}")),
        };
        return vec![
            one("firefox", "Mozilla", firefox),
            one("chrome", r"Google\Chrome", chrome),
        ];
    }
    let (firefox_folders, chrome_folders): (&[&str], &[&str]) = if cfg!(target_os = "macos") {
        (
            &["Library/Application Support/Mozilla/NativeMessagingHosts"],
            &[
                "Library/Application Support/Google/Chrome/NativeMessagingHosts",
                "Library/Application Support/Chromium/NativeMessagingHosts",
            ],
        )
    } else {
        (
            &[".mozilla/native-messaging-hosts"],
            &[
                ".config/google-chrome/NativeMessagingHosts",
                ".config/chromium/NativeMessagingHosts",
                ".config/BraveSoftware/Brave-Browser/NativeMessagingHosts",
                ".config/microsoft-edge/NativeMessagingHosts",
                ".config/vivaldi/NativeMessagingHosts",
                ".config/opera/NativeMessagingHosts",
            ],
        )
    };
    let all = |folders: &[&str], content: &str| -> Vec<Manifest> {
        folders
            .iter()
            .map(|folder| Manifest {
                file: home.join(folder).join(manifest_name()),
                content: content.to_string(),
                key: None,
            })
            .collect()
    };
    let mut list = all(firefox_folders, &firefox);
    list.extend(all(chrome_folders, &chrome));
    list
}

/// `updateManifests`; `register` sets the default value of a key.
fn write(
    list: &[Manifest],
    register: impl Fn(&str, &Path) -> io::Result<()>,
) -> Result<(), String> {
    for m in list {
        let written = m
            .file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&m.file, &m.content));
        written.map_err(|e| format!("{}: {e}", m.file.display()))?;
        if let Some(key) = &m.key {
            register(key, &m.file).map_err(|e| format!("{key}: {e}"))?;
        }
    }
    Ok(())
}

/// `removeManifests`; `unregister` deletes a key. What is gone already is no error.
fn remove(list: &[Manifest], unregister: impl Fn(&str) -> io::Result<()>) -> Result<(), String> {
    let gone = |result: io::Result<()>| match result {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    };
    for m in list {
        gone(std::fs::remove_file(&m.file)).map_err(|e| format!("{}: {e}", m.file.display()))?;
        if let Some(key) = &m.key {
            gone(unregister(key)).map_err(|e| format!("{key}: {e}"))?;
        }
    }
    Ok(())
}

/// `AppInfo.isAppInstalled`: only a build of `package/package.mjs` tells the browsers where it
/// is, so that a test run never does.
const PACKAGED: bool = option_env!("ATLAS_PACKAGED").is_some();

/// This computer's manifests; none for a build that is not a package.
fn own_manifests(paths: &Paths) -> Vec<Manifest> {
    let exec = std::env::var(EXEC_OVERRIDE)
        .ok()
        .filter(|path| !path.trim().is_empty())
        .or_else(|| Some(std::env::current_exe().ok()?.to_string_lossy().into_owned()));
    match exec {
        Some(exec) if PACKAGED => manifests(&exec, &paths.config(), &crate::paths::home()),
        _ => Vec::new(),
    }
}

/// `installManifests`, at each start of the app and by the CLI.
pub fn install(paths: &Paths) -> Result<(), String> {
    write(&own_manifests(paths), |key, file| {
        #[cfg(windows)]
        return crate::shell::set_user_key(key, file.as_os_str());
        #[cfg(not(windows))]
        Ok(drop((key, file)))
    })
}

/// `uninstallManifests`.
pub fn uninstall(paths: &Paths) -> Result<(), String> {
    remove(&own_manifests(paths), |key| {
        #[cfg(windows)]
        return crate::shell::delete_user_key(key);
        #[cfg(not(windows))]
        Ok(drop(key))
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn frame(text: &str) -> Vec<u8> {
        let mut bytes = (text.len() as u32).to_ne_bytes().to_vec();
        bytes.extend(text.as_bytes());
        bytes
    }

    fn request(id: &str, action: &str, payload: &str) -> Vec<u8> {
        frame(
            &json!({"id": id, "content": {"action": action, "isError": false, "payload": payload}})
                .to_string(),
        )
    }

    /// The answers to `input`, whether the host ended well, and what was added.
    async fn talk(input: Vec<u8>) -> (Vec<String>, bool, Vec<String>) {
        let added = RefCell::new(Vec::new());
        let add = async |payload: String| {
            if payload == "bad" {
                return Err("no".to_string());
            }
            added.borrow_mut().push(payload);
            Ok(())
        };
        let mut output = Vec::new();
        let ended = serve(&mut input.as_slice(), &mut output, add).await.is_ok();
        let mut answers = Vec::new();
        let mut rest = output.as_slice();
        while let Received::Message(text) = receive(&mut rest).unwrap() {
            answers.push(text);
        }
        (answers, ended, added.into_inner())
    }

    fn error_of(answer: &str) -> (String, String) {
        let m: Message = serde_json::from_str(answer).unwrap();
        assert!(m.content.is_error, "{answer}");
        let payload: serde_json::Value = serde_json::from_str(&m.content.payload).unwrap();
        (m.id, payload["message"].as_str().unwrap().to_string())
    }

    #[tokio::test]
    async fn answers_the_requests_of_the_browser() {
        let mut input = request("B_1", "ping", "");
        input.extend(request("B_2", "add", "{\"items\":[]}"));
        input.extend(request("B_3", "add", "bad"));
        input.extend(request("B_4", "frob", ""));
        let (answers, ended, added) = talk(input).await;
        assert!(ended);
        assert_eq!(added, ["{\"items\":[]}"]);
        assert_eq!(answers.len(), 4);
        assert_eq!(
            answers[0],
            r#"{"id":"B_1","content":{"action":null,"isError":false,"payload":"true"}}"#
        );
        assert_eq!(answers[1], answers[0].replace("B_1", "B_2"));
        assert_eq!(error_of(&answers[2]), ("B_3".into(), "no".into()));
        assert_eq!(
            error_of(&answers[3]),
            ("B_4".into(), "Handler for 'frob' not found".into())
        );
    }

    #[tokio::test]
    async fn goes_on_after_a_message_it_cannot_read() {
        let mut input = frame("not json");
        input.extend(0u32.to_ne_bytes());
        let long = MAX_MESSAGE_SIZE + 1;
        input.extend(long.to_ne_bytes());
        input.resize(input.len() + long as usize, b'x');
        input.extend(request("B_1", "ping", "é"));
        let (answers, ended, _) = talk(input).await;
        assert!(ended);
        assert_eq!(answers.len(), 4);
        assert!(error_of(&answers[0]).0.starts_with("N_"));
        assert!(
            error_of(&answers[1])
                .1
                .starts_with("Invalid message size: 0 ")
        );
        assert_eq!(
            error_of(&answers[2]).1,
            "Invalid message size: 4194305 (max: 4194304)"
        );
        assert!(answers[3].contains("B_1"));
    }

    #[tokio::test]
    async fn a_cut_message_ends_the_host_with_an_error() {
        let cut = request("B_1", "ping", "");
        for (length, reason) in [(2, "message length"), (9, "expected: ")] {
            let (answers, ended, _) = talk(cut[..length].to_vec()).await;
            assert!(!ended);
            assert!(error_of(&answers[0]).1.contains(reason), "{answers:?}");
        }
        assert_eq!(talk(Vec::new()).await, (Vec::new(), true, Vec::new()));
    }

    #[test]
    fn ids_are_random_uuids() {
        let id = new_id();
        assert_ne!(id, new_id());
        let parts: Vec<&str> = id.strip_prefix("N_").unwrap().split('-').collect();
        let lengths: Vec<usize> = parts.iter().map(|p| p.len()).collect();
        assert_eq!(lengths, [8, 4, 4, 4, 12]);
        assert!(parts[2].starts_with('4'));
        assert!(parts[3].starts_with(['8', '9', 'a', 'b']));
    }

    #[test]
    fn knows_a_start_by_a_browser() {
        let by = |args: &[&str]| {
            started_by_browser(&args.iter().map(ToString::to_string).collect::<Vec<_>>())
        };
        assert!(by(&[CHROME_ORIGINS[0], "--parent-window=0"]));
        let manifest = Path::new("some").join("firefox").join(manifest_name());
        assert!(by(&[&manifest.to_string_lossy(), FIREFOX_EXTENSION]));
        assert!(!by(&[]));
        assert!(!by(&["--background"]));
        assert!(!by(&["download", "show"]));
    }

    #[test]
    fn manifests_are_written_and_removed() {
        let root = std::env::temp_dir().join(format!("atlas-native-{}", std::process::id()));
        let list = manifests("the app.exe", &root.join("config"), &root.join("home"));
        let keys = RefCell::new(Vec::new());
        write(&list, |key, file| {
            assert!(file.starts_with(&root));
            keys.borrow_mut().push(key.to_string());
            Ok(())
        })
        .unwrap();
        #[cfg(windows)]
        assert_eq!(
            *keys.borrow(),
            [
                r"SOFTWARE\Mozilla\NativeMessagingHosts\com.atlasdownloadmanager",
                r"SOFTWARE\Google\Chrome\NativeMessagingHosts\com.atlasdownloadmanager",
            ]
        );
        let read = |m: &Manifest| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(&m.file).unwrap()).unwrap()
        };
        assert_eq!(
            read(&list[0]),
            json!({
                "name": "com.atlasdownloadmanager",
                "description": "Atlas Download Manager",
                "path": "the app.exe",
                "type": "stdio",
                "allowed_extensions": ["browser-integration@atlas-download-manager"],
            })
        );
        assert_eq!(read(&list[1])["allowed_origins"], json!(CHROME_ORIGINS));
        let left = RefCell::new(keys.into_inner());
        for _ in 0..2 {
            remove(&list, |key| {
                let mut left = left.borrow_mut();
                let at = left.iter().position(|k| k == key);
                at.map(|at| drop(left.remove(at)))
                    .ok_or_else(|| io::ErrorKind::NotFound.into())
            })
            .unwrap();
        }
        assert!(left.borrow().is_empty());
        assert!(list.iter().all(|m| !m.file.exists()));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A test build never tells the browsers of this computer about itself.
    #[test]
    fn only_a_package_has_manifests() {
        let paths = Paths {
            data: PathBuf::from("d"),
        };
        assert_eq!(own_manifests(&paths), []);
    }
}
