//! The "Parla quit unexpectedly" dialog shown at the launch after a crash
//! (board States): an alert tile, the redacted report's first lines in a
//! mono box, a privacy line, and Open report folder, Delete report and Keep.
//! Reports never leave this device, so there is no Send.

use components::controls::{ButtonKind, button, on_activate_app};
use components::icon::{Icon, IconName};
use gpui::{AnyElement, App, IntoElement, SharedString, Window, div, prelude::*, px};
use themes::{ActiveTheme as _, metrics, parla_tokens};

/// Lines of the report the dialog previews.
pub const PREVIEW_LINES: usize = 10;

/// One of the dialog's buttons.
pub type CrashAction = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// What the dialog's buttons do.
pub struct CrashActions {
    pub open_folder: CrashAction,
    pub delete: CrashAction,
    pub keep: CrashAction,
}

/// The first [`PREVIEW_LINES`] lines of a report.
pub fn preview_of(report: &str) -> String {
    report
        .lines()
        .take(PREVIEW_LINES)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The dialog over a scrim on the whole window. `preview` is the newest
/// report's opening lines (already redacted when it was written).
pub fn render(
    preview: Option<SharedString>,
    actions: CrashActions,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let colors = *theme.colors();
    let tokens = parla_tokens(theme);
    let l = i18n::gpui::localizer(cx);
    let code_font = cx
        .try_global::<settings::SettingsStore>()
        .map(|s| SharedString::from(s.current().buffer_font_family.clone()))
        .unwrap_or_else(|| components::rich_text::DEFAULT_CODE_FONT.into());
    let CrashActions {
        open_folder,
        delete,
        keep,
    } = actions;
    let keep = std::rc::Rc::new(keep);
    let escape_keep = keep.clone();
    let card = div()
        .id("crash-dialog")
        .debug_selector(|| "crash-dialog".into())
        .role(gpui::Role::AlertDialog)
        .aria_label(t!(l, "crash-title").into_owned())
        .occlude()
        .on_key_down(move |ev: &gpui::KeyDownEvent, window, cx| {
            if ev.keystroke.key == "escape" {
                cx.stop_propagation();
                escape_keep(window, cx);
            }
        })
        .w_full()
        .max_w(metrics::LAYOUT_DIALOG_LG)
        .flex()
        .flex_col()
        .gap(metrics::SPACE_6)
        .p(metrics::SPACE_7)
        .rounded(metrics::RADIUS_TILE)
        .border_1()
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .shadow_lg()
        .child(
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_5)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(metrics::LAYOUT_SUGGESTION_TILE)
                        .rounded(metrics::RADIUS_MD)
                        .bg(tokens.danger_soft)
                        .child(
                            Icon::new(IconName::Alert)
                                .size(metrics::ICON_SIZE_MD)
                                .color(theme.status().error),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(metrics::SPACE_1)
                        .child(
                            div()
                                .text_size(metrics::FONT_SIZE_XL)
                                .font_weight(metrics::FONT_WEIGHT_BOLD)
                                .child(t!(l, "crash-title").into_owned()),
                        )
                        .child(
                            div()
                                .text_size(metrics::FONT_SIZE_SM)
                                .text_color(colors.text_muted)
                                .child(t!(l, "crash-detail").into_owned()),
                        ),
                ),
        )
        .children(preview.map(|p| {
            div()
                .debug_selector(|| "crash-preview".into())
                .max_h(metrics::LAYOUT_PASTE_PREVIEW_H)
                .overflow_hidden()
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_4)
                .rounded(metrics::RADIUS_MD)
                .border_1()
                .border_color(tokens.code_border)
                .bg(tokens.bg_sunken)
                .font_family(code_font)
                .text_size(metrics::FONT_SIZE_XS)
                .text_color(colors.text_muted)
                .children(p.lines().map(|line| {
                    div()
                        .whitespace_nowrap()
                        .child(SharedString::from(line.to_string()))
                }))
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_3)
                .text_size(metrics::FONT_SIZE_XS)
                .text_color(tokens.text_subtle)
                .child(
                    Icon::new(IconName::Shield)
                        .size(metrics::ICON_SIZE_SM)
                        .color(tokens.text_subtle),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(t!(l, "crash-privacy").into_owned()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .child(on_activate_app(
                    button(
                        "crash-open-folder",
                        t!(l, "crash-open-folder").into_owned(),
                        ButtonKind::Secondary,
                        true,
                        &colors,
                    )
                    .debug_selector(|| "crash-open-folder".into()),
                    open_folder,
                ))
                .child(div().flex_1())
                .child(on_activate_app(
                    button(
                        "crash-delete",
                        t!(l, "crash-delete").into_owned(),
                        ButtonKind::Secondary,
                        true,
                        &colors,
                    )
                    .debug_selector(|| "crash-delete".into()),
                    delete,
                ))
                .child(on_activate_app(
                    button(
                        "crash-keep",
                        t!(l, "crash-keep").into_owned(),
                        ButtonKind::Primary,
                        true,
                        &colors,
                    )
                    .debug_selector(|| "crash-keep".into()),
                    move |w, cx| keep(w, cx),
                )),
        );
    over_scrim("crash-scrim", card.into_any_element(), window, cx)
}

/// `card` centred near the top of the window over a scrim that covers it
/// and takes every click: the launch notices' frame (the crash dialog, the
/// plugin turned off at launch).
pub fn over_scrim(id: &'static str, card: AnyElement, window: &Window, cx: &App) -> AnyElement {
    let tokens = parla_tokens(cx.theme());
    let viewport = window.viewport_size();
    gpui::deferred(
        gpui::anchored()
            .position(gpui::point(px(0.0), px(0.0)))
            .child(
                div()
                    .id(id)
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .justify_center()
                    .items_start()
                    .px(metrics::SPACE_6)
                    .pt(metrics::LAYOUT_DIALOG_TOP)
                    .bg(tokens.bg_overlay)
                    .occlude()
                    .child(card),
            ),
    )
    .priority(2)
    .into_any_element()
}
