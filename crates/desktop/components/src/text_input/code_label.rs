//! The language label at the top right of each code block being written, and
//! the list it opens to change that block's language.

use gpui::{AnyElement, App, Entity, SharedString, anchored, deferred, div, prelude::*, px};
use i18n::Translate as _;
use themes::{ActiveTheme as _, metrics, parla_tokens};

use super::TextInput;
use crate::snippet::Language;

/// The label of the block starting at `start`, with its list when `open`.
pub(super) fn code_label(
    input: &Entity<TextInput>,
    start: usize,
    language: &'static Language,
    open: bool,
    cx: &App,
) -> AnyElement {
    let colors = *cx.theme().colors();
    let tokens = parla_tokens(cx.theme());
    let l = cx.localizer();
    let name: SharedString = language.display(l).into();
    let id = language.id;
    let toggle = input.clone();
    let button = crate::controls::on_activate_app(
        div()
            .id(("code-language", start))
            .debug_selector(move || format!("code-language-{id}"))
            .key_context(crate::composer::BUTTON_CONTEXT)
            .px(metrics::SPACE_2)
            .rounded(metrics::RADIUS_SM)
            .border_1()
            .border_color(gpui::transparent_black())
            .bg(tokens.bg_sunken)
            .text_size(metrics::FONT_SIZE_2XS)
            .text_color(tokens.text_subtle)
            .cursor_pointer()
            .hover(move |d| d.text_color(colors.text))
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(&colors))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(
                t!(l, "composer-code-language", language = name.as_ref()).into_owned(),
            ))
            .child(name),
        move |_, cx| toggle.update(cx, |i, cx| i.toggle_code_menu(start, cx)),
    )
    // The press is the label's alone: the caret stays where it is.
    .occlude()
    .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
        window.prevent_default();
        cx.stop_propagation();
    });
    if !open {
        return button.into_any_element();
    }
    let outside = input.clone();
    let hover = colors.element_hover;
    let rows = crate::snippet::fence_languages().map(|lang| {
        let pick = input.clone();
        let id = lang.id;
        let current = id == language.id;
        crate::controls::on_activate_app(
            div()
                .id(id)
                .debug_selector(move || format!("code-language-option-{id}"))
                .key_context(crate::composer::BUTTON_CONTEXT)
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_4)
                .h(metrics::LAYOUT_MENU_ROW)
                .px(metrics::SPACE_4)
                .rounded(metrics::RADIUS_MD)
                .text_size(metrics::FONT_SIZE_XS)
                .text_color(colors.text)
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(&colors))
                .child(div().flex_1().child(lang.display(l)))
                .when(current, |d| {
                    d.font_weight(metrics::FONT_WEIGHT_SEMIBOLD).child(
                        crate::icon::Icon::new(crate::icon::IconName::Check)
                            .size(metrics::ICON_SIZE_SM)
                            .color(tokens.accent_soft_text),
                    )
                }),
            move |_, cx| pick.update(cx, |i, cx| i.set_code_language(start, id, cx)),
        )
    });
    let list = div()
        .id("code-language-menu")
        .debug_selector(|| "code-language-menu".into())
        .w(metrics::LAYOUT_POPOVER_SM)
        .max_h(metrics::LAYOUT_POPOVER_SM)
        .overflow_y_scroll()
        .occlude()
        .flex()
        .flex_col()
        .gap(metrics::SPACE_1)
        .p(metrics::SPACE_3)
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .shadow_md()
        .on_mouse_down_out(move |_, _, cx| {
            outside.update(cx, |i, cx| i.close_code_menu_outside(cx));
        })
        .children(rows);
    div()
        .child(button)
        .child(deferred(
            anchored().snap_to_window_with_margin(px(8.0)).child(list),
        ))
        .into_any_element()
}
