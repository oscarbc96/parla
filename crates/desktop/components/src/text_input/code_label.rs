//! The language label at the top right of each code block being written, and
//! the list it opens to change that block's language.

use gpui::{
    AnyElement, App, Entity, FocusHandle, Focusable as _, KeyDownEvent, ScrollHandle, SharedString,
    Window, anchored, deferred, div, prelude::*,
};
use i18n::{Localizer, Translate as _};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use super::TextInput;
use crate::a11y::Named as _;
use crate::search_field;
use crate::snippet::Language;

/// Key context of the open list, where the draft's editing keys are unbound.
pub(super) const KEY_CONTEXT: &str = "CodeLanguageList";

/// The focus of each row of the open list, its scroll and what was typed to
/// filter it.
#[derive(Clone)]
pub(super) struct ListFocus {
    /// One per language, in menu order, filtered out or not.
    rows: Vec<FocusHandle>,
    /// Takes the keyboard while nothing matches.
    none: FocusHandle,
    scroll: ScrollHandle,
    query: String,
    /// The languages shown, as indices into the menu order.
    shown: Vec<usize>,
}

impl ListFocus {
    /// Focuses the row of `current` and scrolls it into view.
    pub(super) fn open(current: &str, window: &mut Window, cx: &mut App) -> Self {
        let mut at = 0;
        let rows: Vec<FocusHandle> = crate::snippet::fence_languages()
            .enumerate()
            .map(|(i, l)| {
                if l.id == current {
                    at = i;
                }
                cx.focus_handle().tab_stop(true)
            })
            .collect();
        let list = Self {
            shown: (0..rows.len()).collect(),
            rows,
            none: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            query: String::new(),
        };
        list.focus(at, window, cx);
        list
    }

    pub(super) fn query(&self) -> &str {
        &self.query
    }

    /// Shows the languages whose name or id holds `query`, ignoring case, and
    /// focuses the one named exactly so, else the first.
    pub(super) fn filter(&mut self, query: String, window: &mut Window, cx: &mut App) {
        let needle = query.to_lowercase();
        let l = cx.localizer();
        let mut exact = 0;
        self.shown = crate::snippet::fence_languages()
            .enumerate()
            .filter_map(|(i, lang)| {
                let name = lang.display(l).to_lowercase();
                (name.contains(&needle) || lang.id.contains(&needle)).then_some((i, name, lang.id))
            })
            .enumerate()
            .map(|(at, (i, name, id))| {
                if name == needle || id == needle {
                    exact = at;
                }
                i
            })
            .collect();
        self.query = query;
        if self.shown.is_empty() {
            window.focus(&self.none, cx);
        } else {
            self.focus(exact, window, cx);
        }
    }

    pub(super) fn has_focus(&self, window: &Window) -> bool {
        self.none.is_focused(window) || self.rows.iter().any(|f| f.is_focused(window))
    }

    /// Focuses the row shown at `at`.
    fn focus(&self, at: usize, window: &mut Window, cx: &mut App) {
        if let Some(row) = self.shown.get(at).and_then(|&i| self.rows.get(i)) {
            window.focus(row, cx);
            self.scroll.scroll_to_item(at);
        }
    }

    /// Moves the focus by one row shown, around both ends.
    fn step(&self, forward: bool, window: &mut Window, cx: &mut App) {
        let n = self.shown.len();
        let focused = |&i: &usize| self.rows[i].is_focused(window);
        if let Some(at) = self.shown.iter().position(focused) {
            let by = if forward { 1 } else { n - 1 };
            self.focus((at + by) % n, window, cx);
        }
    }
}

/// The field showing what was typed to filter the list. The keys go to the
/// focused row, so it draws no caret of its own.
fn search_field(query: &str, l: &Localizer, cx: &App) -> AnyElement {
    let colors = *cx.theme().colors();
    let tokens = parla_tokens(cx.theme());
    let hint: SharedString = t!(l, "composer-code-language-search").into_owned().into();
    div()
        .id("code-language-search")
        .debug_selector(|| "code-language-search".into())
        .role(gpui::Role::SearchInput)
        .aria_label(hint.clone())
        .aria_value(SharedString::from(query.to_string()))
        .h(metrics::LAYOUT_INPUT_MIN)
        .flex_none()
        .flex()
        .items_center()
        .gap(metrics::SPACE_4)
        .px(metrics::SPACE_4)
        .rounded(metrics::radius_md())
        .border(metrics::border_width_strong())
        .border_color(colors.border_focused)
        .bg(colors.surface_background)
        .text_size(metrics::font_size_xs())
        .child(
            crate::icon::Icon::new(crate::icon::IconName::Search)
                .size(metrics::ICON_SIZE_SM)
                .color(tokens.text_subtle),
        )
        .child(if query.is_empty() {
            div()
                .min_w_0()
                .truncate()
                .text_color(colors.text_muted)
                .child(hint)
        } else {
            div()
                .min_w_0()
                .truncate()
                .text_color(colors.text)
                .child(query.to_string())
        })
        .into_any_element()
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
            .rounded(metrics::radius_sm())
            .border(metrics::border_width_hairline())
            .border_color(gpui::transparent_black())
            .bg(tokens.bg_sunken)
            .text_size(metrics::font_size_2xs())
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
    let languages: Vec<_> = crate::snippet::fence_languages().zip(&focus.rows).collect();
    let rows = focus.shown.iter().map(|&i| {
        let (lang, row) = languages[i];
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
                .h(metrics::text_rows(
                    metrics::LAYOUT_MENU_ROW,
                    &[metrics::font_size_xs()],
                ))
                .px(metrics::SPACE_4)
                .rounded(metrics::radius_md())
                .text_size(metrics::font_size_xs())
                .text_color(colors.text)
                .cursor_pointer()
                .hover(move |d| d.bg(hover))
                .track_focus(row)
                .focus_visible(crate::controls::focus_style(&colors))
                .child(div().flex_1().child(choice))
                .when(current, |d| {
                    d.font_weight(metrics::font_weight_semibold()).child(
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
    let options = div()
        .id("code-language-menu")
        .debug_selector(|| "code-language-menu".into())
        .role(gpui::Role::Menu)
        .aria_label(title)
        .max_h(metrics::LAYOUT_POPOVER_SM)
        .overflow_y_scroll()
        .track_scroll(&focus.scroll)
        .flex()
        .flex_col()
        .gap(metrics::SPACE_1)
        .children(rows);
    let none = focus.shown.is_empty().then(|| {
        let text: SharedString = t!(l, "composer-code-language-none").into_owned().into();
        div()
            .id("code-language-none")
            .debug_selector(|| "code-language-none".into())
            .key_context(crate::composer::BUTTON_CONTEXT)
            .track_focus(&focus.none)
            .role(gpui::Role::Status)
            .aria_label(text.clone())
            .px(metrics::SPACE_4)
            .text_size(metrics::font_size_xs())
            .text_color(colors.text_muted)
            .child(text)
    });
    let list = div()
        .w(metrics::LAYOUT_POPOVER_SM)
        .key_context(KEY_CONTEXT)
        .on_key_down({
            let focus = focus.clone();
            let input = input.clone();
            move |ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                let search = |query: String, window: &mut Window, cx: &mut App| {
                    input.update(cx, |i, cx| i.search_code_languages(query, window, cx));
                };
                if let Some(edit) = search_field::editing(k, cfg!(target_os = "macos")) {
                    let mut query = focus.query().to_string();
                    search_field::apply(&mut query, edit);
                    search(query, window, cx);
                    cx.stop_propagation();
                    return;
                }
                // Ctrl with Alt is AltGr, and Alt alone types on macOS: both
                // may spell a name, such as the # of C#.
                if k.modifiers.platform || (k.modifiers.control && !k.modifiers.alt) {
                    return;
                }
                match k.key.as_str() {
                    "up" => focus.step(false, window, cx),
                    "down" => focus.step(true, window, cx),
                    "tab" => focus.step(!k.modifiers.shift, window, cx),
                    "escape" => {
                        input.update(cx, |i, cx| i.close_code_menu(cx));
                    }
                    "enter" | "space" => return,
                    _ => match search_field::typed(k) {
                        Some(c) if !c.chars().any(char::is_control) => {
                            search(format!("{}{c}", focus.query()), window, cx)
                        }
                        _ => return,
                    },
                }
                cx.stop_propagation();
            }
        })
        .occlude()
        .flex()
        .flex_col()
        .gap(metrics::SPACE_2)
        .p(metrics::SPACE_3)
        .rounded(metrics::radius_lg())
        .border(metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
        .on_mouse_down_out(move |_, _, cx| {
            outside.update(cx, |i, cx| i.close_code_menu_outside(cx));
        })
        .child(search_field(focus.query(), l, cx))
        .child(options)
        .children(none);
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
