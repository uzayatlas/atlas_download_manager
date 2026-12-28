//! `IDiskStat.getRemainingSpace`: `java.io.File.getFreeSpace`, the free bytes of the drive a
//! path is on, or 0 when the path does not exist or the call fails.

use std::path::Path;

#[cfg(windows)]
pub fn free_space(path: &Path) -> i64 {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    if !path.exists() {
        return 0;
    }
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut total_free: u64 = 0;
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that lives through the call; the two
    // null pointers are optional outputs the API allows to be null, and `total_free` is a
    // valid `u64` for it to write.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut total_free,
        )
    };
    if ok == 0 {
        return 0;
    }
    // `WinNTFileSystem.getSpace(SPACE_FREE)` reads the total free bytes, not the bytes free
    // to this user.
    i64::try_from(total_free).unwrap_or(i64::MAX)
}

/// Windows first (ADR-006): elsewhere the check passes until `statvfs` is ported.
#[cfg(not(windows))]
pub fn free_space(_path: &Path) -> i64 {
    i64::MAX
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_has_room_and_a_missing_one_none() {
        assert!(free_space(&std::env::temp_dir()) > 0);
        if cfg!(windows) {
            assert_eq!(free_space(Path::new("Z:\\atlas-does-not-exist\\x")), 0);
        }
    }
}
