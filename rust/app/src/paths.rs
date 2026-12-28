//! Where the app keeps its data (ADR-009: `.atlasdm`; `.atlasdm-rs` until 2026-12-23, moved at
//! the first start). The rules are `AppInfo.dataDir` and `PortableUtil`: a writable `.atlasdm`
//! folder next to the executable, or the folder a `.portable` file there names, makes the app
//! portable; otherwise the data lives in `<home>/.atlasdm`.

use std::path::{Path, PathBuf};

pub const DATA_DIR_NAME: &str = ".atlasdm";
/// The name while the Kotlin app ran beside this one.
const OLD_DATA_DIR_NAME: &str = ".atlasdm-rs";
const PORTABLE_FILE_NAME: &str = ".portable";

#[derive(Debug, Clone)]
pub struct Paths {
    pub data: PathBuf,
}

impl Paths {
    pub fn detect() -> Self {
        let install = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let data = install
            .as_deref()
            .and_then(portable_data_dir)
            .unwrap_or_else(|| data_dir_in(&home()));
        Paths { data }
    }

    /// `DefinedPaths.configDir`: the lock and port files of the single instance.
    pub fn config(&self) -> PathBuf {
        self.data.join("config")
    }

    /// `DefinedPaths.downloadDbDir`: the downloads and their parts (ADR-015).
    pub fn download_db(&self) -> PathBuf {
        self.config().join("download_db")
    }

    /// `DefinedPaths.systemDir`.
    pub fn system(&self) -> PathBuf {
        self.data.join("system")
    }

    /// `DefinedPaths.updateDir`.
    pub fn update(&self) -> PathBuf {
        self.system().join("update")
    }

    /// `DefinedPaths.updateDownloadLocation`.
    pub fn update_downloads(&self) -> PathBuf {
        self.update().join("downloads")
    }

    /// `DefinedPaths.downloadDataDir` (`DownloadManager.downloadDataFolder`): HLS segments while
    /// they download.
    pub fn download_data(&self) -> PathBuf {
        self.system().join("downloadData")
    }
}

/// The data folder in `parent`, there or not. One with the old name gets the new one; while that
/// fails (an older app that still runs holds its files), the old one stays in use. When both are
/// there, the new one counts and the old one is left alone.
fn data_dir_in(parent: &Path) -> PathBuf {
    let (new, old) = (parent.join(DATA_DIR_NAME), parent.join(OLD_DATA_DIR_NAME));
    if new.exists() || !old.is_dir() {
        return new;
    }
    match std::fs::rename(&old, &new) {
        Ok(()) => new,
        // Another start of the app was faster.
        Err(_) if new.is_dir() => new,
        Err(e) => {
            eprintln!("can't rename {}: {e}", old.display());
            old
        }
    }
}

fn portable_data_dir(install: &Path) -> Option<PathBuf> {
    let default = data_dir_in(install);
    if default.is_dir() && std::fs::metadata(&default).is_ok_and(|m| !m.permissions().readonly()) {
        return Some(default);
    }
    let text = std::fs::read_to_string(install.join(PORTABLE_FILE_NAME)).ok()?;
    let text = text.trim();
    if text.is_empty() {
        eprintln!("getting custom portable path failed: {PORTABLE_FILE_NAME} file is empty");
        return None;
    }
    let path = PathBuf::from(text);
    Some(if path.is_absolute() {
        path
    } else {
        install.join(path)
    })
}

pub fn home() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `DefaultAppSettings.defaultDownloadFolder`: `<Downloads>/Atlas` (user, 2026-12-23).
pub fn default_download_folder() -> PathBuf {
    home().join("Downloads").join("Atlas")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_data_folder_gets_the_new_name() {
        let root = std::env::temp_dir().join(format!("atlas-data-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (new, old) = (root.join(".atlasdm"), root.join(".atlasdm-rs"));
        // Nothing there: the new name, and nothing is made; not portable.
        assert_eq!(data_dir_in(&root), new);
        assert!(!new.exists());
        assert_eq!(portable_data_dir(&root), None);

        let lock = old.join("config").join("app.lock");
        std::fs::create_dir_all(old.join("config")).unwrap();
        std::fs::write(&lock, "data").unwrap();
        // An older app runs: its folder stays in use.
        #[cfg(windows)]
        {
            let held = std::fs::File::open(&lock).unwrap();
            assert_eq!(data_dir_in(&root), old);
            assert!(lock.exists() && !new.exists());
            drop(held);
        }
        assert_eq!(portable_data_dir(&root), Some(new.clone()));
        assert!(!old.exists());
        let read = || std::fs::read_to_string(new.join("config").join("app.lock")).unwrap();
        assert_eq!(read(), "data");
        // Both: the new one, and nothing is lost.
        std::fs::create_dir_all(&old).unwrap();
        assert_eq!(data_dir_in(&root), new);
        assert!(old.exists());
        assert_eq!(read(), "data");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn folders_follow_defined_paths() {
        let paths = Paths {
            data: PathBuf::from("d"),
        };
        assert_eq!(paths.config(), Path::new("d/config"));
        assert_eq!(paths.download_db(), Path::new("d/config/download_db"));
        assert_eq!(paths.update_downloads(), Path::new("d/system/update/downloads"));
        assert_eq!(paths.download_data(), Path::new("d/system/downloadData"));
    }
}
