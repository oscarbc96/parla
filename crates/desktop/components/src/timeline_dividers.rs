//! Day dividers and the "New" divider of the timeline, computed once per
//! window change (never per frame): pure functions over the loaded messages.

use gpui::{AnyElement, Div, Stateful, div, prelude::*};
use i18n::Localizer;
use jiff::{Timestamp, tz::TimeZone};
use themes::{Theme, metrics, parla_tokens};

pub use domain::timeline::{
    DayLabel, Lead, compute, day_label, local_day, next_midnight, quick_dates, start_of_day_ts,
};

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
