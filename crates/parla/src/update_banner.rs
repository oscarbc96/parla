//! The "update available" strip: **Update**, progress, **Restart to update**
//! and the failure states, each with the download link as the fallback.

use gpui::{App, IntoElement, Window, div, prelude::*};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use components::controls::IconButtonSize;
use components::icon::{Icon, IconName};

use crate::toast::ConfigBanner;
use crate::updates::{UpdateNotice, UpdatePhase};

/// Renders the strip for `notice`. The buttons run the update flow directly
/// (`crate::updates`), so the strip works the same in the app and in tests.
pub fn update_banner(cx: &App, notice: &UpdateNotice) -> impl IntoElement {
    let theme = cx.theme();
    let colors = *theme.colors();
    let tokens = parla_tokens(theme);
    let failed = matches!(notice.phase, UpdatePhase::Failed(_));
    let downloading = matches!(notice.phase, UpdatePhase::Downloading { .. });
    let offered = matches!(notice.phase, UpdatePhase::Offer);
    let dismissable = offered || failed;
    let url = notice.url.clone();
    let tag = notice.tag.clone();

    let (ground, icon, tint) = if failed {
        (tokens.danger_soft, IconName::Alert, theme.status().error)
    } else {
        (tokens.info_soft, IconName::Download, tokens.info)
    };

    let ring = components::controls::ring(&colors);
    let dismiss_label: gpui::SharedString = t!(cx, "update-dismiss").to_string().into();
    let body = if downloading {
        let percent = match notice.phase {
            UpdatePhase::Downloading { percent } => percent,
            _ => 0,
        };
        div()
            .id("update-text")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .child(
                div()
                    .text_size(metrics::FONT_SIZE_XS)
                    .text_color(tokens.text_subtle)
                    .child(notice.text.clone()),
            )
            .child(
                div()
                    .id("update-progress")
                    .debug_selector(|| "update-progress".into())
                    .role(gpui::Role::ProgressIndicator)
                    .aria_label(gpui::SharedString::from(notice.text.clone()))
                    .aria_min_numeric_value(0.0)
                    .aria_max_numeric_value(100.0)
                    .aria_numeric_value(f64::from(percent))
                    .w_full()
                    .h(metrics::SPACE_3)
                    .rounded_full()
                    .bg(tokens.bg_sunken)
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(f32::from(percent) / 100.0))
                            .rounded_full()
                            .bg(tokens.signal),
                    ),
            )
    } else {
        div()
            .id("update-body")
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_1)
            .child(
                div()
                    .id("update-text")
                    .debug_selector(|| "update-text".into())
                    .font_weight(metrics::FONT_WEIGHT_BOLD)
                    .child(notice.text.clone()),
            )
            // Why only Download is offered (a build that cannot replace itself).
            .children(notice.hint.clone().map(|hint| {
                div()
                    .id("update-hint")
                    .debug_selector(|| "update-hint".into())
                    .text_size(metrics::FONT_SIZE_XS)
                    .text_color(tokens.text_subtle)
                    .child(hint)
            }))
    };

    let release_notes = offered.then(|| {
        let url = url.clone();
        components::controls::on_activate_app(
            div()
                .id("update-release-notes")
                .debug_selector(|| "update-release-notes".into())
                .flex_none()
                .role(gpui::Role::Button)
                .aria_label(t!(cx, "update-release-notes").to_string())
                .text_size(metrics::FONT_SIZE_SM)
                .text_color(colors.text_accent)
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(move |s| s.shadow(ring.clone()))
                .hover(move |d| d.text_color(colors.text))
                .child(t!(cx, "update-release-notes").to_string()),
            move |_: &mut Window, cx: &mut App| cx.open_url(&url),
        )
    });

    let button = |id: &'static str, label: &str, primary: bool| {
        components::controls::compact(components::controls::button(
            id,
            label.to_string(),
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

    // The board fills Download when it is the only way in (no in-app Update);
    // with Update beside it, Download stays the outlined fallback.
    let download_primary = notice.install_label.is_none();
    // When macOS blocked the install, allowing it comes first; Try again follows.
    let install_primary = notice.settings_label.is_none();

    div()
        .id("update-banner")
        .debug_selector(|| "update-banner".into())
        .flex()
        .items_center()
        .gap(metrics::SPACE_5)
        .px(metrics::SPACE_6)
        .py(metrics::SPACE_5)
        .bg(ground)
        .text_color(colors.text)
        .text_size(metrics::FONT_SIZE_SM)
        .border_t_1()
        .border_color(colors.border)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .child(Icon::new(icon).size(metrics::ICON_SIZE_LG).color(tint)),
        )
        .child(body)
        .children(notice.settings_label.as_ref().map(|label| {
            components::controls::on_activate_app(
                button("update-open-settings", label, true),
                |_: &mut Window, cx: &mut App| {
                    cx.open_url(crate::updates::APP_MANAGEMENT_SETTINGS);
                },
            )
        }))
        .children(notice.install_label.as_ref().map(|label| {
            components::controls::on_activate_app(
                button("update-install", label, install_primary),
                |window: &mut Window, cx: &mut App| {
                    crate::updates::start_install(cx);
                    window.refresh();
                },
            )
        }))
        .children(notice.restart_label.as_ref().map(|label| {
            components::controls::on_activate_app(
                button("update-restart", label, true),
                |_: &mut Window, cx: &mut App| crate::updates::restart_to_update(cx),
            )
        }))
        .children(release_notes)
        .children((offered || failed).then(|| {
            components::controls::on_activate_app(
                button("update-download", &notice.download_label, download_primary),
                move |_: &mut Window, cx: &mut App| cx.open_url(&url),
            )
        }))
        .children(offered.then(|| {
            components::controls::on_activate_app(
                button("update-skip", &notice.skip_label, false),
                move |window: &mut Window, cx: &mut App| {
                    crate::updates::skip_version(&tag, cx);
                    window.refresh();
                },
            )
        }))
        .children(dismissable.then(|| {
            components::controls::icon_button_sized(
                "update-dismiss",
                IconName::X,
                dismiss_label,
                IconButtonSize::Large,
                &colors,
                |window: &mut Window, cx: &mut App| {
                    let banner = cx.global_mut::<ConfigBanner>();
                    banner.clear_update_notice();
                    banner.dismissed = true;
                    window.refresh();
                },
            )
            .debug_selector(|| "update-dismiss".into())
        }))
}

/// The "Update ready" card (board States: a 380px popover): a check in the
/// success colour, the version that is in place, that drafts are kept, and
/// **Restart now** or **Later**. It replaces the strip once the update is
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
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .shadow_lg()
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
                        .text_size(metrics::FONT_SIZE_MD)
                        .font_weight(metrics::FONT_WEIGHT_BOLD)
                        .child(t!(cx, "update-ready-title").to_string()),
                )
                .child(
                    div()
                        .text_size(metrics::FONT_SIZE_SM)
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
