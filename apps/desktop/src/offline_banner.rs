//! The "you are offline" strip above the composer (the MessageStates
//! board): a warning-soft card that says how many messages wait to send,
//! with a Retry now button. The realtime connection retries by itself with a
//! backoff, so the text is static: no countdown, no timer.

use gpui::{App, IntoElement, Window, div, prelude::*};
use themes::{ActiveTheme as _, metrics, parla_tokens};

/// Renders the strip. `queued` is how many messages wait to send; it picks
/// the wording. `on_retry` runs when the button is clicked, or activated
/// with Enter or Space.
pub fn offline_banner(
    cx: &App,
    queued: usize,
    on_retry: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let colors = cx.theme().colors();
    let soft = parla_tokens(cx.theme()).warning_soft;
    let warning = cx.theme().status().warning;
    div()
        .debug_selector(|| "offline-banner".into())
        .flex()
        .items_center()
        .gap(metrics::SPACE_4)
        .px(metrics::SPACE_5)
        .py(metrics::SPACE_4)
        .rounded(metrics::RADIUS_MD)
        .bg(soft)
        .text_color(warning)
        .text_size(metrics::FONT_SIZE_SM)
        .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
        .child(
            components::icon::Icon::new(components::icon::IconName::WifiOff)
                .size(metrics::ICON_SIZE_MD)
                .color(warning),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(domain::timeline::offline_queued_text(
                    queued,
                    i18n::Translate::localizer(cx),
                )),
        )
        .child(components::controls::on_activate_app(
            components::controls::compact(components::controls::button(
                "offline-retry-now",
                t!(cx, "offline-retry-now").to_string(),
                components::controls::ButtonKind::Secondary,
                true,
                colors,
            ))
            .flex_none()
            .debug_selector(|| "offline-retry-now".into()),
            on_retry,
        ))
}
