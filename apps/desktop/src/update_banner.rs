//! The "Update ready" card: **Restart now** or **Later**. Before that, the
//! offer and its progress are a toast ([`crate::update_toast`]).

use gpui::{App, IntoElement, Window, div, prelude::*};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use components::icon::{Icon, IconName};

use crate::toast::ConfigBanner;
use crate::updates::UpdateNotice;

/// The "Update ready" card (board States: a 380px popover): a check in the
/// success colour, the version that is in place, that drafts are kept, and
/// **Restart now** or **Later**. It replaces the toast once the update is
/// installed; the host floats it over the window's bottom right corner.
pub fn update_ready_card(cx: &App, notice: &UpdateNotice) -> impl IntoElement {
    let theme = cx.theme();
    let colors = *theme.colors();
    let tokens = parla_tokens(theme);
    let version = crate::updates::package::desktop_tag_version(&notice.tag)
        .map_or_else(|| notice.tag.clone(), |v| v.to_string());
    let button = |id: &'static str, label: String, primary: bool| {
        components::controls::compact(components::controls::button(
            id,
            label,
            if primary {
                components::controls::ButtonKind::Primary
            } else {
                components::controls::ButtonKind::Secondary
            },
            true,
            &colors,
        ))
        .flex_none()
        .debug_selector(move || id.into())
    };
    div()
        .id("update-ready-card")
        .debug_selector(|| "update-ready-card".into())
        .role(gpui::Role::Dialog)
        .aria_label(t!(cx, "update-ready-title").to_string())
        .occlude()
        .w(metrics::LAYOUT_POPOVER_LG)
        .flex()
        .gap(metrics::SPACE_5)
        .p(metrics::SPACE_6)
        .rounded(metrics::radius_lg())
        .border(metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .shadow(components::controls::shadow(
            components::controls::Shadow::Lg,
        ))
        .child(
            div().flex_none().pt(metrics::SPACE_1).child(
                Icon::new(IconName::CheckCircle)
                    .size(metrics::ICON_SIZE_LG)
                    .color(theme.status().success),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_2)
                .child(
                    div()
                        .text_size(metrics::font_size_md())
                        .font_weight(metrics::font_weight_bold())
                        .child(t!(cx, "update-ready-title").to_string()),
                )
                .child(
                    div()
                        .text_size(metrics::font_size_sm())
                        .text_color(tokens.text_subtle)
                        .child(t!(cx, "update-ready-detail", version = version).to_string()),
                )
                .child(
                    div()
                        .flex()
                        .gap(metrics::SPACE_3)
                        .pt(metrics::SPACE_4)
                        .child(components::controls::on_activate_app(
                            button(
                                "update-restart",
                                t!(cx, "update-restart-now").to_string(),
                                true,
                            ),
                            |_: &mut Window, cx: &mut App| crate::updates::restart_to_update(cx),
                        ))
                        .child(components::controls::on_activate_app(
                            button("update-later", t!(cx, "update-later").to_string(), false),
                            |window: &mut Window, cx: &mut App| {
                                cx.global_mut::<ConfigBanner>().clear_update_notice();
                                window.refresh();
                            },
                        )),
                ),
        )
}
