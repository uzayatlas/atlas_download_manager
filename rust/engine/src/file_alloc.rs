//! `SparseFile` of the desktop: the file systems where a new file is made sparse
//! (`canWeCreateSparseFile`) and the sparse file itself (`createSparseFile`, Java's
//! `StandardOpenOption.SPARSE`).

use std::path::Path;

/// `fileSystemsSupportingSparseFiles`, lower case.
const SPARSE_FILE_SYSTEMS: &[&str] = &[
    // Windows
    "ntfs",
    "refs", // Linux / Unix
    "ext4",
    "ext3",
    "ext2",
    "xfs",
    "btrfs",
    "zfs",
    "reiserfs",
    "jfs",
    "f2fs",
    "ufs",
    "ufs2",
    "tmpfs",
    "overlayfs", // macOS
    "apfs",
    "hfs+", // Network file systems (if the server supports sparse files)
    "smb",
    "cifs",
    "nfs",
    "nfsv4",
];

/// `canWeCreateSparseFile`: the file system of the nearest existing path is one of the list.
pub(crate) fn can_create_sparse(file: &Path) -> bool {
    let Some(existing) = file.ancestors().find(|p| p.exists()) else {
        return false;
    };
    file_system_type(existing)
        .is_some_and(|t| SPARSE_FILE_SYSTEMS.contains(&t.to_lowercase().as_str()))
}

/// `createSparseFile`: a new empty file marked sparse; false when the file exists or cannot be
/// made. Java takes the sparse mark as a hint: a failure to set it still makes the file.
pub(crate) fn create_sparse(file: &Path) -> bool {
    let Ok(f) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
    else {
        return false;
    };
    set_sparse(&f);
    true
}

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// `FileStore.type()`: the file system name of the volume a path is on (`NTFS`, `FAT32`).
#[cfg(windows)]
fn file_system_type(path: &Path) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};

    let path = wide(path);
    let mut root = [0u16; 1024];
    // SAFETY: `path` is NUL-terminated and `root` is a buffer of the length passed.
    if unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
        return None;
    }
    let mut name = [0u16; 64];
    // SAFETY: `root` holds the NUL-terminated volume path just written; the null pointers are
    // outputs the API allows to be null; `name` is a buffer of the length passed.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    Some(String::from_utf16_lossy(&name[..len]))
}

/// `FSCTL_SET_SPARSE` on the open file; failures are ignored, as Java does.
#[cfg(windows)]
fn set_sparse(f: &std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
    let mut returned = 0u32;
    // SAFETY: the handle is the open file's; no input or output buffers are passed, and
    // `returned` is a valid `u32` for the byte count.
    unsafe {
        DeviceIoControl(
            f.as_raw_handle(),
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        );
    }
}

/// Windows first (ADR-006): elsewhere files are sparse when extended, so every file system
/// counts as one of the list.
#[cfg(not(windows))]
fn file_system_type(_path: &Path) -> Option<String> {
    Some("ext4".to_string())
}

#[cfg(not(windows))]
fn set_sparse(_f: &std::fs::File) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_folder_file_system() {
        let dir = std::env::temp_dir();
        let t = file_system_type(&dir).expect("file system of the temp folder");
        assert!(!t.is_empty());
        // A path that does not exist yet takes its nearest existing parent's file system.
        assert_eq!(
            can_create_sparse(&dir.join("atlas-no-such-folder").join("f")),
            can_create_sparse(&dir)
        );
    }

    #[test]
    fn sparse_file_is_new_only() {
        let file = std::env::temp_dir().join(format!("atlas-sparse-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        assert!(create_sparse(&file));
        assert!(!create_sparse(&file));
        #[cfg(windows)]
        if can_create_sparse(&file) {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x200;
            let attrs = std::fs::metadata(&file).unwrap().file_attributes();
            assert_ne!(attrs & FILE_ATTRIBUTE_SPARSE_FILE, 0);
        }
        std::fs::remove_file(&file).unwrap();
    }
}
