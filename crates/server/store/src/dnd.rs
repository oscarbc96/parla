//! Do-not-disturb arithmetic (protocol 9.1): snooze and a weekly schedule in
//! the user's time zone, with DST handled by the time zone database.

use jiff::civil::Weekday;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};
use parla_protocol::DndSchedule;

/// What a user's do-not-disturb settings mean at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DndState {
    pub enabled: bool,
    /// The next time a scheduled window opens (microseconds).
    pub next_start: Option<u64>,
    /// When the current quiet period ends if `enabled`, else when the next
    /// scheduled window closes.
    pub next_end: Option<u64>,
}

const DAYS: [(&str, Weekday); 7] = [
    ("mon", Weekday::Monday),
    ("tue", Weekday::Tuesday),
    ("wed", Weekday::Wednesday),
    ("thu", Weekday::Thursday),
    ("fri", Weekday::Friday),
    ("sat", Weekday::Saturday),
    ("sun", Weekday::Sunday),
];

fn parse_hm(s: &str) -> Option<(i8, i8)> {
    let (h, m) = s.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let (h, m): (i8, i8) = (h.parse().ok()?, m.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some((h, m))
}

/// Checks a schedule; the error names what is wrong, never user data.
pub fn validate_schedule(s: &DndSchedule) -> Result<(), &'static str> {
    let (Some(a), Some(b)) = (parse_hm(&s.start), parse_hm(&s.end)) else {
        return Err("start and end must be HH:MM");
    };
    if a == b {
        return Err("start and end must differ");
    }
    if s.days.is_empty() {
        return Err("days must not be empty");
    }
    for d in &s.days {
        if !DAYS.iter().any(|(n, _)| n == d) {
            return Err("days are mon, tue, wed, thu, fri, sat or sun");
        }
    }
    Ok(())
}

/// Whether `tz` names a time zone of the database.
pub fn valid_tz(tz: &str) -> bool {
    TimeZone::get(tz).is_ok()
}

fn us(ts: Timestamp) -> u64 {
    ts.as_microsecond().max(0) as u64
}

/// Scheduled windows `(start, end)` in microseconds that start between the
/// day before `now` and a week after it.
fn windows(now: u64, tz: &TimeZone, s: &DndSchedule) -> Vec<(u64, u64)> {
    let (Some((sh, sm)), Some((eh, em))) = (parse_hm(&s.start), parse_hm(&s.end)) else {
        return vec![];
    };
    let Ok(now_ts) = Timestamp::from_microsecond(now as i64) else {
        return vec![];
    };
    let today = now_ts.to_zoned_datetime(tz.clone()).date();
    let mut out = vec![];
    for off in -1i64..=8 {
        let Ok(date) = today.checked_add(Span::new().days(off)) else {
            continue;
        };
        let wd = date.weekday();
        if !s
            .days
            .iter()
            .any(|d| DAYS.iter().any(|(n, w)| n == d && *w == wd))
        {
            continue;
        }
        let end_date = if (eh, em) <= (sh, sm) {
            match date.checked_add(Span::new().days(1)) {
                Ok(d) => d,
                Err(_) => continue,
            }
        } else {
            date
        };
        let (Ok(a), Ok(b)) = (
            date.at(sh, sm, 0, 0).to_zoned_datetime(tz.clone()),
            end_date.at(eh, em, 0, 0).to_zoned_datetime(tz.clone()),
        ) else {
            continue;
        };
        out.push((us(a.timestamp()), us(b.timestamp())));
    }
    out.sort_unstable();
    out
}

/// The meaning of the settings at `now`. An unknown time zone counts as UTC.
pub fn compute_dnd(
    now: u64,
    tz: Option<&str>,
    snooze_until: Option<u64>,
    schedule: Option<&DndSchedule>,
) -> DndState {
    let snooze = snooze_until.filter(|&t| t > now);
    let zone = tz
        .and_then(|t| TimeZone::get(t).ok())
        .unwrap_or(TimeZone::UTC);
    let wins = schedule.map(|s| windows(now, &zone, s)).unwrap_or_default();
    let current_end = wins
        .iter()
        .filter(|(a, b)| *a <= now && now < *b)
        .map(|(_, b)| *b)
        .max();
    let next = wins.iter().find(|(a, _)| *a > now).copied();
    let enabled = snooze.is_some() || current_end.is_some();
    let next_end = if enabled {
        snooze.into_iter().chain(current_end).max()
    } else {
        next.map(|(_, b)| b)
    };
    DndState {
        enabled,
        next_start: next.map(|(a, _)| a),
        next_end,
    }
}

/// When the do-not-disturb that is on at `now` began: the earliest start of
/// what is active, the current scheduled window and the current snooze
/// (`snooze_started`, when it was set). `None` when do-not-disturb is off, or
/// is a snooze whose start was not recorded.
pub fn window_start(
    now: u64,
    tz: Option<&str>,
    snooze_until: Option<u64>,
    snooze_started: Option<u64>,
    schedule: Option<&DndSchedule>,
) -> Option<u64> {
    let zone = tz
        .and_then(|t| TimeZone::get(t).ok())
        .unwrap_or(TimeZone::UTC);
    let scheduled = schedule
        .map(|s| windows(now, &zone, s))
        .unwrap_or_default()
        .into_iter()
        .filter(|(a, b)| *a <= now && now < *b)
        .map(|(a, _)| a)
        .min();
    let snoozed = snooze_until.filter(|&t| t > now);
    match (snoozed, scheduled) {
        (Some(_), Some(a)) => Some(snooze_started.map_or(a, |s| s.min(a))),
        (Some(_), None) => snooze_started,
        (None, a) => a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> u64 {
        us(s.parse::<Timestamp>().unwrap())
    }

    fn sched(start: &str, end: &str, days: &[&str]) -> DndSchedule {
        DndSchedule {
            start: start.into(),
            end: end.into(),
            days: days.iter().map(|d| (*d).to_owned()).collect(),
        }
    }

    const ALL: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

    #[test]
    fn snooze_only() {
        let now = at("2026-11-20T12:00:00Z");
        let s = compute_dnd(now, None, Some(now + 60), None);
        assert!(s.enabled);
        assert_eq!(s.next_end, Some(now + 60));
        let s = compute_dnd(now, None, Some(now - 1), None);
        assert_eq!(s, DndState::default());
    }

    #[test]
    fn overnight_window_in_a_zone() {
        let sc = sched("22:00", "08:00", &ALL);
        let now = at("2026-11-20T12:00:00Z");
        let s = compute_dnd(now, Some("Europe/Madrid"), None, Some(&sc));
        assert!(!s.enabled);
        assert_eq!(s.next_start, Some(at("2026-11-20T21:00:00Z")));
        assert_eq!(s.next_end, Some(at("2026-11-21T07:00:00Z")));
        let now = at("2026-11-20T23:30:00Z");
        let s = compute_dnd(now, Some("Europe/Madrid"), None, Some(&sc));
        assert!(s.enabled);
        assert_eq!(s.next_end, Some(at("2026-11-21T07:00:00Z")));
        assert_eq!(s.next_start, Some(at("2026-11-21T21:00:00Z")));
    }

    #[test]
    fn window_across_a_clock_change() {
        let sc = sched("01:00", "07:00", &ALL);
        let now = at("2027-03-27T12:00:00Z");
        let s = compute_dnd(now, Some("Europe/Madrid"), None, Some(&sc));
        assert_eq!(s.next_start, Some(at("2027-03-28T00:00:00Z")));
        assert_eq!(s.next_end, Some(at("2027-03-28T05:00:00Z")));
    }

    #[test]
    fn weekdays_only_skip_the_weekend() {
        let sc = sched("22:00", "08:00", &["mon", "tue", "wed", "thu", "fri"]);
        let now = at("2026-11-21T06:00:00Z");
        let s = compute_dnd(now, Some("UTC"), None, Some(&sc));
        assert!(
            s.enabled,
            "the Friday night window runs until Saturday 08:00"
        );
        let now = at("2026-11-21T12:00:00Z");
        let s = compute_dnd(now, Some("UTC"), None, Some(&sc));
        assert!(!s.enabled);
        assert_eq!(s.next_start, Some(at("2026-11-23T22:00:00Z")));
    }

    #[test]
    fn validation() {
        assert!(validate_schedule(&sched("09:00", "17:00", &["mon"])).is_ok());
        assert!(validate_schedule(&sched("9:00", "17:00", &["mon"])).is_err());
        assert!(validate_schedule(&sched("25:00", "17:00", &["mon"])).is_err());
        assert!(validate_schedule(&sched("09:00", "09:00", &["mon"])).is_err());
        assert!(validate_schedule(&sched("09:00", "10:00", &[])).is_err());
        assert!(validate_schedule(&sched("09:00", "10:00", &["funday"])).is_err());
    }
}
