//! Custom date and time for Send later: two plain-text fields (`YYYY-MM-DD`,
//! `HH:MM`, 24 hours) read in the schedule zone.

use gpui::{Context, Window, div, prelude::*};
use i18n::Localizer;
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

/// A day's full date in the active language, for a screen reader.
fn day_label(date: Date, l: &Localizer) -> String {
    let tz = jiff::tz::TimeZone::UTC;
    date.at(12, 0, 0, 0)
        .to_zoned_datetime(tz.clone())
        .map_or_else(|_| date.to_string(), |z| l.date(z.timestamp(), &tz))
}

/// A `YYYY-MM-DD` value in the active language ("Nov 5, 2026"); text that is
/// not a date shows as it is.
pub(crate) fn date_text(iso: &str, l: &Localizer) -> String {
    parse_date(iso).map_or_else(|| iso.to_string(), |d| day_label(d, l))
}

/// The calendar's month name in the active language ("November").
pub(crate) fn month_name(month: i8, l: &Localizer) -> String {
    match month {
        1 => t!(l, "calendar-month-1").into_owned(),
        2 => t!(l, "calendar-month-2").into_owned(),
        3 => t!(l, "calendar-month-3").into_owned(),
        4 => t!(l, "calendar-month-4").into_owned(),
        5 => t!(l, "calendar-month-5").into_owned(),
        6 => t!(l, "calendar-month-6").into_owned(),
        7 => t!(l, "calendar-month-7").into_owned(),
        8 => t!(l, "calendar-month-8").into_owned(),
        9 => t!(l, "calendar-month-9").into_owned(),
        10 => t!(l, "calendar-month-10").into_owned(),
        11 => t!(l, "calendar-month-11").into_owned(),
        _ => t!(l, "calendar-month-12").into_owned(),
    }
}

/// The calendar's weekday header name, Monday first (`0` is Monday).
pub(crate) fn weekday_short(day: usize, l: &Localizer) -> String {
    match day {
        0 => t!(l, "calendar-weekday-mon").into_owned(),
        1 => t!(l, "calendar-weekday-tue").into_owned(),
        2 => t!(l, "calendar-weekday-wed").into_owned(),
        3 => t!(l, "calendar-weekday-thu").into_owned(),
        4 => t!(l, "calendar-weekday-fri").into_owned(),
        5 => t!(l, "calendar-weekday-sat").into_owned(),
        _ => t!(l, "calendar-weekday-sun").into_owned(),
    }
}

/// The calendar's weekday header, Monday first; `prefix` names its debug
/// selector (`<prefix>-weekdays`).
pub(crate) fn weekday_head(
    prefix: &'static str,
    tokens: &themes::ParlaTokens,
    l: &Localizer,
) -> gpui::Div {
    let mut row = div()
        .debug_selector(move || format!("{prefix}-weekdays"))
        .flex()
        .px(themes::metrics::SPACE_4)
        .pb(themes::metrics::SPACE_1);
    for i in 0..7 {
        row = row.child(
            div()
                .flex()
                .flex_1()
                .h(themes::metrics::text_rows(
                    themes::metrics::SPACE_7,
                    &[themes::metrics::font_size_2xs()],
                ))
                .items_center()
                .justify_center()
                .text_size(themes::metrics::font_size_2xs())
                .font_weight(themes::metrics::font_weight_semibold())
                .text_color(tokens.text_subtle)
                .child(weekday_short(i, l)),
        );
    }
    row
}

/// Six weeks of `(year, month)`, Monday first: the selected day on the
/// accent, today ringed. A click runs `pick` with the day. Days after `max`
/// are drawn muted and do nothing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn calendar_grid<V: 'static>(
    prefix: &'static str,
    (year, month): (i16, i8),
    selected: Option<Date>,
    today: Date,
    max: Option<Date>,
    colors: &themes::ThemeColors,
    tokens: &themes::ParlaTokens,
    cx: &mut Context<V>,
    pick: impl Fn(&mut V, Date, &mut Context<V>) + Clone + 'static,
) -> gpui::Div {
    calendar_days(
        prefix,
        (year, month),
        selected,
        today,
        max,
        colors,
        tokens,
        cx,
        move |this, date, _, cx| pick(this, date, cx),
    )
}

/// [`calendar_grid`] whose click also gets the window.
#[allow(clippy::too_many_arguments)]
pub(crate) fn calendar_days<V: 'static>(
    prefix: &'static str,
    (year, month): (i16, i8),
    selected: Option<Date>,
    today: Date,
    max: Option<Date>,
    colors: &themes::ThemeColors,
    tokens: &themes::ParlaTokens,
    cx: &mut Context<V>,
    pick: impl Fn(&mut V, Date, &mut Window, &mut Context<V>) + Clone + 'static,
) -> gpui::Div {
    let l = i18n::gpui::localizer(cx);
    let mut grid = div()
        .debug_selector(move || format!("{prefix}-grid"))
        .flex()
        .flex_col()
        .px(themes::metrics::SPACE_4);
    for (row_ix, week) in month_grid(year, month).chunks(7).enumerate() {
        let mut row = div().flex();
        for (col_ix, (date, in_month)) in week.iter().enumerate() {
            let date = *date;
            let on = selected == Some(date);
            let is_today = date == today;
            let blocked = max.is_some_and(|m| date > m);
            let pick = pick.clone();
            let cell = div()
                .id((prefix, row_ix * 7 + col_ix))
                .debug_selector(move || format!("{prefix}-day-{date}"))
                .role(gpui::Role::Button)
                .aria_label(day_label(date, &l))
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .flex()
                .flex_1()
                .h(themes::metrics::ruled_rows(
                    themes::metrics::LAYOUT_DAY_TILE,
                    &[themes::metrics::font_size_xs()],
                    themes::metrics::border_width_hairline() * 2.0,
                ))
                .items_center()
                .justify_center()
                .rounded(themes::metrics::radius_sm())
                .border(themes::metrics::border_width_hairline())
                .border_color(gpui::transparent_black())
                .text_size(themes::metrics::font_size_xs())
                .text_color(if blocked {
                    crate::controls::dimmed(tokens.text_subtle, colors.opacity)
                } else if on {
                    colors.text_on_accent
                } else if *in_month {
                    colors.text
                } else {
                    tokens.text_subtle
                })
                .when(on, |d| {
                    d.bg(colors.element_background)
                        .font_weight(themes::metrics::font_weight_semibold())
                })
                .when(is_today && !on, |d| d.border_color(colors.border_strong))
                .child(date.day().to_string());
            row = row.child(if blocked {
                cell
            } else {
                crate::controls::on_menu_row(cell.cursor_pointer(), cx, move |this, window, cx| {
                    pick(this, date, window, cx)
                })
            });
        }
        grid = grid.child(row);
    }
    grid
}
