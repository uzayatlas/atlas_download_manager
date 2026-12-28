//! The date cells of the list (`DateCell`, `useRelativeDateTime`): `prettifyRelativeTime` of
//! the calendar period between the date and now (`Instant.periodUntil` in UTC, the largest
//! unit), or `MyDateAndTimeFormats.fullDateTime` in the local time zone.

use std::cell::Cell;

const DAY_MS: i64 = 86_400_000;

thread_local! {
    /// `useRelativeDateTime`; `DefaultAppSettings` turns it on.
    static RELATIVE: Cell<bool> = const { Cell::new(true) };
}

/// `useRelativeDateTime` of the settings, at start and after a change.
pub fn set_relative(on: bool) {
    RELATIVE.with(|r| r.set(on));
}

/// The text of a date cell: none for 0 and negative dates.
pub fn cell(now_ms: i64, date_ms: i64) -> String {
    if date_ms <= 0 {
        String::new()
    } else if RELATIVE.with(Cell::get) {
        relative_ago(now_ms, date_ms)
    } else {
        full_date_time(date_ms)
    }
}

/// `prettifyRelativeTime(now.periodUntil(date, UTC))` with one unit: `5 hours ago`.
/// Kotlin's `isLater` tests absolute values below zero, so a date after now is "ago" too.
pub fn relative_ago(now_ms: i64, date_ms: i64) -> String {
    let [years, months, days, hours, minutes, seconds] =
        period_until(now_ms, date_ms).map(i64::abs);
    let (n, key, name) = [
        (years, "relative_time_long_years", "years"),
        (months, "relative_time_long_months", "months"),
        (days, "relative_time_long_days", "days"),
        (hours, "relative_time_long_hours", "hours"),
        (minutes, "relative_time_long_minutes", "minutes"),
        (seconds, "relative_time_long_seconds", "seconds"),
    ]
    .into_iter()
    .find(|(n, ..)| *n > 0)
    .unwrap_or((0, "relative_time_long_seconds", "seconds"));
    let time = crate::tr::tf(key, &[(name, &n.to_string())]);
    crate::tr::tf("relative_time_ago", &[("time", &time)])
}

/// `Instant.periodUntil(other, TimeZone.UTC)` (kotlinx-datetime on `java.time`): whole months
/// by `LocalDateTime.until(MONTHS)`, then days and time of what is left. Years, months, days,
/// hours, minutes and seconds, negative when `to` is before `from`.
fn period_until(from_ms: i64, to_ms: i64) -> [i64; 6] {
    let (from_day, from_time) = (from_ms.div_euclid(DAY_MS), from_ms.rem_euclid(DAY_MS));
    let (to_day, to_time) = (to_ms.div_euclid(DAY_MS), to_ms.rem_euclid(DAY_MS));
    // `LocalDateTime.until`: the end date moves a day when its time has not come yet.
    let end_day = if to_day > from_day && to_time < from_time {
        to_day - 1
    } else if to_day < from_day && to_time > from_time {
        to_day + 1
    } else {
        to_day
    };
    let packed = |day: i64| {
        let (y, m, d) = civil(day);
        (y * 12 + m - 1) * 32 + d
    };
    // `LocalDate.monthsUntil`: toward zero.
    let total_months = (packed(end_day) - packed(from_day)) / 32;
    // `plusMonths`: the day of the month clamped to the new month's length.
    let (y, m, d) = civil(from_day);
    let month_index = y * 12 + m - 1 + total_months;
    let (ny, nm) = (month_index.div_euclid(12), month_index.rem_euclid(12) + 1);
    let moved = days_from_civil(ny, nm, d.min(month_length(ny, nm))) * DAY_MS + from_time;
    let rest = to_ms - moved;
    let time = rest % DAY_MS;
    [
        total_months / 12,
        total_months % 12,
        rest / DAY_MS,
        time / 3_600_000,
        time / 60_000 % 60,
        time / 1000 % 60,
    ]
}

/// `yyyy/MM/dd HH:mm:ss` in the local time zone.
pub fn full_date_time(ms: i64) -> String {
    let local = local_ms(ms);
    let (y, m, d) = civil(local.div_euclid(DAY_MS));
    let t = local.rem_euclid(DAY_MS) / 1000;
    format!(
        "{y:04}/{m:02}/{d:02} {:02}:{:02}:{:02}",
        t / 3600,
        t / 60 % 60,
        t % 60
    )
}

/// UTC milliseconds as the local wall clock, in milliseconds since 1970-01-01 00:00.
#[cfg(windows)]
fn local_ms(ms: i64) -> i64 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::Time::SystemTimeToTzSpecificLocalTime;
    let day = ms.div_euclid(DAY_MS);
    let (y, m, d) = civil(day);
    if !(1601..=30827).contains(&y) {
        return ms;
    }
    let t = ms.rem_euclid(DAY_MS);
    let utc = SYSTEMTIME {
        wYear: y as u16,
        wMonth: m as u16,
        wDayOfWeek: 0,
        wDay: d as u16,
        wHour: (t / 3_600_000) as u16,
        wMinute: (t / 60_000 % 60) as u16,
        wSecond: (t / 1000 % 60) as u16,
        wMilliseconds: (t % 1000) as u16,
    };
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // The current time zone with its daylight saving rules for that date.
    if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) } == 0 {
        return ms;
    }
    days_from_civil(local.wYear as i64, local.wMonth as i64, local.wDay as i64) * DAY_MS
        + local.wHour as i64 * 3_600_000
        + local.wMinute as i64 * 60_000
        + local.wSecond as i64 * 1000
        + local.wMilliseconds as i64
}

#[cfg(not(windows))]
fn local_ms(ms: i64) -> i64 {
    ms
}

/// The proleptic Gregorian date of a day since 1970-01-01.
fn civil(day: i64) -> (i64, i64, i64) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The day since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn month_length(y: i64, m: i64) -> i64 {
    match m {
        2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i64, m: i64, d: i64, h: i64) -> i64 {
        days_from_civil(y, m, d) * DAY_MS + h * 3_600_000
    }

    #[test]
    fn calendar() {
        for day in [-800_000, -1, 0, 59, 10_957, 20_000, 2_932_896] {
            let (y, m, d) = civil(day);
            assert_eq!(days_from_civil(y, m, d), day);
        }
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(days_from_civil(2024, 2, 29)), (2024, 2, 29));
    }

    #[test]
    fn periods_as_java_time() {
        // now.periodUntil(earlier): negative, months first.
        assert_eq!(
            period_until(at(2026, 3, 1, 0), at(2026, 1, 31, 0)),
            [0, -1, -1, 0, 0, 0]
        );
        assert_eq!(
            period_until(at(2026, 1, 31, 0), at(2026, 1, 1, 0)),
            [0, 0, -30, 0, 0, 0]
        );
        assert_eq!(
            period_until(at(2026, 3, 1, 0), at(2025, 3, 1, 0)),
            [-1, 0, 0, 0, 0, 0]
        );
        // The time of day not reached yet keeps the month from counting.
        assert_eq!(
            period_until(at(2026, 3, 1, 5), at(2026, 2, 1, 6)),
            [0, 0, -27, -23, 0, 0]
        );
        assert_eq!(
            period_until(at(2026, 3, 1, 0), at(2026, 3, 1, 0) - 90_000),
            [0, 0, 0, 0, -1, -30]
        );
    }

    #[test]
    fn relative_dates() {
        let now = 100_000_000;
        assert_eq!(relative_ago(now, now - 5 * 3_600_000), "5 saat önce");
        assert_eq!(relative_ago(now, now - 90_000), "1 dakika önce");
        assert_eq!(relative_ago(now, now), "0 saniye önce");
        assert_eq!(relative_ago(now, now + 2000), "2 saniye önce");
        // Calendar months, not 30 days.
        assert_eq!(
            relative_ago(at(2026, 3, 1, 0), at(2026, 1, 31, 0)),
            "1 ay önce"
        );
        assert_eq!(
            relative_ago(at(2026, 1, 31, 0), at(2026, 1, 1, 0)),
            "30 gün önce"
        );
    }

    #[test]
    fn cells() {
        assert_eq!(cell(1000, 0), "");
        assert_eq!(cell(1000, -5), "");
        let text = full_date_time(at(2026, 7, 4, 12) + 34 * 60_000 + 56_000);
        // The local zone moves the hour; the shape is Kotlin's.
        assert_eq!(text.len(), "2026/07/04 12:34:56".len());
        assert!(text.starts_with("2026/07/0"), "{text}");
        assert!(
            text.ends_with(":34:56") || text.ends_with(":04:56"),
            "{text}"
        );
    }
}
