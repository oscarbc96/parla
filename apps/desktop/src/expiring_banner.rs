//! The "session ends soon" strip with a sign-in-again button (states-045): the warning flavour
//! of [`crate::expiry_banner`].

use gpui::{App, IntoElement, Window, div, prelude::*};
use themes::{ActiveTheme as _, metrics, parla_tokens};

/// Renders the banner, naming `workspace`. `on_sign_in` runs when the button is clicked, or
/// activated with Enter or Space.
pub fn expiring_banner(
    cx: &App,
    workspace: &str,
    on_sign_in: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let colors = cx.theme().colors();
    let soft = parla_tokens(cx.theme()).warning_soft;
    let message = t!(cx, "expiring-message", workspace = workspace.to_string()).to_string();
    let detail = t!(cx, "expiring-detail").to_string();
    div()
        .id("expiring-banner")
        .debug_selector(|| "expiring-banner".into())
        .flex()
        .items_center()
        .gap(metrics::SPACE_5)
        .px(metrics::SPACE_6)
        .py(metrics::SPACE_5)
        .bg(soft)
        .text_color(colors.text)
        .text_size(metrics::font_size_md())
        .child(
            components::icon::Icon::new(components::icon::IconName::Clock)
                .size(metrics::ICON_SIZE_MD)
                .color(cx.theme().status().warning),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .gap_x(metrics::SPACE_2)
                .child(
                    div()
                        .font_weight(metrics::font_weight_bold())
                        .child(message),
                )
                .child(detail),
        )
        .child(components::controls::on_activate_app(
            components::controls::compact(components::controls::button(
                "sign-in-again-expiring",
                t!(cx, "expiry-sign-in-again").to_string(),
                components::controls::ButtonKind::Primary,
                true,
                colors,
            ))
            .flex_none()
            .debug_selector(|| "sign-in-again-expiring".into()),
            on_sign_in,
        ))
}
