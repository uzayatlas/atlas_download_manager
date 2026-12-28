//! What the UI asks of Windows: open a file, its folder or the "Open with" dialog
//! (`WindowsFileUtils`), read and write the clipboard (`ClipboardUtil`) and pick a folder or a
//! file.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::UI::Shell::{
    BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, ILCreateFromPathW, ILFree,
    OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO, SHBrowseForFolderW, SHGetPathFromIDListW,
    SHOpenFolderAndSelectItems, SHOpenWithDialog, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_NORMAL;

/// NUL-terminated UTF-16.
fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// `openFileInternal`: `cmd /c start /B "" "<path>"`, waited for.
pub fn open_file(file: &Path) -> io::Result<bool> {
    let status = Command::new("cmd")
        .raw_arg(format!("/c start /B \"\" \"{}\"", file.display()))
        .status()?;
    Ok(status.success())
}

/// `openWithViaNative`: the shell's "Open with" dialog.
pub fn open_with(file: &Path) -> bool {
    let path = wide(file.as_os_str());
    let info = OPENASINFO {
        pcszFile: path.as_ptr(),
        pcszClass: std::ptr::null(),
        oaifInFlags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC,
    };
    // SAFETY: `path` outlives the call; COM is set up and torn down on this thread.
    unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let result = SHOpenWithDialog(std::ptr::null_mut(), &info);
        CoUninitialize();
        result == 0
    }
}

/// `openFolderOfFileInternal`: the folder with the file selected, else `explorer /select,`.
pub fn open_folder_of_file(file: &Path) -> io::Result<bool> {
    if let Some(parent) = file.parent() {
        let folder = wide(parent.as_os_str());
        let path = wide(file.as_os_str());
        // SAFETY: the item lists are freed after the call; the strings outlive it.
        let shown = unsafe {
            CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
            let folder_list = ILCreateFromPathW(folder.as_ptr());
            let item = ILCreateFromPathW(path.as_ptr());
            let items = [item.cast_const()];
            let result = SHOpenFolderAndSelectItems(folder_list, 1, items.as_ptr(), 0);
            ILFree(folder_list);
            ILFree(item);
            CoUninitialize();
            result == 0
        };
        if shown {
            return Ok(true);
        }
    }
    let status = Command::new("cmd")
        .raw_arg(format!("/c explorer.exe /select, \"{}\"", file.display()))
        .status()?;
    Ok(status.success())
}

/// `openFolderInternal`: `ShellExecute(explore)`, else `explorer <folder>`.
pub fn open_folder(folder: &Path) -> io::Result<bool> {
    let verb = wide("explore".as_ref());
    let path = wide(folder.as_os_str());
    // SAFETY: the strings outlive the call.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_NORMAL,
        )
    };
    if result as isize > 32 {
        return Ok(true);
    }
    let status = Command::new("cmd")
        .raw_arg(format!("/c explorer.exe \"{}\"", folder.display()))
        .status()?;
    Ok(status.success())
}

/// `URLOpener.openUrl`: the link in the default browser. Only `http` and `https` links open:
/// `ShellExecute` would also run a program named by any other text.
pub fn open_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return false;
    }
    let verb = wide("open".as_ref());
    let target = wide(url.as_ref());
    // SAFETY: the strings outlive the call.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_NORMAL,
        )
    };
    result as isize > 32
}

/// `ClipboardUtil.copy`: the text as `CF_UNICODETEXT`.
pub fn copy_text(text: &str) -> bool {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the global memory is filled while locked and then owned by the clipboard.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let memory = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2);
        let mut copied = false;
        if !memory.is_null() {
            let target = GlobalLock(memory).cast::<u16>();
            if !target.is_null() {
                std::ptr::copy_nonoverlapping(units.as_ptr(), target, units.len());
                GlobalUnlock(memory);
                copied = !SetClipboardData(u32::from(CF_UNICODETEXT), memory as HANDLE).is_null();
            }
        }
        CloseClipboard();
        copied
    }
}

/// `ClipboardUtil.read`: the `CF_UNICODETEXT` text, `None` when there is none.
pub fn read_text() -> Option<String> {
    // SAFETY: the handle is only read while the clipboard is open and the memory locked.
    unsafe {
        if IsClipboardFormatAvailable(u32::from(CF_UNICODETEXT)) == 0
            || OpenClipboard(std::ptr::null_mut()) == 0
        {
            return None;
        }
        let memory = GetClipboardData(u32::from(CF_UNICODETEXT));
        let mut text = None;
        if !memory.is_null() {
            let source = GlobalLock(memory).cast::<u16>().cast_const();
            if !source.is_null() {
                let mut len = 0;
                while *source.add(len) != 0 {
                    len += 1;
                }
                text = Some(String::from_utf16_lossy(std::slice::from_raw_parts(
                    source, len,
                )));
                GlobalUnlock(memory);
            }
        }
        CloseClipboard();
        text
    }
}

/// The folder picker of the location field: the shell's folder browser, starting nowhere in
/// particular; `None` when it is closed.
pub fn pick_folder(title: &str) -> Option<String> {
    let title = wide(title.as_ref());
    let info = BROWSEINFOW {
        hwndOwner: std::ptr::null_mut(),
        pidlRoot: std::ptr::null_mut(),
        pszDisplayName: std::ptr::null_mut(),
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: None,
        lParam: 0,
        iImage: 0,
    };
    let mut path = [0u16; 32768];
    // SAFETY: `info` and the buffers outlive the calls; the item list is freed once read.
    unsafe {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let list = SHBrowseForFolderW(&info);
        let mut picked = None;
        if !list.is_null() {
            if SHGetPathFromIDListW(list, path.as_mut_ptr()) != 0 {
                let len = path.iter().position(|&u| u == 0).unwrap_or(path.len());
                picked = Some(String::from_utf16_lossy(&path[..len]));
            }
            CoTaskMemFree(list.cast_const().cast());
        }
        CoUninitialize();
        picked
    }
}

/// `rememberMyFilePickerLauncher` with one file type: the shell's open dialog for an existing
/// `*.<extension>` file, starting in `folder` when given; `None` when it is closed.
pub fn pick_file(title: &str, folder: Option<&Path>, extension: &str) -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
        OPENFILENAMEW,
    };
    let title = wide(title.as_ref());
    // `*.wav\0*.wav\0\0`: the pattern as its own name.
    let pattern = format!("*.{extension}");
    let filter: Vec<u16> = format!("{pattern}\0{pattern}\0\0").encode_utf16().collect();
    let folder = folder.map(|f| wide(f.as_os_str()));
    let mut path = [0u16; 32768];
    let mut info: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    info.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    info.lpstrFilter = filter.as_ptr();
    info.nFilterIndex = 1;
    info.lpstrFile = path.as_mut_ptr();
    info.nMaxFile = path.len() as u32;
    info.lpstrInitialDir = folder.as_ref().map_or(std::ptr::null(), |f| f.as_ptr());
    info.lpstrTitle = title.as_ptr();
    info.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
    // SAFETY: every string and the path buffer outlive the call; the sizes are theirs.
    if unsafe { GetOpenFileNameW(&mut info) } == 0 {
        return None;
    }
    let len = path.iter().position(|&u| u == 0).unwrap_or(path.len());
    Some(String::from_utf16_lossy(&path[..len]))
}

/// Lets another process bring its window to the front (`AllowSetForegroundWindow`).
pub fn allow_foreground() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
    // SAFETY: no pointers; a failure only leaves the window behind the others.
    unsafe {
        AllowSetForegroundWindow(ASFW_ANY);
    }
}

/// The pointer on the screen, in physical pixels (`MouseInfo.getPointerInfo().location`).
pub fn cursor_position() -> Option<(i32, i32)> {
    let mut point = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    // SAFETY: `point` is a valid out pointer for the call.
    let ok = unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point) };
    (ok != 0).then_some((point.x, point.y))
}

/// `AppInfo.displayName`, the value name under `Run`.
const AUTO_START_NAME: &str = "Atlas Download Manager";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Closes the console window Windows made for this process alone (a start from Explorer or with
/// the system); one that a terminal shares stays. `windows/app.manifest` avoids it from Windows 11
/// 24H2 on.
pub fn leave_own_console() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut ids = [0u32; 2];
    // SAFETY: the buffer holds the two ids it is said to hold; 1 means only this process.
    unsafe {
        if GetConsoleProcessList(ids.as_mut_ptr(), 2) == 1 {
            FreeConsole();
        }
    }
}

/// Programs started from now on do not get this one's input and output: an app that holds the
/// pipe of `download show | more` would keep that command waiting until the app closes.
pub fn keep_own_output() {
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: a standard handle of this process; an absent one only makes the call fail.
        unsafe {
            SetHandleInformation(GetStdHandle(id), HANDLE_FLAG_INHERIT, 0);
        }
    }
}

/// `WindowsRegistry.setValueInRegistry`: the default value of a key of the user, made if needed.
pub fn set_user_key(key: &str, value: &std::ffi::OsStr) -> std::io::Result<()> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    let key = wide(std::ffi::OsStr::new(key));
    let data = wide(value);
    // SAFETY: NUL-terminated UTF-16 buffers alive for the call; the data size is its length in
    // bytes, terminator included; no name is the default value.
    let code = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            std::ptr::null(),
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    };
    registry_result(code)
}

/// `WindowsRegistry.removePathInRegistry`: deletes a key of the user that has no keys in it.
pub fn delete_user_key(key: &str) -> std::io::Result<()> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyW};
    let key = wide(std::ffi::OsStr::new(key));
    // SAFETY: a NUL-terminated UTF-16 buffer alive for the call.
    registry_result(unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, key.as_ptr()) })
}

fn registry_result(code: u32) -> std::io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(code as i32))
    }
}

/// A text value under `HKEY_CURRENT_USER`.
pub fn registry_text(key: &str, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let (key, name) = (wide(key.as_ref()), wide(name.as_ref()));
    let mut text = [0u16; 1024];
    let mut bytes = (text.len() * 2) as u32;
    // SAFETY: NUL-terminated names, and a buffer of the size the call is told.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let len = text.iter().position(|&u| u == 0)?;
    (status == 0).then(|| String::from_utf16_lossy(&text[..len]))
}

/// The browsers Windows knows, of the computer and of the user: the name and the command of each.
pub fn registered_browsers() -> Vec<(String, String)> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW,
        RegGetValueW, RegOpenKeyExW,
    };
    let list = wide(r"Software\Clients\StartMenuInternet".as_ref());
    let mut found = Vec::new();
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let mut clients = std::ptr::null_mut();
        // SAFETY: a NUL-terminated name and a place for the handle, closed below.
        if unsafe { RegOpenKeyExW(root, list.as_ptr(), 0, KEY_READ, &mut clients) } != 0 {
            continue;
        }
        let default_value = |key: &[u16]| {
            let mut text = [0u16; 1024];
            let mut bytes = (text.len() * 2) as u32;
            // SAFETY: a NUL-terminated name, and a buffer of the size the call is told.
            let status = unsafe {
                RegGetValueW(
                    clients,
                    key.as_ptr(),
                    std::ptr::null(),
                    RRF_RT_REG_SZ,
                    std::ptr::null_mut(),
                    text.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            let len = text.iter().position(|&u| u == 0)?;
            (status == 0).then(|| String::from_utf16_lossy(&text[..len]))
        };
        for index in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            // SAFETY: a buffer of the size the call is told; the other outputs are not wanted.
            let status = unsafe {
                RegEnumKeyExW(
                    clients,
                    index,
                    name.as_mut_ptr(),
                    &mut len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status != 0 {
                break;
            }
            let key = String::from_utf16_lossy(&name[..len as usize]);
            let command = default_value(&wide(format!(r"{key}\shell\open\command").as_ref()));
            if let Some(command) = command {
                let title = default_value(&wide(key.as_ref())).filter(|t| !t.is_empty());
                found.push((title.unwrap_or(key), command));
            }
        }
        // SAFETY: opened above.
        unsafe { RegCloseKey(clients) };
    }
    found
}

/// `WindowsStartupDesktop.install` / `uninstall` (`AutoStartManager.startOnBoot`): the value
/// `"<exe>" --background` under `HKCU\...\Run`, or no value. Errors are dropped, as in Kotlin.
pub fn set_auto_start(on: bool) {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW,
    };
    let key = wide(std::ffi::OsStr::new(RUN_KEY));
    let name = wide(std::ffi::OsStr::new(AUTO_START_NAME));
    if on {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let data = wide(std::ffi::OsStr::new(&format!(
            "\"{}\" --background",
            exe.display()
        )));
        // SAFETY: every pointer is a NUL-terminated UTF-16 buffer alive for the call; the data
        // size is its length in bytes, terminator included.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            );
        }
    } else {
        // SAFETY: NUL-terminated UTF-16 buffers alive for the call.
        unsafe {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr());
        }
    }
}
