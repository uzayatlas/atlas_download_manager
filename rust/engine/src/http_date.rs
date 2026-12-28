//! `TimeUtils.convertLastModifiedHeaderToTimestamp`: a `Last-Modified` header read with
//! `SimpleDateFormat("EEE, dd MMM yyyy HH:mm:ss z", Locale.US)` (lenient: a day or an hour past
//! its range rolls over), in milliseconds since 1970. `None` where Kotlin throws.

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
const DAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

/// A name or its first three letters, in any case (`DateFormatSymbols` of `Locale.US`).
fn name_index(names: &[&str], text: &str) -> Option<usize> {
    let t = text.to_ascii_lowercase();
    names
        .iter()
        .position(|n| t == *n || (t.len() == 3 && n.starts_with(t.as_str())))
}

fn number(text: &str) -> Option<i64> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// The zone `z` reads (a general time zone or RFC 822), as minutes east of UTC.
fn zone_minutes(text: &str) -> Option<i64> {
    let upper = text.to_ascii_uppercase();
    let named = match upper.as_str() {
        "GMT" | "UTC" | "UT" => Some(0),
        "EST" | "CDT" => Some(-5 * 60),
        "EDT" => Some(-4 * 60),
        "CST" => Some(-6 * 60),
        "MST" => Some(-7 * 60),
        "MDT" => Some(-6 * 60),
        "PST" => Some(-8 * 60),
        "PDT" => Some(-7 * 60),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    // `GMT+hh:mm`, `GMT+h`, or RFC 822 `+hhmm`.
    let offset = upper.strip_prefix("GMT").unwrap_or(&upper);
    let (sign, rest) = match offset.as_bytes().first()? {
        b'+' => (1, &offset[1..]),
        b'-' => (-1, &offset[1..]),
        _ => return None,
    };
    let (h, m) = match rest.split_once(':') {
        Some((h, m)) => (number(h)?, number(m)?),
        None if rest.len() == 4 => (number(&rest[..2])?, number(&rest[2..])?),
        None if rest.len() <= 2 => (number(rest)?, 0),
        None => return None,
    };
    (h <= 23 && m <= 59).then_some(sign * (h * 60 + m))
}

/// The day since 1970-01-01 of a proleptic Gregorian date; a day past the month rolls over.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

pub(crate) fn parse(header: &str) -> Option<i64> {
    let (day_name, rest) = header.trim().split_once(',')?;
    name_index(&DAYS, day_name.trim())?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let [day, month, year, time, zone] = fields.as_slice() else {
        return None;
    };
    let day = number(day)?;
    let month = name_index(&MONTHS, month)? as i64 + 1;
    let year = number(year)?;
    let mut hms = time.split(':').map(number);
    let (h, m, s) = (hms.next()??, hms.next()??, hms.next()??);
    if hms.next().is_some() {
        return None;
    }
    let zone = zone_minutes(zone)?;
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + h * 3600 + m * 60 + s - zone * 60;
    Some(seconds * 1000)
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn http_dates() {
        assert_eq!(
            parse("Wed, 21 Oct 2015 07:28:00 GMT"),
            Some(1_445_412_480_000)
        );
        assert_eq!(parse("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(
            parse("Wednesday, 21 October 2015 07:28:00 UTC"),
            Some(1_445_412_480_000)
        );
        // Zones east and west of UTC.
        assert_eq!(
            parse("Wed, 21 Oct 2015 10:28:00 +0300"),
            Some(1_445_412_480_000)
        );
        assert_eq!(
            parse("Wed, 21 Oct 2015 00:28:00 PDT"),
            Some(1_445_412_480_000)
        );
        assert_eq!(
            parse("Wed, 21 Oct 2015 09:28:00 GMT+02:00"),
            Some(1_445_412_480_000)
        );
        // Lenient: the 32nd of October is the 1st of November.
        assert_eq!(
            parse("Sun, 32 Oct 2015 00:00:00 GMT"),
            parse("Sun, 01 Nov 2015 00:00:00 GMT")
        );
    }

    #[test]
    fn not_dates() {
        for bad in [
            "",
            "21 Oct 2015 07:28:00 GMT",
            "Xyz, 21 Oct 2015 07:28:00 GMT",
            "Wed, 21 Foo 2015 07:28:00 GMT",
            "Wed, 21 Oct 2015 07:28 GMT",
            "Wed, 21 Oct 2015 07:28:00",
            "Wed, 21 Oct 2015 07:28:00 Mars",
            "Wednesday Oct 21 07:28:00 2015",
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
