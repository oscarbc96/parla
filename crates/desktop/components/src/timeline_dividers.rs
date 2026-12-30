//! Day dividers and the "New" divider of the timeline, computed once per
//! window change (never per frame): pure functions over the loaded messages.

use gpui::{AnyElement, Div, Stateful, div, prelude::*};
use i18n::Localizer;
use themes::{Theme, metrics, parla_tokens};

pub use domain::timeline::{
    DayLabel, Lead, RowLayout, TopEdge, compute, day_label, day_text, local_day, next_midnight,
    quick_dates, start_of_day_ts,
};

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
    let rule = || {
        div()
            .h(themes::metrics::border_width_hairline())
            .flex_1()
            .bg(c.border)
    };
    let hover = c.element_hover;
    let pill = div()
        .id(("timeline-day-pill", ix))
        .debug_selector(move || format!("timeline-day-divider-pill-{ix}"))
        .role(gpui::Role::Button)
        .aria_label(label)
        .h(themes::metrics::ruled_rows(
            PILL_HEIGHT,
            &[themes::metrics::font_size_xs()],
            themes::metrics::border_width_hairline() * 2.0,
        ))
        .flex()
        .items_center()
        .px(metrics::SPACE_5)
        .rounded(metrics::radius_full())
        .border(metrics::border_width_hairline())
        .border_color(c.border)
        .bg(c.surface_background)
        .text_size(metrics::font_size_xs())
        .font_weight(themes::metrics::font_weight_semibold())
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
        .text_size(metrics::font_size_2xs())
        // Caps tracking (tokens: tracking.caps 0.06em) waits for letter spacing in GPUI.
        .font_weight(themes::metrics::font_weight_bold())
        .text_color(tk.signal_text)
        .child(
            div()
                .h(themes::metrics::border_width_hairline())
                .flex_1()
                .bg(tk.signal),
        )
        .child(domain::timeline::new_divider_text(l).to_uppercase())
        .into_any_element()
}
