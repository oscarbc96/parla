//! Custom date and time for Send later: two plain-text fields (`YYYY-MM-DD`,
//! `HH:MM`, 24 hours) read in the schedule zone.

use jiff::ZonedDateTime;
use jiff::civil::{Date, Time};

/// What the custom fields currently say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomCheck {
    /// A field is still empty.
    Incomplete,
    /// A field is not a date or a time.
    Invalid,
    /// Not after now.
    Past,
    /// More than `domain::MAX_AHEAD_DAYS` ahead.
    TooFar,
    /// Unix seconds.
    Ok(i64),
}

pub fn check_custom(date: &str, time: &str, now: &ZonedDateTime) -> CustomCheck {
    let (date, time) = (date.trim(), time.trim());
    if date.is_empty() || time.is_empty() {
        return CustomCheck::Incomplete;
    }
    let Some(at) = parse(date, time, now) else {
        return CustomCheck::Invalid;
    };
    match domain::validate(at, now.timestamp().as_second(), false, true) {
        Ok(()) => CustomCheck::Ok(at),
        Err(domain::ScheduleError::Past) => CustomCheck::Past,
        Err(domain::ScheduleError::TooFar) => CustomCheck::TooFar,
        Err(domain::ScheduleError::FilesNeedLocal) => CustomCheck::Invalid,
    }
}

/// The wall-clock reading in the zone of `now`, as unix seconds. A time
/// that does not exist (a DST gap) moves forward, as the zone database says.
fn parse(date: &str, time: &str, now: &ZonedDateTime) -> Option<i64> {
    let date: Date = date.parse().ok()?;
    let (h, m) = time.split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return None;
    }
    let time = Time::new(h.parse().ok()?, m.parse().ok()?, 0, 0).ok()?;
    let at = date
        .to_datetime(time)
        .to_zoned_datetime(now.time_zone().clone())
        .ok()?;
    Some(at.timestamp().as_second())
}

/// Suggested fields: tomorrow, 09:00.
pub fn default_fields(now: &ZonedDateTime) -> (String, String) {
    let tomorrow = now.date().tomorrow().unwrap_or(now.date());
    (tomorrow.to_string(), "09:00".to_string())
}

/// The day a `YYYY-MM-DD` field holds.
pub fn parse_date(text: &str) -> Option<Date> {
    text.trim().parse().ok()
}

/// The month the calendar starts on for `text`: the day's month, or `fallback`'s.
pub fn view_month(text: &str, fallback: Date) -> (i16, i8) {
    let date = parse_date(text).unwrap_or(fallback);
    (date.year(), date.month())
}

/// `(year, month)` moved by `delta` months.
pub fn shift_month(year: i16, month: i8, delta: i8) -> (i16, i8) {
    let n = month as i16 - 1 + delta as i16;
    let m = n.rem_euclid(12) + 1;
    let y = year + n.div_euclid(12);
    (y, m as i8)
}

/// The six weeks of a month's calendar, Monday first: each day with whether
/// it belongs to the month. The grid keeps its size so the popover does not
/// jump between months.
pub fn month_grid(year: i16, month: i8) -> Vec<(Date, bool)> {
    let Some(first) = Date::new(year, month, 1).ok() else {
        return Vec::new();
    };
    let mut day = first;
    for _ in 0..first.weekday().to_monday_zero_offset() {
        day = day.yesterday().unwrap_or(day);
    }
    let mut cells = Vec::with_capacity(42);
    for _ in 0..42 {
        cells.push((day, day.year() == year && day.month() == month));
        day = day.tomorrow().unwrap_or(day);
    }
    cells
}
