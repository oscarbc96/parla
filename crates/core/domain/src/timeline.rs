//! GPUI-free message-timeline logic: grouping, time formatting, relative
//! times and the day and "New" dividers. Pure functions over loaded messages,
//! shared by every client.

use i18n::{HourCycle, Localizer};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use settings::Clock;

use crate::{DeliveryState, Message, MessageTs, UserId};

/// Consecutive messages from one author within this many seconds share a header.
pub const GROUP_WINDOW_SECS: i64 = 5 * 60;

/// Whole seconds of a message timestamp.
pub fn secs(ts: &MessageTs) -> Option<i64> {
    ts.0.split('.').next()?.parse().ok()
}

/// Whether `cur` continues the group started above it (same author, <= 5 min
/// apart). An unconfirmed row (pending or failed) sits below confirmed rows
/// the server stamped later than its local ts, so a negative gap joins too.
/// Nothing continues a notice: it has no header to group under. A reply also
/// sent to the channel carries its own context line, so it starts a group and
/// no message is grouped under it.
pub fn continues(prev: &Message, cur: &Message) -> bool {
    if prev.notice || prev.broadcast || cur.broadcast {
        return false;
    }
    match (&prev.author, &cur.author) {
        (Some(a), Some(b)) if a == b => {}
        _ => return false,
    }
    let local = cur.state != DeliveryState::Delivered;
    match (secs(&prev.id.ts), secs(&cur.id.ts)) {
        (Some(p), Some(c)) => c - p <= GROUP_WINDOW_SECS && (local || c >= p),
        _ => false,
    }
}

/// A provider notice (such as "Alice started a call") has no header and no
/// avatar: it renders as a plain muted line. An authorless message that is not
/// a notice (a webhook post) keeps its header.
pub fn headerless(m: &Message) -> bool {
    m.notice
}

/// For each message, whether it renders without a header: grouped under the
/// previous one, or a system line.
pub fn group_flags(msgs: &[Message]) -> Vec<bool> {
    (0..msgs.len())
        .map(|i| headerless(&msgs[i]) || (i > 0 && continues(&msgs[i - 1], &msgs[i])))
        .collect()
}

/// The time of day in `tz` for the active language and `clock`; empty when `ts` is not a timestamp.
pub fn format_time(ts: &MessageTs, clock: Clock, tz: &TimeZone, l: &Localizer) -> String {
    let Some(t) = secs(ts).and_then(|s| Timestamp::from_second(s).ok()) else {
        return String::new();
    };
    l.time(t, tz, hour_cycle(clock))
}

/// The i18n clock choice for the `messages.clock` setting.
pub fn hour_cycle(clock: Clock) -> HourCycle {
    match clock {
        Clock::H24 => HourCycle::H24,
        Clock::H12 => HourCycle::H12,
    }
}

/// Date and time for lists that span days.
pub fn format_date_time(ts: &MessageTs, clock: Clock, tz: &TimeZone, l: &Localizer) -> String {
    let Some(t) = secs(ts).and_then(|s| Timestamp::from_second(s).ok()) else {
        return String::new();
    };
    l.date_time(t, tz, hour_cycle(clock))
}

/// "just now", "5 minutes ago", ... for `then` as seen at `now` (Unix seconds).
pub fn relative_time(then: i64, now: i64, l: &Localizer) -> String {
    match (Timestamp::from_second(then), Timestamp::from_second(now)) {
        (Ok(then), Ok(now)) => l.relative(then, now),
        _ => String::new(),
    }
}

/// Which relative time the latest reply of `m` reads as at `now`: its text
/// changes only when this does. `None` without a readable latest reply.
pub fn latest_step(m: &Message, now: i64) -> Option<(&'static str, i64)> {
    let then = m.latest_reply.as_ref().and_then(secs)?;
    match (Timestamp::from_second(then), Timestamp::from_second(now)) {
        (Ok(then), Ok(now)) => Some(Localizer::relative_step(then, now)),
        _ => None,
    }
}

/// The Unix second at which the relative time of the latest reply of `m`
/// next reads differently (the next minute, hour or day step after `now`).
/// `None` without a readable latest reply.
pub fn next_latest_change(m: &Message, now: i64) -> Option<i64> {
    let then = m.latest_reply.as_ref().and_then(secs)?;
    let elapsed = now.saturating_sub(then).max(0);
    let step = match elapsed {
        ..60 => 60,
        60..3600 => 3600.min((elapsed / 60 + 1) * 60),
        3600..86400 => 86400.min((elapsed / 3600 + 1) * 3600),
        _ => (elapsed / 86400 + 1) * 86400,
    };
    Some(then.saturating_add(step))
}

/// Which day a day divider names, relative to the clock at computation time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DayLabel {
    Today,
    Yesterday,
    /// Any other day, shown as a localised medium date.
    On(i64),
}

/// What is drawn above one message row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Lead {
    pub day: Option<DayLabel>,
    pub new: bool,
}

/// The local civil date of `secs` in `tz` (changes at local midnight).
pub fn local_day(secs: i64, tz: &TimeZone) -> Option<Date> {
    local_date(secs, tz)
}

/// The Unix second of the next local midnight after `secs` in `tz`, when the
/// day labels ("Today", "Yesterday") move on.
pub fn next_midnight(secs: i64, tz: &TimeZone) -> Option<i64> {
    let next = local_date(secs, tz)?.tomorrow().ok()?;
    Some(tz.to_timestamp(next.at(0, 0, 0, 0)).ok()?.as_second())
}

fn local_date(secs: i64, tz: &TimeZone) -> Option<Date> {
    Some(
        Timestamp::from_second(secs)
            .ok()?
            .to_zoned_datetime(tz.clone())
            .date(),
    )
}

/// The dividers of `msgs`, one entry per message.
///
/// A day divider sits above the first message of each local day in `tz`
/// (civil dates, so DST shifts and zone offsets cannot split or merge a day).
/// The "New" divider sits above the first message after `read` that is
/// delivered and not the user's own; there is none without a marker.
pub fn compute(
    msgs: &[Message],
    tz: &TimeZone,
    now_secs: i64,
    read: Option<&MessageTs>,
    me: Option<&UserId>,
) -> Vec<Lead> {
    let today = local_date(now_secs, tz);
    let yesterday = today.and_then(|d| d.yesterday().ok());
    let mut out = Vec::with_capacity(msgs.len());
    let mut prev: Option<Date> = None;
    let mut new_done = read.is_none();
    for m in msgs {
        let mut lead = Lead::default();
        if let Some(s) = secs(&m.id.ts)
            && let Some(d) = local_date(s, tz)
        {
            // An unconfirmed row at the bottom may carry an older local day:
            // it never draws a divider out of order.
            let behind = m.state != DeliveryState::Delivered && prev.is_some_and(|p| d < p);
            if behind {
                out.push(lead_new(&mut new_done, read, m, me));
                continue;
            }
            if prev != Some(d) {
                lead.day = Some(if Some(d) == today {
                    DayLabel::Today
                } else if Some(d) == yesterday {
                    DayLabel::Yesterday
                } else {
                    DayLabel::On(s)
                });
            }
            prev = Some(d);
        }
        lead.new = lead_new(&mut new_done, read, m, me).new;
        out.push(lead);
    }
    out
}

/// The "New" part of a row's lead: the first delivered message after `read`
/// that is not the user's own.
fn lead_new(done: &mut bool, read: Option<&MessageTs>, m: &Message, me: Option<&UserId>) -> Lead {
    let mut lead = Lead::default();
    if !*done
        && let Some(r) = read
        && m.id.ts > *r
        && m.state == DeliveryState::Delivered
        && !(m.author.is_some() && m.author.as_ref() == me)
    {
        lead.new = true;
        *done = true;
    }
    lead
}

/// Which day `secs` falls on relative to `now_secs`: today, yesterday or its
/// date. `None` when the timestamp or the clock cannot be read.
pub fn day_label(secs: i64, tz: &TimeZone, now_secs: i64) -> Option<DayLabel> {
    let d = local_date(secs, tz)?;
    let today = local_date(now_secs, tz);
    let yesterday = today.and_then(|d| d.yesterday().ok());
    Some(if Some(d) == today {
        DayLabel::Today
    } else if Some(d) == yesterday {
        DayLabel::Yesterday
    } else {
        DayLabel::On(secs)
    })
}

/// The first instant of local day `date` in `tz`, as the timestamp a jump
/// asks the source for (`<seconds>.000000`). A day whose midnight does not
/// exist (a DST gap) starts at the zone's first instant of that day.
pub fn start_of_day_ts(date: Date, tz: &TimeZone) -> Option<MessageTs> {
    let start = date
        .to_zoned_datetime(tz.clone())
        .ok()?
        .start_of_day()
        .ok()?;
    Some(MessageTs(std::sync::Arc::from(format!(
        "{}.000000",
        start.timestamp().as_second()
    ))))
}

/// The quick jump targets for `today`: yesterday, seven days back and the
/// same day one month back (clamped to the month's end).
pub fn quick_dates(today: Date) -> [Date; 3] {
    [
        today.yesterday().unwrap_or(today),
        today
            .checked_sub(jiff::Span::new().days(7))
            .unwrap_or(today),
        today
            .checked_sub(jiff::Span::new().months(1))
            .unwrap_or(today),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i16, m: i8, d: i8) -> Date {
        Date::new(y, m, d).unwrap()
    }

    #[test]
    fn start_of_day_is_local_midnight_in_the_zone() {
        // 2024-03-10: America/New_York springs forward at 02:00 (UTC-5 to -4),
        // so the day starts at 05:00 UTC and is 23 hours long.
        let ny = TimeZone::get("America/New_York").unwrap();
        let ts = start_of_day_ts(date(2024, 3, 10), &ny).unwrap();
        assert_eq!(&*ts.0, "1710046800.000000");
        // The next day starts 23 hours later, at 04:00 UTC.
        let next = start_of_day_ts(date(2024, 3, 11), &ny).unwrap();
        assert_eq!(&*next.0, "1710129600.000000");
        // UTC is plain midnight.
        let utc = start_of_day_ts(date(2024, 3, 10), &TimeZone::UTC).unwrap();
        assert_eq!(&*utc.0, "1710028800.000000");
    }

    #[test]
    fn start_of_day_survives_a_midnight_gap() {
        // America/Sao_Paulo skipped 00:00 on 2018-11-04 (DST began at
        // midnight): the day starts at 01:00 local (03:00 UTC).
        let sp = TimeZone::get("America/Sao_Paulo").unwrap();
        let ts = start_of_day_ts(date(2018, 11, 4), &sp).unwrap();
        assert_eq!(&*ts.0, "1541300400.000000");
    }

    #[test]
    fn quick_dates_are_yesterday_a_week_and_a_month_back() {
        assert_eq!(
            quick_dates(date(2024, 3, 15)),
            [date(2024, 3, 14), date(2024, 3, 8), date(2024, 2, 15)]
        );
        // A month back clamps to the shorter month's end.
        assert_eq!(quick_dates(date(2024, 3, 31))[2], date(2024, 2, 29));
        assert_eq!(
            quick_dates(date(2024, 1, 3)),
            [date(2024, 1, 2), date(2023, 12, 27), date(2023, 12, 3)]
        );
    }
}
