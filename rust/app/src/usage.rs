//! The speed limit "when busy" (`SpeedLimitMode.EnabledWhenBessy`, `DesktopSystemUsageMonitor`,
//! `isInBackgroundFlow`): it holds while the user works at the computer in another program, and
//! goes while the computer is idle for 30 s or one of our windows is in front.

use std::path::PathBuf;
use std::time::Duration;

use atlas_engine::Engine;

/// `DEFAULT_IDLE_THRESHOLD`.
const IDLE: Duration = Duration::from_secs(30);
/// `checkInterval`.
const CHECK: Duration = Duration::from_secs(1);

/// Follows the use of the computer while the settings ask for it.
pub fn start(engine: Engine, config: PathBuf) {
    tokio::spawn(async move {
        let mut ticks = tokio::time::interval(CHECK);
        loop {
            ticks.tick().await;
            // In the other modes the limit is what the settings set.
            let Some(limit) = crate::integration::Settings::load(&config).busy_speed_limit else {
                continue;
            };
            let limit = if in_use(idle_time(), in_front()) {
                limit
            } else {
                0
            };
            if engine.global_speed_limit() != limit {
                engine.set_global_speed_limit(limit);
            }
        }
    });
}

/// `isUserInteracting && isInBackground`; an unknown idle time counts as idle.
fn in_use(idle: Option<Duration>, in_front: bool) -> bool {
    idle.is_some_and(|i| i < IDLE) && !in_front
}

/// `WindowsIdleTimeProvider`: the time since the last key, click or move in any program.
#[cfg(windows)]
fn idle_time() -> Option<Duration> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` has its size and lives through the call.
    if !unsafe { GetLastInputInfo(&mut info) }.as_bool() {
        return None;
    }
    // SAFETY: no arguments. The count starts again after 49.7 days, for both.
    let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() };
    Some(Duration::from_millis(now.wrapping_sub(info.dwTime).into()))
}

#[cfg(not(windows))]
fn idle_time() -> Option<Duration> {
    None
}

/// True when the window in front is one of this program.
#[cfg(windows)]
fn in_front() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    let mut process = 0;
    // SAFETY: a null or closed window leaves `process` 0.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    process == std::process::id()
}

#[cfg(not(windows))]
fn in_front() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_in_another_program_only() {
        let now = Some(Duration::from_secs(2));
        assert!(in_use(now, false));
        assert!(!in_use(now, true), "our window is in front");
        assert!(!in_use(Some(IDLE), false), "nobody is there");
        assert!(!in_use(None, false));
        #[cfg(windows)]
        assert!(idle_time().is_some());
        assert!(!in_front());
    }
}
