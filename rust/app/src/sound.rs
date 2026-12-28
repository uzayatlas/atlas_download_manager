//! `BaseNotificationSound` and `DesktopNotificationSound`: the sound of a notification. Each kind
//! has its file in the settings (`errorNotificationSound`, `successNotificationSound`, the
//! general one for the rest), played when `notificationSound` is on; with no file, or one that
//! cannot be played, the system beeps (`Toolkit.beep`). Java's `AudioSystem` plays WAV files,
//! as `PlaySoundW` does.

use std::path::Path;

/// `NotificationType`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The running update check; shown without a sound.
    Loading,
    Info,
    Success,
    Error,
    // No notification of the app is of this kind yet.
    #[allow(dead_code)]
    Warning,
}

impl Kind {
    /// The setting with the file of this kind (`getNotificationAudioSource`).
    pub fn setting(self) -> &'static str {
        match self {
            Kind::Error => "errorNotificationSound",
            Kind::Success => "successNotificationSound",
            Kind::Info | Kind::Warning | Kind::Loading => "generalNotificationSound",
        }
    }
}

/// `play`: the kind's sound, when the settings turn sounds on or `force` asks for it.
pub fn play(config: &Path, kind: Kind, force: bool) {
    let file = crate::settings::text_at(config, kind.setting());
    if !force && !crate::settings::flag_at(config, "notificationSound") {
        return;
    }
    actual_play(&file);
}

/// `actualPlay`: the file, played without waiting; a beep for a blank or unplayable one.
pub fn actual_play(file: &str) {
    if file.trim().is_empty() || !play_file(Path::new(file)) {
        beep();
    }
}

/// Whether the file starts with the header of a WAV file (`RIFF`, size, `WAVE`).
#[cfg(windows)]
fn is_wave(file: &Path) -> bool {
    use std::io::Read;
    let mut header = [0u8; 12];
    std::fs::File::open(file).is_ok_and(|mut f| f.read_exact(&mut header).is_ok())
        && header.starts_with(b"RIFF")
        && header.ends_with(b"WAVE")
}

#[cfg(windows)]
fn play_file(file: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_NODEFAULT};
    // An asynchronous PlaySound answers success for any existing file, playable or not.
    if !is_wave(file) {
        return false;
    }
    let wide: Vec<u16> = file
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `wide` is a NUL-terminated path; with `SND_ASYNC` PlaySound copies what it needs
    // before it returns.
    unsafe {
        PlaySoundW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            SND_FILENAME | SND_ASYNC | SND_NODEFAULT,
        ) != 0
    }
}

#[cfg(not(windows))]
fn play_file(_file: &Path) -> bool {
    false
}

/// `Toolkit.beep`: `MessageBeep(MB_OK)` on Windows.
#[cfg(windows)]
fn beep() {
    use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows_sys::Win32::UI::WindowsAndMessaging::MB_OK;
    // SAFETY: no pointers; a failure only means no sound.
    unsafe {
        MessageBeep(MB_OK);
    }
}

#[cfg(not(windows))]
fn beep() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_read_their_setting() {
        assert_eq!(Kind::Error.setting(), "errorNotificationSound");
        assert_eq!(Kind::Success.setting(), "successNotificationSound");
        assert_eq!(Kind::Info.setting(), "generalNotificationSound");
        assert_eq!(Kind::Warning.setting(), "generalNotificationSound");
    }

    #[test]
    fn missing_or_non_wav_file_does_not_play() {
        assert!(!play_file(Path::new("Z:\\atlas-no-such-sound.wav")));
        let not_wav =
            std::env::temp_dir().join(format!("atlas-not-wav-{}.wav", std::process::id()));
        std::fs::write(&not_wav, b"not a wave file").unwrap();
        assert!(!play_file(&not_wav));
        std::fs::remove_file(&not_wav).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn wave_header() {
        let file = std::env::temp_dir().join(format!("atlas-wave-{}.wav", std::process::id()));
        let check = |bytes: &[u8]| {
            std::fs::write(&file, bytes).unwrap();
            is_wave(&file)
        };
        assert!(check(b"RIFF\x24\0\0\0WAVEfmt "));
        assert!(!check(b"RIFF\x24\0\0\0AVI LIST"));
        assert!(!check(b"RIFF"));
        assert!(!check(b""));
        std::fs::remove_file(&file).unwrap();
        assert!(!is_wave(&std::env::temp_dir()));
    }
}
