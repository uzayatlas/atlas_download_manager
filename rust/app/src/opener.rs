//! `DownloadItemOpener` of `AppComponent` with the checks of `BaseHomeComponent.openFile` and
//! `openWith`: open a download's file, open it with another program, or show it in its folder;
//! what fails becomes an error notification (`cant_open_file`, `cant_open_folder`) with the
//! reason, as `FileUtilsBase.preparedFile` gives it for a missing path (`<path> not found`).

use std::path::{Path, PathBuf};

use atlas_engine::{ItemStatus, Snapshot};

use crate::notifications::{Kind, send};

/// `preparedFile`: the absolute path, which must exist.
fn prepared(file: &Path) -> Result<PathBuf, String> {
    let file = std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf());
    if file.exists() {
        Ok(file)
    } else {
        Err(format!("{} not found", file.display()))
    }
}

fn failed(tag: &str, title: &str, reason: Option<String>) {
    let reason = reason.unwrap_or_else(|| crate::tr::t("unknown_error").to_string());
    send(tag, title, &reason, Kind::Error);
}

/// `openFile` of the home page: an unfinished download says so, else `openDownloadItem`.
pub fn open_finished_file(s: &Snapshot) {
    if s.status != ItemStatus::Completed {
        send(
            "open_file",
            crate::tr::t("cant_open_file"),
            crate::tr::t("not_finished"),
            Kind::Error,
        );
        return;
    }
    open_file(s);
}

/// `openWith` of the home page.
pub fn open_finished_with(s: &Snapshot) {
    if s.status != ItemStatus::Completed {
        send(
            "open_with",
            crate::tr::t("cant_open_file"),
            crate::tr::t("not_finished"),
            Kind::Error,
        );
        return;
    }
    open_with(s);
}

/// `openDownloadItem`.
pub fn open_file(s: &Snapshot) {
    let result = prepared(&s.output_file()).and_then(|f| {
        #[cfg(windows)]
        return crate::shell::open_file(&f)
            .map(drop)
            .map_err(|e| e.to_string());
        #[cfg(not(windows))]
        return Ok(drop(f));
    });
    if let Err(reason) = result {
        failed("open_file", crate::tr::t("cant_open_file"), Some(reason));
    }
}

/// `openDownloadItemWith`.
pub fn open_with(s: &Snapshot) {
    match prepared(&s.output_file()) {
        Ok(f) => {
            #[cfg(windows)]
            crate::shell::open_with(&f);
            #[cfg(not(windows))]
            drop(f);
        }
        Err(reason) => failed("open_with", crate::tr::t("cant_open_file"), Some(reason)),
    }
}

/// `openDownloadItemFolder`: the file selected in its folder; while it is not finished the
/// `.part` file if there is one; else the folder.
pub fn open_folder(s: &Snapshot) {
    let file = s.output_file();
    let incomplete = atlas_engine::incomplete_file(&file, s.id);
    let result = if file.exists() {
        prepared(&file).and_then(|f| folder_of_file(&f))
    } else if incomplete.exists() && s.status != ItemStatus::Completed {
        prepared(&incomplete).and_then(|f| folder_of_file(&f))
    } else {
        prepared(&s.folder).and_then(|f| folder(&f))
    };
    if let Err(reason) = result {
        failed(
            "open_folder",
            crate::tr::t("cant_open_folder"),
            Some(reason),
        );
    }
}

fn folder_of_file(file: &Path) -> Result<(), String> {
    #[cfg(windows)]
    return crate::shell::open_folder_of_file(file)
        .map(drop)
        .map_err(|e| e.to_string());
    #[cfg(not(windows))]
    return Ok(drop(file));
}

fn folder(folder: &Path) -> Result<(), String> {
    #[cfg(windows)]
    return crate::shell::open_folder(folder)
        .map(drop)
        .map_err(|e| e.to_string());
    #[cfg(not(windows))]
    return Ok(drop(folder));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_path_reason() {
        let missing = std::env::temp_dir().join("atlas-no-such-download.bin");
        assert_eq!(
            prepared(&missing),
            Err(format!("{} not found", missing.display()))
        );
        assert!(prepared(&std::env::temp_dir()).is_ok());
    }
}
