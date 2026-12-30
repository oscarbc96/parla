//! The "cannot open cache" banner and the platform disk-encryption check.

use gpui::{App, ClickEvent, IntoElement, Window, div, prelude::*};
use themes::ActiveTheme as _;

/// Banner text for an unreadable local cache of workspace `display_name`.
pub fn text(l: &i18n::Localizer, display_name: &str) -> String {
    t!(l, "store-banner-unreadable", provider = display_name).into_owned()
}

/// Banner text for a cache that could not be opened this time but is not
/// known to be damaged: nothing is lost and Try again reopens it.
pub fn unavailable_text(l: &i18n::Localizer, display_name: &str) -> String {
    t!(l, "store-banner-unavailable", provider = display_name).into_owned()
}

/// Where Details leads: the offline docs' "Rebuild a cache" section.
pub const DETAILS_URL: &str = "https://justparla.com/docs/offline/#rebuild-a-cache";

/// Renders the banner (board States): the surface ground, a shield in the
/// danger colour, "Running without the cache" over what that means, and
/// Details (the docs) and Rebuild cache, or, when the cache is only
/// unavailable (nothing is damaged), Try again. `on_rebuild` is the button's
/// click either way.
pub fn store_banner(
    cx: &App,
    display_name: &str,
    health: crate::session::StoreHealth,
    busy: bool,
    on_rebuild: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    use themes::metrics;
    let colors = cx.theme().colors();
    let tokens = themes::parla_tokens(cx.theme());
    let retry = health == crate::session::StoreHealth::Unavailable;
    div()
        .debug_selector(|| "store-banner".into())
        .flex()
        .flex_wrap()
        .items_center()
        .gap(metrics::SPACE_5)
        .px(metrics::SPACE_6)
        .py(metrics::SPACE_5)
        .bg(colors.surface_background)
        .text_color(colors.text)
        .text_size(metrics::font_size_md())
        .border_b(themes::metrics::border_width_hairline())
        .border_color(tokens.border_subtle)
        .child(
            components::icon::Icon::new(components::icon::IconName::Shield)
                .size(metrics::ICON_SIZE_MD)
                .color(cx.theme().status().error),
        )
        .child(
            div()
                .flex_1()
                // Narrow windows put the buttons under the text instead of
                // squeezing it into a tall column.
                .min_w(metrics::LAYOUT_POPOVER_SM)
                .flex()
                .flex_col()
                .gap(metrics::SPACE_1)
                .child(
                    div()
                        .font_weight(metrics::font_weight_bold())
                        .child(t!(cx, "store-banner-title").to_string()),
                )
                .child(
                    div()
                        .text_size(metrics::font_size_sm())
                        .text_color(colors.text_muted)
                        .child(if health == crate::session::StoreHealth::Unavailable {
                            unavailable_text(&i18n::gpui::localizer(cx), display_name)
                        } else {
                            text(&i18n::gpui::localizer(cx), display_name)
                        }),
                ),
        )
        .child(components::controls::on_activate_app(
            components::controls::compact(components::controls::button(
                "store-details",
                t!(cx, "store-banner-details").to_string(),
                components::controls::ButtonKind::Secondary,
                true,
                colors,
            ))
            .flex_none()
            .debug_selector(|| "store-details".into()),
            |_: &mut Window, cx: &mut App| cx.open_url(DETAILS_URL),
        ))
        .child(
            components::controls::compact(components::controls::button(
                if retry {
                    "retry-store"
                } else {
                    "rebuild-cache"
                },
                if retry && busy {
                    t!(cx, "store-banner-retrying").to_string()
                } else if retry {
                    t!(cx, "store-banner-retry").to_string()
                } else {
                    t!(cx, "store-banner-rebuild").to_string()
                },
                components::controls::ButtonKind::Secondary,
                !busy,
                colors,
            ))
            .flex_none()
            .debug_selector(move || {
                if retry {
                    "retry-store"
                } else {
                    "rebuild-cache"
                }
                .into()
            })
            .on_click(on_rebuild),
        )
}

/// The "Local store is nearly full" strip with a Manage storage button
/// (`on_manage` opens the Settings storage page). Static text: no timer.
pub fn store_full_banner(
    cx: &App,
    on_manage: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    use themes::metrics;
    let colors = cx.theme().colors();
    let l = i18n::gpui::localizer(cx);
    let free = components::files::format_size(
        cx.try_global::<crate::store_usage::StoreUsage>()
            .map_or(0, |u| u.free_bytes),
        &l,
    );
    div()
        .debug_selector(|| "store-full-banner".into())
        .flex()
        .items_center()
        .gap(metrics::SPACE_5)
        .px(metrics::SPACE_6)
        .py(metrics::SPACE_5)
        .bg(colors.surface_background)
        .text_color(colors.text)
        .text_size(metrics::font_size_sm())
        .border_b(themes::metrics::border_width_hairline())
        .border_color(colors.border)
        .child(
            components::icon::Icon::new(components::icon::IconName::Server)
                .size(metrics::ICON_SIZE_LG)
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
                        .child(t!(l, "store-full-message").to_string()),
                )
                .child(
                    div()
                        .min_w_0()
                        .child(t!(l, "store-full-detail", free = free).to_string()),
                ),
        )
        .child(components::controls::on_activate_app(
            components::controls::compact(components::controls::button(
                "store-full-manage",
                t!(l, "store-full-manage").to_string(),
                components::controls::ButtonKind::Secondary,
                true,
                colors,
            ))
            .flex_none()
            .debug_selector(|| "store-full-manage".into()),
            on_manage,
        ))
}

/// Whether full-disk encryption is on. `None` when unknown (not implemented
/// outside macOS until M7).
pub fn disk_encrypted() -> Option<bool> {
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("fdesetup")
            .arg("isactive")
            .output()
            .ok()?;
        Some(String::from_utf8_lossy(&out.stdout).trim() == "true")
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// [`disk_encrypted`], unknown in the demo workspace (`fixture` is
/// `PARLA_FIXTURE` in a fixture build): its pictures must not depend on the
/// disk of the machine that takes them.
pub fn disk_probe(fixture: Option<&str>) -> Option<bool> {
    if fixture == Some("demo") {
        None
    } else {
        disk_encrypted()
    }
}

/// Shown once per launch when `disk_encrypted()` is `Some(false)`.
pub fn unencrypted_disk_notice(l: &i18n::Localizer) -> String {
    t!(l, "store-notice-unencrypted").into_owned()
}

/// Runs `probe` (the disk-encryption check, which spawns a process on macOS)
/// on a background thread so it never sits on the path to the first paint,
/// and shows [`unencrypted_disk_notice`] when it reports `Some(false)`.
pub fn warn_if_unencrypted_later(
    cx: &mut gpui::App,
    probe: impl FnOnce() -> Option<bool> + Send + 'static,
) {
    let background = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        if background.spawn(async move { probe() }).await == Some(false) {
            cx.update(|cx| {
                let notice = unencrypted_disk_notice(&i18n::gpui::localizer(cx));
                cx.global_mut::<crate::toast::ConfigBanner>()
                    .set_warnings(crate::toast::WarningSource::Disk, vec![notice]);
                cx.refresh_windows();
            });
        }
    })
    .detach();
}
