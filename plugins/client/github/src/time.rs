//! Timestamps from GitHub (`2026-11-28T09:14:00Z`) against the host clock.

use parla_client_plugin_sdk::host;

use crate::strings;

const SECOND: i64 = 1_000;
const DAY_SECONDS: u64 = 86_400;

/// The host clock in ms since the Unix epoch, when it answers.
pub fn now() -> Option<i64> {
    host::now().ok()
}

/// Ms since the Unix epoch of an ISO 8601 timestamp with `Z` or an offset.
pub fn parse(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || !text.is_ascii() {
        return None;
    }
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let separators = bytes[4] == b'-'
        && bytes[7] == b'-'
        && matches!(bytes[10], b'T' | b't' | b' ')
        && bytes[13] == b':'
        && bytes[16] == b':';
    if !separators {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut zone = &text[19..];
    if let Some(fraction) = zone.strip_prefix('.') {
        let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
        zone = &fraction[digits..];
    }
    let offset_minutes = match zone {
        "Z" | "z" => 0,
        _ => {
            let sign = match zone.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let (h, m) = zone[1..].split_once(':')?;
            sign * (h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?)
        }
    };
    let days = days_from_civil(year, month, day);
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second - offset_minutes * 60;
    Some(seconds * SECOND)
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// "4 minutes ago" against `now`; the date for anything older than a month
/// or when the clock is unknown; empty when `then` is not a timestamp.
pub fn relative(now: Option<i64>, then: &str) -> String {
    let date = then.get(..10).unwrap_or_default();
    let Some(at) = parse(then) else {
        return String::new();
    };
    let Some(now) = now else {
        return strings::on_date(date);
    };
    let seconds = u64::try_from((now - at) / SECOND).unwrap_or(0);
    if seconds < 60 {
        strings::JUST_NOW.into()
    } else if seconds < 3_600 {
        strings::minutes_ago(seconds / 60)
    } else if seconds < DAY_SECONDS {
        strings::hours_ago(seconds / 3_600)
    } else if seconds < 30 * DAY_SECONDS {
        strings::days_ago(seconds / DAY_SECONDS)
    } else {
        strings::on_date(date)
    }
}

/// Whole seconds from `start` to `end`, when both parse and are in order.
pub fn seconds_between(start: &str, end: &str) -> Option<u64> {
    seconds_since(parse(end)?, start)
}

/// Whole seconds from `start` to the instant `end_ms`.
pub fn seconds_since(end_ms: i64, start: &str) -> Option<u64> {
    u64::try_from((end_ms - parse(start)?) / SECOND).ok()
}

/// "09:14 UTC" for the host clock.
pub fn clock(now: Option<i64>) -> String {
    let Some(now) = now else {
        return String::new();
    };
    let seconds = u64::try_from(now / SECOND).unwrap_or(0) % DAY_SECONDS;
    strings::clock_utc(seconds / 3_600, seconds % 3_600 / 60)
}
