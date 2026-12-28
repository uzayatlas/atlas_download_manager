//! `UpdateTaskBar` of the download window: the progress on its task bar button
//! (`java.awt.Taskbar`, which uses `ITaskbarList3` on Windows). The completion window has none.

use atlas_engine::{DownloadError, JobStatus, Snapshot};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    ITaskbarList3, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL, TBPF_PAUSED,
    TBPFLAG, TaskbarList,
};

/// `setWindowProgressState`.
fn state(s: &Snapshot) -> TBPFLAG {
    match &s.job_status {
        JobStatus::Canceled(DownloadError::Cancelled) => TBPF_PAUSED,
        JobStatus::Canceled(_) => TBPF_ERROR,
        JobStatus::Downloading | JobStatus::Retrying if s.percent().is_some() => TBPF_NORMAL,
        JobStatus::Downloading
        | JobStatus::Retrying
        | JobStatus::Resuming
        | JobStatus::PreparingFile => TBPF_INDETERMINATE,
        JobStatus::Finished | JobStatus::Idle => TBPF_NOPROGRESS,
    }
}

thread_local! {
    static TASKBAR: Option<ITaskbarList3> = create();
}

fn create() -> Option<ITaskbarList3> {
    // SAFETY: COM runs on this thread since winit opened its first window (`OleInitialize`);
    // without it the call only fails.
    unsafe {
        let list: ITaskbarList3 =
            CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok()?;
        list.HrInit().ok()?;
        Some(list)
    }
}

/// Called at each refresh of the window: the button may not exist yet at the first ones, and
/// Explorer makes a new one after a restart. Failures are ignored (`runCatching`).
pub fn show(window: &slint::Window, s: &Snapshot) {
    let Some(hwnd) = crate::dnd::native_window(window) else {
        return;
    };
    TASKBAR.with(|t| {
        let Some(taskbar) = t else {
            return;
        };
        // SAFETY: a window of this thread and a live COM object. The value comes first: it
        // turns an unknown progress into a normal one.
        unsafe {
            if let Some(p) = s.percent() {
                let _ = taskbar.SetProgressValue(hwnd, p.clamp(0, 100) as u64, 100);
            }
            let _ = taskbar.SetProgressState(hwnd, state(s));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use atlas_engine::ItemStatus;

    #[test]
    fn states_as_in_kotlin() {
        let of = |job, length| {
            let s = crate::sort::tests::item(1, "a", ItemStatus::Downloading, job, length, 5);
            state(&s)
        };
        assert_eq!(of(JobStatus::Downloading, 10), TBPF_NORMAL);
        assert_eq!(of(JobStatus::Downloading, -1), TBPF_INDETERMINATE);
        assert_eq!(of(JobStatus::Resuming, 10), TBPF_INDETERMINATE);
        assert_eq!(of(JobStatus::PreparingFile, 10), TBPF_INDETERMINATE);
        assert_eq!(of(JobStatus::Idle, 10), TBPF_NOPROGRESS);
        let paused = JobStatus::Canceled(DownloadError::Cancelled);
        assert_eq!(of(paused, 10), TBPF_PAUSED);
        let failed = JobStatus::Canceled(DownloadError::GotAWebPage);
        assert_eq!(of(failed, 10), TBPF_ERROR);
    }
}
