//! The language label at the top right of each code block being written, and
//! the list it opens to change that block's language.

use gpui::{
    AnyElement, App, Entity, FocusHandle, Focusable as _, KeyDownEvent, ScrollHandle, SharedString,
    Window, anchored, deferred, div, prelude::*,
};
use i18n::Translate as _;
use themes::{ActiveTheme as _, metrics, parla_tokens};

use super::TextInput;
use crate::a11y::Named as _;
use crate::snippet::Language;

/// Key context of the open list, where the draft's editing keys are unbound.
pub(super) const LIST_CONTEXT: &str = "CodeLanguageList";

/// The focus of each row of the open list, and its scroll.
#[derive(Clone)]
pub(super) struct ListFocus {
    rows: Vec<FocusHandle>,
    scroll: ScrollHandle,
}

impl ListFocus {
    /// Focuses the row of `current` and scrolls it into view.
    pub(super) fn open(current: &str, window: &mut Window, cx: &mut App) -> Self {
        let mut at = 0;
        let rows = crate::snippet::fence_languages()
            .enumerate()
            .map(|(i, l)| {
                if l.id == current {
                    at = i;
                }
                cx.focus_handle().tab_stop(true)
            })
            .collect();
        let list = Self {
            rows,
            scroll: ScrollHandle::new(),
        };
        list.focus(at, window, cx);
        list
    }

    pub(super) fn has_focus(&self, window: &Window) -> bool {
        self.rows.iter().any(|f| f.is_focused(window))
    }

    fn focus(&self, at: usize, window: &mut Window, cx: &mut App) {
        if let Some(row) = self.rows.get(at) {
            window.focus(row, cx);
            self.scroll.scroll_to_item(at);
        }
    }

    /// Moves the focus by one row, around both ends.
    fn step(&self, forward: bool, window: &mut Window, cx: &mut App) {
        let n = self.rows.len();
        if let Some(at) = self.rows.iter().position(|f| f.is_focused(window)) {
            let by = if forward { 1 } else { n - 1 };
            self.focus((at + by) % n, window, cx);
        }
    }
}

/// The label of the block starting at `start`, with its list when `open`.
pub(super) fn code_label(
    input: &Entity<TextInput>,
    start: usize,
    language: &'static Language,
    open: Option<&ListFocus>,
    cx: &App,
) -> AnyElement {
    let colors = *cx.theme().colors();
    let tokens = parla_tokens(cx.theme());
    let l = cx.localizer();
    let name: SharedString = language.display(l).into();
    let id = language.id;
    let toggle = input.clone();
    let title: SharedString = t!(l, "composer-code-language", language = name.as_ref())
        .into_owned()
        .into();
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
            .aria_label(title.clone())
            .aria_expanded(open.is_some())
            .child(name),
        move |window, cx| {
            toggle.update(cx, |i, cx| {
                i.toggle_code_menu(start, language.id, window, cx)
            })
        },
    )
    // The press is the label's alone: the caret stays where it is.
    .block_mouse_except_scroll()
    .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
        window.prevent_default();
        cx.stop_propagation();
    });
    let Some(focus) = open else {
        return button.into_any_element();
    };
    let outside = input.clone();
    let hover = colors.element_hover;
    let languages = crate::snippet::fence_languages().zip(&focus.rows);
    let rows = languages.map(|(lang, row)| {
        let pick = input.clone();
        let id = lang.id;
        let current = id == language.id;
        let choice = lang.display(l);
        crate::controls::on_activate_app(
            div()
                .id(id)
                .a11y_option(true, || SharedString::from(choice.to_string()), current)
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
                .track_focus(row)
                .focus_visible(crate::controls::focus_style(&colors))
                .child(div().flex_1().child(choice))
                .when(current, |d| {
                    d.font_weight(metrics::FONT_WEIGHT_SEMIBOLD).child(
                        crate::icon::Icon::new(crate::icon::IconName::Check)
                            .size(metrics::ICON_SIZE_SM)
                            .color(tokens.accent_soft_text),
                    )
                }),
            move |window, cx| {
                // The row goes with the list: the draft takes the focus back.
                let focus = pick.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                pick.update(cx, |i, cx| i.set_code_language(start, id, cx));
            },
        )
    });
    let list = div()
        .id("code-language-menu")
        .debug_selector(|| "code-language-menu".into())
        .role(gpui::Role::Menu)
        .aria_label(title)
        .w(metrics::LAYOUT_POPOVER_SM)
        .max_h(metrics::LAYOUT_POPOVER_SM)
        .overflow_y_scroll()
        .track_scroll(&focus.scroll)
        .key_context(LIST_CONTEXT)
        .on_key_down({
            let focus = focus.clone();
            let input = input.clone();
            move |ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
                    return;
                }
                match k.key.as_str() {
                    "up" => focus.step(false, window, cx),
                    "down" => focus.step(true, window, cx),
                    "tab" => focus.step(!k.modifiers.shift, window, cx),
                    "escape" => {
                        input.update(cx, |i, cx| i.close_code_menu(cx));
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }
        })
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
    // Before the label, so the list opens from the label's top and upwards: the
    // composer is at the foot of the window.
    div()
        .child(
            deferred(
                anchored()
                    .anchor(gpui::Anchor::BottomLeft)
                    .snap_to_window_with_margin(metrics::SPACE_4)
                    .child(list),
            )
            .beyond_window(),
        )
        .child(button)
        .into_any_element()
}
