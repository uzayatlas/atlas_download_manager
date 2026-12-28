//! Speed limits (`utils/speedlimiter/`): `OkioCustomizedThrottler` and `SpeedLimiter`.
//!
//! A throttler hands out bytes at `bytes_per_second`, with a burst of `max_byte_count` and
//! waits of at least `wait_byte_count`. Changing the speed resets the allocation, so the new
//! speed applies at once. 0 means no limit. Each read takes from the download's own limiter
//! and then from the global one, as Kotlin wraps the connection's source in both.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::sync::Notify;

const NANOS_PER_SECOND: i64 = 1_000_000_000;

#[derive(Debug)]
struct State {
    /// The time (ns since `start`) that every byte given out so far is paid for.
    allocated_until: i64,
    bytes_per_second: i64,
    wait_byte_count: i64,
    max_byte_count: i64,
}

impl State {
    fn nanos_to_bytes(&self, nanos: i64) -> i64 {
        // Okio multiplies in `Long`; i128 avoids its overflow on long idle times.
        i64::try_from(
            i128::from(nanos) * i128::from(self.bytes_per_second) / i128::from(NANOS_PER_SECOND),
        )
        .unwrap_or(i64::MAX)
    }

    fn bytes_to_nanos(&self, bytes: i64) -> i64 {
        bytes * NANOS_PER_SECOND / self.bytes_per_second
    }

    /// `byteCountOrWaitNanos`: the bytes to take now, or minus the nanoseconds to wait.
    fn byte_count_or_wait_nanos(&mut self, now: i64, byte_count: i64) -> i64 {
        if self.bytes_per_second == 0 {
            return byte_count;
        }
        let idle_in_nanos = (self.allocated_until - now).max(0);
        let immediate_bytes = self.max_byte_count - self.nanos_to_bytes(idle_in_nanos);
        if immediate_bytes >= byte_count {
            self.allocated_until = now + idle_in_nanos + self.bytes_to_nanos(byte_count);
            return byte_count;
        }
        if immediate_bytes >= self.wait_byte_count {
            self.allocated_until = now + self.bytes_to_nanos(self.max_byte_count);
            return immediate_bytes;
        }
        let min_byte_count = self.wait_byte_count.min(byte_count);
        let min_wait_nanos =
            idle_in_nanos + self.bytes_to_nanos(min_byte_count - self.max_byte_count);
        if min_wait_nanos == 0 {
            self.allocated_until = now + self.bytes_to_nanos(self.max_byte_count);
            return min_byte_count;
        }
        -min_wait_nanos
    }
}

/// `SpeedLimiter` over `OkioCustomizedThrottler`.
#[derive(Debug)]
pub struct Throttler {
    start: Instant,
    state: Mutex<State>,
    changed: Notify,
}

impl Default for Throttler {
    fn default() -> Self {
        Self::new()
    }
}

impl Throttler {
    pub fn new() -> Self {
        Throttler {
            start: Instant::now(),
            state: Mutex::new(State {
                allocated_until: 0,
                bytes_per_second: 0,
                wait_byte_count: 8 * 1024,
                max_byte_count: 256 * 1024,
            }),
            changed: Notify::new(),
        }
    }

    fn now(&self) -> i64 {
        i64::try_from(self.start.elapsed().as_nanos()).unwrap_or(i64::MAX)
    }

    /// `bytesPerSecond(bytesPerSecond, changeImmediately = true)`; 0 for no limit, and a
    /// negative value counts as 0 (Kotlin's `require` would throw).
    pub fn set_bytes_per_second(&self, bytes_per_second: i64) {
        let now = self.now();
        let mut st = self.state.lock().expect("throttler lock");
        st.allocated_until = now;
        st.bytes_per_second = bytes_per_second.max(0);
        drop(st);
        self.changed.notify_waiters();
    }

    pub fn bytes_per_second(&self) -> i64 {
        self.state.lock().expect("throttler lock").bytes_per_second
    }

    /// `take`: up to `byte_count` bytes (at least 1), waiting while none are free. A speed
    /// change wakes the wait (`condition.signalAll()`).
    pub async fn take(&self, byte_count: i64) -> i64 {
        loop {
            let notified = self.changed.notified();
            let wait = {
                let now = self.now();
                let mut st = self.state.lock().expect("throttler lock");
                let r = st.byte_count_or_wait_nanos(now, byte_count);
                if r >= 0 {
                    return r;
                }
                -r
            };
            let wait = Duration::from_nanos(u64::try_from(wait).unwrap_or(u64::MAX));
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = notified => {}
            }
        }
    }
}

/// One read through the download's limiter and then the global one: how many of `want`
/// bytes may be read now.
pub(crate) async fn take(job: &Throttler, global: &Throttler, want: i64) -> i64 {
    let n = job.take(want).await;
    global.take(n).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(bps: i64) -> State {
        State {
            allocated_until: 0,
            bytes_per_second: bps,
            wait_byte_count: 8 * 1024,
            max_byte_count: 256 * 1024,
        }
    }

    #[test]
    fn no_limit_gives_everything() {
        let mut s = state(0);
        assert_eq!(s.byte_count_or_wait_nanos(0, 1 << 30), 1 << 30);
    }

    /// The burst, the wait and the refill of `byteCountOrWaitNanos` at 1 MiB/s.
    #[test]
    fn bursts_then_waits_like_okio() {
        let mut s = state(1024 * 1024);
        // A burst up to max_byte_count is given at once.
        assert_eq!(s.byte_count_or_wait_nanos(0, 256 * 1024), 256 * 1024);
        // Then nothing is free: wait for wait_byte_count bytes (8 KiB at 1 MiB/s = 7.8 ms).
        let r = s.byte_count_or_wait_nanos(0, 64 * 1024);
        assert_eq!(r, -(8 * 1024 * NANOS_PER_SECOND / (1024 * 1024)));
        // After 100 ms, 100 KiB are free again, more than wait_byte_count: they are given.
        let later = NANOS_PER_SECOND / 10;
        assert_eq!(s.byte_count_or_wait_nanos(later, 200 * 1024), 104_858);
    }

    #[tokio::test]
    async fn holds_the_rate() {
        let t = Throttler::new();
        t.set_bytes_per_second(512 * 1024);
        let started = Instant::now();
        let mut got = 0;
        // 256 KiB come at once (the burst), the next 256 KiB take about half a second.
        while got < 512 * 1024 {
            got += t.take(8192).await;
        }
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(400), "{took:?}");
        assert!(took < Duration::from_millis(900), "{took:?}");
    }

    #[tokio::test]
    async fn a_new_speed_wakes_the_waiters() {
        let t = std::sync::Arc::new(Throttler::new());
        t.set_bytes_per_second(1);
        t.take(256 * 1024).await;
        let waiter = {
            let t = t.clone();
            tokio::spawn(async move { t.take(8192).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        t.set_bytes_per_second(0);
        let got = tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("woken")
            .unwrap();
        assert_eq!(got, 8192);
    }
}
