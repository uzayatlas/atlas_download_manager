//! `PowerActionManager` and `PowerActionComponent`: shutting the computer down when a download
//! (or later a queue) ends. A window counts 30 seconds down; Şimdi Kapat does it at once, İptal
//! stops it. Before the shutdown every download stops (`stopAnything`). With the environment
//! variable `ATLAS_POWER_DRY_RUN` set, the shutdown is only printed (tests never shut down).

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use slint::ComponentHandle;

use crate::ui::PowerWindow;

/// `PowerActionConfig.Delay`: 30 s.
const DELAY: Duration = Duration::from_secs(30);

thread_local! {
    static OPEN: RefCell<Option<(PowerWindow, slint::Timer)>> = const { RefCell::new(None) };
}

/// `PowerActionReason`.
#[derive(Debug, Clone, Copy)]
pub enum Reason {
    DownloadFinished,
    QueueWorkFinished,
    QueueEndTimeReached,
}

impl Reason {
    fn text(self) -> &'static str {
        match self {
            Reason::DownloadFinished => crate::tr::t("system_shutdown_download_finished"),
            Reason::QueueWorkFinished => crate::tr::t("system_shutdown_reason_queue_completed"),
            Reason::QueueEndTimeReached => {
                crate::tr::t("system_shutdown_reason_queue_end_time_reached")
            }
        }
    }
}

/// `initiatePowerAction`: the countdown window (a new one replaces the open one).
pub fn initiate(reason: Reason) {
    dismiss();
    let Ok(w) = PowerWindow::new() else {
        return;
    };
    crate::ui::translate(&w);
    w.set_reason(reason.text().into());
    w.set_seconds(format!("{:02}", DELAY.as_secs()).into());
    w.on_drag({
        let weak = w.as_weak();
        move || {
            if let Some(w) = weak.upgrade() {
                crate::add::drag(w.window());
            }
        }
    });
    w.on_cancel(dismiss);
    w.on_now(perform);
    let started = Cell::new(Instant::now());
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(1000 / 33),
        {
            let weak = w.as_weak();
            move || {
                let Some(w) = weak.upgrade() else {
                    return;
                };
                if w.get_failed() || w.get_shutting_down() {
                    return;
                }
                // The countdown starts when the archives are unpacked.
                if crate::extract::busy() {
                    started.set(Instant::now());
                }
                let left = DELAY.saturating_sub(started.get().elapsed());
                w.set_progress(left.as_secs_f32() / DELAY.as_secs_f32());
                w.set_seconds(format!("{:02}", left.as_secs()).into());
                if left.is_zero() {
                    perform();
                }
            }
        },
    );
    if w.show().is_ok() {
        crate::add::center(&w, 450.0, 200.0);
    }
    OPEN.with(|o| *o.borrow_mut() = Some((w, timer)));
}

/// `dismissPowerAction`.
pub fn dismiss() {
    OPEN.with(|o| {
        if let Some((w, timer)) = o.borrow_mut().take() {
            timer.stop();
            let _ = w.hide();
        }
    });
}

/// `performPowerAction`: stop every download, wait a second, shut down; a failure shows in the
/// window.
fn perform() {
    let Some(w) = OPEN.with(|o| o.borrow().as_ref().map(|(w, _)| w.clone_strong())) else {
        return;
    };
    if w.get_shutting_down() {
        return;
    }
    w.set_shutting_down(true);
    let Some(shared) = crate::add::shared() else {
        return;
    };
    let (engine, manual, queues) = (
        shared.engine.clone(),
        shared.manual.clone(),
        shared.queues.clone(),
    );
    shared.runtime.spawn(async move {
        crate::ui::stop_anything(&engine, &manual, &queues).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        let result = shutdown();
        let _ = slint::invoke_from_event_loop(move || match result {
            Ok(()) => dismiss(),
            Err(e) => OPEN.with(|o| {
                if let Some((w, _)) = &*o.borrow() {
                    w.set_failed(true);
                    w.set_shutting_down(false);
                    w.set_error_text(if e.trim().is_empty() {
                        crate::tr::t("unknown_error").into()
                    } else {
                        e.into()
                    });
                }
            }),
        });
    });
}

/// `PowerActionWindows.shutdown`: `shutdown /s /t 0`.
fn shutdown() -> Result<(), String> {
    if std::env::var_os("ATLAS_POWER_DRY_RUN").is_some() {
        eprintln!("power action (dry run): shutdown /s /t 0");
        return Ok(());
    }
    let status = std::process::Command::new("shutdown")
        .args(["/s", "/t", "0"])
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("shutdown: {status}"))
    }
}
