//! Unpacking a finished archive into a folder next to it (no Kotlin counterpart; asked for by the
//! user on 2026-12-22): the setting `extractArchivesOnFinish` for every download, or the switch
//! of one download in its progress window. The archive stays where it is. A shutdown "on
//! completion" waits for the unpacking (`busy`).

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The endings of the archives that get unpacked, the longer ones first.
const ENDINGS: [&str; 13] = [
    ".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz2", ".tbz", ".txz", ".tzst", ".tar",
    ".zip", ".rar", ".7z",
];

static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// One unpacking that runs; it counts until it is dropped, after a panic too.
struct Running;

impl Running {
    fn new() -> Self {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        Running
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// True while an archive is unpacked.
pub fn busy() -> bool {
    RUNNING.load(Ordering::SeqCst) > 0
}

/// The name without the ending of an archive; `None` when `name` is no archive, or one volume of
/// an archive in several files (it can only be unpacked when all of them are there).
pub fn stem(name: &str) -> Option<&str> {
    let lower = name.to_ascii_lowercase();
    let ending = ENDINGS.iter().find(|e| lower.ends_with(**e))?;
    // The endings are ASCII, so the length is the same in `name`.
    let stem = name[..name.len() - ending.len()].trim_end_matches(['.', ' ']);
    let volume = lower[..stem.len()]
        .rsplit_once(".part")
        .is_some_and(|(_, n)| {
            *ending == ".rar" && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())
        });
    (!stem.is_empty() && !volume).then_some(stem)
}

/// Unpacks `archive` in the background, then tells it with a notification.
pub fn start(runtime: &tokio::runtime::Handle, id: u64, archive: PathBuf) {
    let running = Running::new();
    runtime.spawn_blocking(move || {
        let result = unpack(&archive);
        if let Err(e) = &result {
            eprintln!("can't extract {}: {e}", archive.display());
        }
        let _ = slint::invoke_from_event_loop(move || {
            let name = archive
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let (text, kind) = match result {
                Ok(_) => ("archive_extracted", crate::notifications::Kind::Success),
                Err(_) => (
                    "archive_extraction_failed",
                    crate::notifications::Kind::Error,
                ),
            };
            crate::notifications::send(&format!("extract={id}"), &name, crate::tr::t(text), kind);
        });
        drop(running);
    });
}

/// The folder `archive` was unpacked to: its name without the ending, with a number when that is
/// taken. The files go to a folder with another name first, so the folder is there only when all
/// of them are; an archive that holds just one folder does not get a second one around it.
fn unpack(archive: &Path) -> io::Result<PathBuf> {
    let parent = archive.parent().unwrap_or(Path::new(""));
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    let stem = stem(&name).ok_or_else(|| io::Error::other("not an archive"))?;
    let work = free_name(parent, &format!("{stem}.extracting"));
    std::fs::create_dir(&work)?;
    let result = run_tar(archive, &work).and_then(|()| {
        let from = only_folder(&work)?.unwrap_or_else(|| work.clone());
        let target = free_name(parent, stem);
        std::fs::rename(&from, &target)?;
        Ok(target)
    });
    // What is left is the emptied outer folder, or the half of a failed archive.
    if work.exists() {
        let _ = std::fs::remove_dir_all(&work);
    }
    result
}

/// `name` in `parent`, or `name (1)`, `name (2)`... when it is taken.
fn free_name(parent: &Path, name: &str) -> PathBuf {
    let mut path = parent.join(name);
    let mut n = 1;
    while path.symlink_metadata().is_ok() {
        path = parent.join(format!("{name} ({n})"));
        n += 1;
    }
    path
}

/// The folder in `folder` when there is nothing else in it.
fn only_folder(folder: &Path) -> io::Result<Option<PathBuf>> {
    let mut entries = std::fs::read_dir(folder)?;
    let Some(first) = entries.next().transpose()? else {
        return Err(io::Error::other("the archive is empty"));
    };
    let alone = entries.next().is_none() && first.file_type()?.is_dir();
    Ok(alone.then(|| first.path()))
}

/// libarchive's `tar`: it reads zip, rar, 7z and the packed tar files, and refuses paths that
/// leave the folder. Windows has it; elsewhere it is called `bsdtar`. On Windows it can't open
/// paths with letters outside the code page of the system (Turkish ones on an English Windows),
/// so it gets the open archive and starts in the folder.
pub fn run_tar(archive: &Path, folder: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let mut c = Command::new(Path::new(&windows).join(r"System32\tar.exe"));
        c.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        c
    };
    #[cfg(not(windows))]
    let mut command = Command::new(if cfg!(target_os = "macos") {
        "tar"
    } else {
        "bsdtar"
    });
    let output = command
        .args(["-xf", "-"])
        .current_dir(folder)
        // No console to ask for a password: an archive with one fails.
        .stdin(std::fs::File::open(archive)?)
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other(
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_by_name() {
        assert_eq!(stem("Oyun.ZIP"), Some("Oyun"));
        assert_eq!(stem("a.b.tar.gz"), Some("a.b"));
        assert_eq!(stem("çalışma.7z"), Some("çalışma"));
        assert_eq!(stem("one.part"), None);
        assert_eq!(stem("game.part01.rar"), None);
        assert_eq!(stem("game.part.rar"), Some("game.part"));
        assert_eq!(stem("setup.exe"), None);
        assert_eq!(stem("report.docx"), None);
        assert_eq!(stem(".zip"), None);
    }

    #[cfg(windows)]
    #[test]
    fn unpacks_next_to_the_archive() {
        let root = std::env::temp_dir().join(format!("atlas-extract ışık 漢-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("source");
        std::fs::create_dir_all(source.join("inner")).unwrap();
        std::fs::write(source.join("inner").join("ö.txt"), "one").unwrap();
        std::fs::write(source.join("top.txt"), "two").unwrap();
        let tar = |archive: &str, what: &[&str]| {
            let status = Command::new(r"C:\Windows\System32\tar.exe")
                .arg("-acf")
                .arg(archive)
                .args(["-C", "source"])
                .args(what)
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(status.success());
        };
        let read = |path: PathBuf| std::fs::read_to_string(path).unwrap();

        // Two things at the top: a folder with the archive's name.
        tar("Two.zip", &["inner", "top.txt"]);
        let to = unpack(&root.join("Two.zip")).unwrap();
        assert_eq!(to, root.join("Two"));
        assert_eq!(read(to.join("inner").join("ö.txt")), "one");
        assert_eq!(read(to.join("top.txt")), "two");
        assert!(root.join("Two.zip").exists(), "the archive stays");
        // Again: nothing is overwritten.
        assert_eq!(unpack(&root.join("Two.zip")).unwrap(), root.join("Two (1)"));
        // One folder at the top: no folder in a folder.
        tar("One.tar.gz", &["inner"]);
        let to = unpack(&root.join("One.tar.gz")).unwrap();
        assert_eq!(read(to.join("ö.txt")), "one");
        // A broken archive leaves nothing behind.
        std::fs::write(root.join("Bad.zip"), "no archive").unwrap();
        assert!(unpack(&root.join("Bad.zip")).is_err());
        assert!(!root.join("Bad").exists());
        assert!(!root.join("Bad.extracting").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A RAR 5 archive of stored (not compressed) files: nothing on this computer packs rar.
    #[cfg(windows)]
    fn rar(files: &[(&str, &str)]) -> Vec<u8> {
        fn crc32(bytes: &[u8]) -> u32 {
            !bytes.iter().fold(!0u32, |crc, b| {
                (0..8).fold(crc ^ u32::from(*b), |c, _| {
                    (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
                })
            })
        }
        // Every number is below 128, so each is one byte (`vint`).
        fn block(out: &mut Vec<u8>, header: &[u8]) {
            assert!(header.len() < 128);
            let mut sized = vec![header.len() as u8];
            sized.extend(header);
            out.extend(crc32(&sized).to_le_bytes());
            out.extend(sized);
        }
        let mut out = b"Rar!\x1a\x07\x01\x00".to_vec();
        block(&mut out, &[1, 0, 0]);
        for (name, text) in files {
            let size = text.len() as u8;
            // File, "data follows", its size, "has a CRC", unpacked size, attributes.
            let mut header = vec![2, 2, size, 4, size, 0x20];
            header.extend(crc32(text.as_bytes()).to_le_bytes());
            // Stored, made on Windows.
            header.extend([0, 0, name.len() as u8]);
            header.extend(name.as_bytes());
            block(&mut out, &header);
            out.extend(text.as_bytes());
        }
        block(&mut out, &[5, 0, 0]);
        out
    }

    #[cfg(windows)]
    #[test]
    fn unpacks_rar() {
        let root = std::env::temp_dir().join(format!("atlas-rar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let archive = root.join("Çalışma 漢.rar");
        let bytes = rar(&[("inner/ö.txt", "one"), ("top.txt", "two")]);
        std::fs::write(&archive, &bytes).unwrap();
        let to = unpack(&archive).unwrap();
        assert_eq!(to, root.join("Çalışma 漢"));
        let read = |path: PathBuf| std::fs::read_to_string(path).unwrap();
        assert_eq!(read(to.join("inner").join("ö.txt")), "one");
        assert_eq!(read(to.join("top.txt")), "two");
        // A download that was cut off leaves nothing behind.
        std::fs::write(root.join("Cut.rar"), &bytes[..bytes.len() / 2]).unwrap();
        assert!(unpack(&root.join("Cut.rar")).is_err());
        assert!(!root.join("Cut").exists());
        assert!(!root.join("Cut.extracting").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
