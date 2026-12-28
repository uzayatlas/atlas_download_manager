//! The speed meter of `DownloadMonitor` (`startSpeedMeter`, `averageDownloadSpeedFlow`,
//! `getSpeedOf`): once a second the bytes each download wrote since the last sample, and with
//! `useAverageSpeed` the mean of the last five samples of a download. The main list and the
//! progress windows read the same meter, as both read the one monitor in Kotlin.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

/// `saved(5)`.
const HISTORY: usize = 5;

#[derive(Default)]
struct Meter {
    /// The downloaded bytes of the last sample (`lastWrites`).
    last: HashMap<u64, i64>,
    /// The last samples, the newest last (`downloadSpeedFlow.saved(5)`).
    history: VecDeque<HashMap<u64, i64>>,
    average: bool,
}

impl Meter {
    fn sample(&mut self, writes: HashMap<u64, i64>) {
        let speeds = writes
            .iter()
            .map(|(id, &now)| {
                let speed = match self.last.get(id) {
                    // The download restarted: the last sample no longer counts.
                    Some(&before) if now < before => now,
                    Some(&before) => now - before,
                    // Seen for the first time.
                    None => 0,
                };
                (*id, speed)
            })
            .collect();
        self.last = writes;
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(speeds);
    }

    fn set_average(&mut self, on: bool) {
        if on && !self.average {
            // The average flow starts again from the current sample when it is subscribed.
            let newest = self.history.pop_back();
            self.history.clear();
            self.history.extend(newest);
        }
        self.average = on;
    }

    /// The speed of each download of the last sample.
    fn speeds(&self) -> HashMap<u64, i64> {
        let Some(newest) = self.history.back() else {
            return HashMap::new();
        };
        if !self.average {
            return newest.clone();
        }
        newest
            .keys()
            .map(|id| {
                let seen: Vec<i64> = self
                    .history
                    .iter()
                    .filter_map(|s| s.get(id).copied())
                    .collect();
                // `average().toLong()`: toward zero.
                let mean = seen.iter().map(|&v| v as f64).sum::<f64>() / seen.len() as f64;
                (*id, mean as i64)
            })
            .collect()
    }
}

thread_local! {
    static METER: RefCell<Meter> = RefCell::new(Meter {
        // `DefaultAppSettings.useAverageSpeed`.
        average: true,
        ..Meter::default()
    });
}

/// A sample of the downloaded bytes of every download, once a second.
pub fn sample(writes: impl IntoIterator<Item = (u64, i64)>) {
    METER.with(|m| m.borrow_mut().sample(writes.into_iter().collect()));
}

/// `useAverageSpeed` of the settings, at start and after a change.
pub fn set_average(on: bool) {
    METER.with(|m| m.borrow_mut().set_average(on));
}

/// The speed of every download in bytes per second, plain or averaged by the settings.
pub fn speeds() -> HashMap<u64, i64> {
    METER.with(|m| m.borrow().speeds())
}

/// The speed of a download, 0 before its first two samples.
pub fn speed(id: u64) -> i64 {
    speeds().get(&id).copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meter(average: bool) -> Meter {
        Meter {
            average,
            ..Meter::default()
        }
    }

    fn feed(m: &mut Meter, bytes: &[i64]) {
        for &b in bytes {
            m.sample(HashMap::from([(1, b)]));
        }
    }

    #[test]
    fn plain_speed_is_the_last_difference() {
        let mut m = meter(false);
        feed(&mut m, &[100, 300, 700]);
        assert_eq!(m.speeds()[&1], 400);
    }

    #[test]
    fn first_sample_is_zero_and_restart_counts_from_zero() {
        let mut m = meter(false);
        feed(&mut m, &[500]);
        assert_eq!(m.speeds()[&1], 0);
        feed(&mut m, &[40]);
        assert_eq!(m.speeds()[&1], 40);
    }

    #[test]
    fn average_of_the_last_five_samples() {
        let mut m = meter(true);
        // Samples 0, 10, 20, 30, 40, 50: the last five are 10..50.
        feed(&mut m, &[0, 10, 30, 60, 100, 150]);
        assert_eq!(m.speeds()[&1], 30);
        // Fewer samples than five: the mean of what there is, toward zero.
        let mut m = meter(true);
        feed(&mut m, &[0, 3, 7]);
        assert_eq!(m.speeds()[&1], 2);
    }

    #[test]
    fn average_skips_samples_without_the_download() {
        let mut m = meter(true);
        m.sample(HashMap::from([(2, 0)]));
        m.sample(HashMap::from([(2, 100)]));
        m.sample(HashMap::from([(1, 0), (2, 200)]));
        m.sample(HashMap::from([(1, 60), (2, 300)]));
        let s = m.speeds();
        assert_eq!(s[&1], 30);
        assert_eq!(s[&2], 75);
    }

    #[test]
    fn a_removed_download_has_no_speed() {
        let mut m = meter(true);
        m.sample(HashMap::from([(1, 0), (2, 0)]));
        m.sample(HashMap::from([(2, 10)]));
        assert!(!m.speeds().contains_key(&1));
    }

    #[test]
    fn turning_average_on_starts_from_the_current_sample() {
        let mut m = meter(false);
        feed(&mut m, &[0, 1000, 2000, 2010]);
        m.set_average(true);
        assert_eq!(m.speeds()[&1], 10);
        feed(&mut m, &[2040]);
        assert_eq!(m.speeds()[&1], 20);
    }
}
