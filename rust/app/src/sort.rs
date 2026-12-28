//! The sort of the download list (`DownloadListCells` comparators, `Sort.sorted`); the columns
//! and the saved state are in `table.rs`.

use std::cmp::Ordering;
use std::collections::HashMap;

use atlas_engine::{ItemStatus, JobStatus, Snapshot};

/// `Sort(cell, isDescending)`: the cell id as Kotlin writes it (`"Date Added"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sort {
    pub cell: String,
    pub descending: bool,
}

/// `Sort.DEFAULT_IS_DESCENDING`.
pub const DEFAULT_IS_DESCENDING: bool = true;

impl Sort {
    /// `MaybeSortableCell` click: the same cell turns around, another starts descending.
    pub fn clicked(current: Option<&Sort>, cell: &str) -> Sort {
        match current {
            Some(s) if s.cell == cell => Sort {
                cell: cell.into(),
                descending: !s.descending,
            },
            _ => Sort {
                cell: cell.into(),
                descending: DEFAULT_IS_DESCENDING,
            },
        }
    }
}

/// `DownloadJobStatus.order` of `statusOrFinished()`.
fn status_order(s: &Snapshot) -> i32 {
    if s.status == ItemStatus::Completed {
        return 3;
    }
    match s.job_status {
        JobStatus::Downloading | JobStatus::Retrying | JobStatus::Resuming => 0,
        JobStatus::PreparingFile => 1,
        JobStatus::Idle | JobStatus::Canceled(_) => 2,
        JobStatus::Finished => 3,
    }
}

/// `percent`: 0 when unknown.
fn percent(s: &Snapshot) -> i32 {
    s.percent().unwrap_or(0)
}

/// `remainingTime`: seconds, `Long.MAX_VALUE` without a size or a speed.
fn remaining(s: &Snapshot, speed: i64) -> i64 {
    s.remaining(speed).unwrap_or(i64::MAX)
}

/// Kotlin `String.compareTo`: UTF-16 code units.
pub(crate) fn utf16_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// The cell's comparator, ascending; `None` for a cell this list cannot sort by.
fn compare(cell: &str, a: &Snapshot, b: &Snapshot, speeds: &HashMap<u64, i64>) -> Ordering {
    let speed = |s: &Snapshot| {
        if s.status == ItemStatus::Completed {
            0
        } else {
            speeds.get(&s.id).copied().unwrap_or(0)
        }
    };
    match cell {
        "Name" => utf16_cmp(&a.name, &b.name),
        "Size" => a.content_length.cmp(&b.content_length),
        "Status" => (status_order(a), percent(a)).cmp(&(status_order(b), percent(b))),
        "Speed" => speed(a).cmp(&speed(b)),
        "Time Left" => remaining(a, speed(a)).cmp(&remaining(b, speed(b))),
        "Date Added" => a.date_added.cmp(&b.date_added),
        "Date Started" => a.start_time.cmp(&b.start_time),
        "Date Finished" => a.complete_time.cmp(&b.complete_time),
        "Location" => utf16_cmp(&a.folder.to_string_lossy(), &b.folder.to_string_lossy()),
        _ => Ordering::Equal,
    }
}

/// `Sort.sorted`: a stable sort; descending reverses the comparator, so equal items keep
/// their order either way.
pub fn sort(list: &mut [&Snapshot], sort: Option<&Sort>, speeds: &HashMap<u64, i64>) {
    let Some(sort) = sort else {
        return;
    };
    list.sort_by(|a, b| {
        let o = compare(&sort.cell, a, b, speeds);
        if sort.descending { o.reverse() } else { o }
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn item(
        id: u64,
        name: &str,
        status: ItemStatus,
        job: JobStatus,
        len: i64,
        dl: i64,
    ) -> Snapshot {
        Snapshot {
            id,
            kind: atlas_engine::Kind::Http,
            link: String::new(),
            folder: Default::default(),
            name: name.into(),
            status,
            job_status: job,
            content_length: len,
            downloaded: dl,
            error: None,
            speed_limit: 0,
            date_added: id as i64,
            start_time: None,
            complete_time: None,
            supports_resume: None,
            connections: None,
            parts: Vec::new(),
            duration: None,
            prepare_percent: None,
        }
    }

    fn ids(list: &[&Snapshot]) -> Vec<u64> {
        list.iter().map(|s| s.id).collect()
    }

    #[test]
    fn click_turns_around_or_starts_descending() {
        let s = Sort::clicked(None, "Name");
        assert!(s.descending);
        let s = Sort::clicked(Some(&s), "Name");
        assert!(!s.descending);
        let s = Sort::clicked(Some(&s), "Size");
        assert_eq!(
            s,
            Sort {
                cell: "Size".into(),
                descending: true
            }
        );
    }

    #[test]
    fn status_orders_running_preparing_paused_finished_then_percent() {
        let a = item(1, "a", ItemStatus::Completed, JobStatus::Idle, 10, 10);
        let b = item(2, "b", ItemStatus::Paused, JobStatus::Idle, 100, 50);
        let c = item(3, "c", ItemStatus::Paused, JobStatus::Idle, 100, 20);
        let d = item(
            4,
            "d",
            ItemStatus::Downloading,
            JobStatus::Downloading,
            -1,
            5,
        );
        let e = item(
            5,
            "e",
            ItemStatus::Downloading,
            JobStatus::PreparingFile,
            10,
            0,
        );
        let mut list = vec![&a, &b, &c, &d, &e];
        let asc = Sort {
            cell: "Status".into(),
            descending: false,
        };
        sort(&mut list, Some(&asc), &HashMap::new());
        assert_eq!(ids(&list), [4, 5, 3, 2, 1]);
    }

    #[test]
    fn descending_keeps_equal_items_in_order() {
        let a = item(1, "x", ItemStatus::Paused, JobStatus::Idle, 5, 0);
        let b = item(2, "x", ItemStatus::Paused, JobStatus::Idle, 5, 0);
        let c = item(3, "y", ItemStatus::Paused, JobStatus::Idle, 9, 0);
        let mut list = vec![&a, &b, &c];
        let desc = Sort {
            cell: "Size".into(),
            descending: true,
        };
        sort(&mut list, Some(&desc), &HashMap::new());
        assert_eq!(ids(&list), [3, 1, 2]);
    }

    #[test]
    fn time_left_without_speed_goes_last() {
        let a = item(
            1,
            "a",
            ItemStatus::Downloading,
            JobStatus::Downloading,
            100,
            0,
        );
        let b = item(
            2,
            "b",
            ItemStatus::Downloading,
            JobStatus::Downloading,
            100,
            50,
        );
        let c = item(3, "c", ItemStatus::Paused, JobStatus::Idle, 100, 0);
        let speeds = HashMap::from([(1, 10), (2, 10)]);
        let mut list = vec![&c, &a, &b];
        let asc = Sort {
            cell: "Time Left".into(),
            descending: false,
        };
        sort(&mut list, Some(&asc), &speeds);
        assert_eq!(ids(&list), [2, 1, 3]);
    }

    #[test]
    fn name_compares_utf16_units() {
        // U+FF21 is one unit above the surrogates of U+1F600 in UTF-16, below it in UTF-8.
        let a = item(1, "\u{FF21}", ItemStatus::Paused, JobStatus::Idle, 0, 0);
        let b = item(2, "\u{1F600}", ItemStatus::Paused, JobStatus::Idle, 0, 0);
        let mut list = vec![&a, &b];
        let asc = Sort {
            cell: "Name".into(),
            descending: false,
        };
        sort(&mut list, Some(&asc), &HashMap::new());
        assert_eq!(ids(&list), [2, 1]);
    }
}
