//! Day dividers and the "New" divider of the timeline, computed once per
//! window change (never per frame): pure functions over the loaded messages.

use domain::{DeliveryState, Message, MessageTs, UserId};
use gpui::{AnyElement, Div, Stateful, div, prelude::*};
use i18n::Localizer;
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use themes::{Theme, metrics, parla_tokens};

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

fn secs(ts: &MessageTs) -> Option<i64> {
    ts.0.split('.').next()?.parse().ok()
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

/// The text of a day divider.
pub fn day_text(day: DayLabel, tz: &TimeZone, l: &Localizer) -> String {
    match day {
        DayLabel::Today => t!(l, "timeline-day-today").into_owned(),
        DayLabel::Yesterday => t!(l, "timeline-day-yesterday").into_owned(),
        DayLabel::On(s) => Timestamp::from_second(s)
            .map(|t| l.date(t, tz))
            .unwrap_or_default(),
    }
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

/// The day divider element: a pill centred on a hairline. `press` adds the
/// press behaviour to the pill (the hairlines are not clickable); `menu` is
/// the date menu drawn under it while open.
/// The day pill's height: the date menu hangs from it.
pub const PILL_HEIGHT: gpui::Pixels = metrics::SPACE_8;

pub fn render_day(
    ix: usize,
    text: String,
    label: gpui::SharedString,
    theme: &Theme,
    press: impl FnOnce(Stateful<Div>) -> Stateful<Div>,
    menu: Option<AnyElement>,
) -> AnyElement {
    let c = theme.colors();
    let rule = || div().h(gpui::px(1.0)).flex_1().bg(c.border);
    let hover = c.element_hover;
    let pill = div()
        .id(("timeline-day-pill", ix))
        .debug_selector(move || format!("timeline-day-divider-pill-{ix}"))
        .role(gpui::Role::Button)
        .aria_label(label)
        .h(PILL_HEIGHT)
        .flex()
        .items_center()
        .px(metrics::SPACE_5)
        .rounded(metrics::RADIUS_FULL)
        .border_1()
        .border_color(c.border)
        .bg(c.surface_background)
        .text_size(metrics::FONT_SIZE_XS)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c.text_muted)
        .cursor_pointer()
        .tab_stop(true)
        .focusable()
        .focus_visible(crate::controls::focus_style(c))
        .hover(move |d| d.bg(hover))
        .child(text);
    div()
        .debug_selector(|| "timeline-day-divider".into())
        .w_full()
        .flex()
        .items_center()
        .gap(metrics::SPACE_5)
        .px(metrics::SPACE_7)
        .pt(metrics::SPACE_5)
        .pb(metrics::SPACE_3)
        .child(rule())
        .child(
            // The menu hangs from a zero-size box under the pill, so it
            // never takes layout space in the list.
            div().relative().child(press(pill)).when_some(menu, |d, m| {
                d.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .w(gpui::px(0.0))
                        .h(gpui::px(0.0))
                        .child(m),
                )
            }),
        )
        .child(rule())
        .into_any_element()
}

/// The "New" divider element: a signal-coloured label and line.
pub fn render_new(l: &Localizer, theme: &Theme) -> AnyElement {
    let tk = parla_tokens(theme);
    div()
        .debug_selector(|| "timeline-new-divider".into())
        .w_full()
        .flex()
        .items_center()
        .gap(metrics::SPACE_4)
        .px(metrics::SPACE_7)
        .py(metrics::SPACE_2)
        .text_size(metrics::FONT_SIZE_2XS)
        // Caps tracking (tokens: tracking.caps 0.06em) waits for letter spacing in GPUI.
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(tk.signal_text)
        .child(div().h(gpui::px(1.0)).flex_1().bg(tk.signal))
        .child(t!(l, "timeline-new-divider").to_uppercase())
        .into_any_element()
}

#[cfg(test)]
mod jump_tests {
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
