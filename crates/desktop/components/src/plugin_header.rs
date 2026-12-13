//! The extras a plugin view's `header` adds to the host chrome of
//! [`crate::PluginPanel`]: a badge and a subtitle under the title, the
//! plugin's actions and a More menu beside the host's own buttons.
//!
//! The plugin only names ids, labels, icons and looks; the host draws them
//! with its own controls and sends `ViewEvent::Click(id)` when one is used.
//! A disabled action or menu item sends nothing.

use std::rc::Rc;
use std::sync::Arc;

use client_plugin_view::{
    BadgeBlock, ButtonLook, HeaderAction, HeaderSpec, MenuItem, Tone, ViewEvent, ViewTree,
};
use gpui::{
    AnyElement, App, Div, Hsla, IntoElement, Role, SharedString, Stateful, Window, div, prelude::*,
};
use gpui_base::Placement;
use themes::{Theme, metrics, parla_tokens};

use crate::controls::{self, ButtonKind, on_activate_app};
use crate::icon::{Icon, IconName};
use crate::plugin_view::{OnViewEvent, icon_named};
use crate::popover::Popover;

type Callback = Rc<dyn Fn(&mut Window, &mut App)>;

/// The subtitle's text, its spans joined (the header draws it as one line).
pub fn subtitle_text(spec: &HeaderSpec) -> String {
    spec.subtitle.iter().map(|s| s.text.as_str()).collect()
}

/// Whether the header adds a line under the title.
pub fn has_under_title(spec: &HeaderSpec) -> bool {
    spec.badge.is_some() || !spec.subtitle.is_empty()
}

fn tone_soft(theme: &Theme, tone: Tone) -> (Hsla, Hsla) {
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    let status = theme.status();
    match tone {
        Tone::Accent | Tone::Info => (colors.accent_soft, tokens.accent_soft_text),
        Tone::Success => (tokens.success_soft, status.success),
        Tone::Warning => (tokens.warning_soft, status.warning),
        Tone::Danger => (tokens.danger_soft, status.error),
        Tone::Muted => (tokens.bg_sunken, colors.text_muted),
    }
}

fn badge(badge: &BadgeBlock, theme: &Theme) -> Div {
    let (soft, text) = tone_soft(theme, badge.tone);
    crate::settings_controls::tag(SharedString::from(badge.text.clone()), soft, text)
        .debug_selector(|| "ph-badge".into())
}

/// The badge and the subtitle, as the line under the title.
pub fn under_title(spec: &HeaderSpec, theme: &Theme) -> Div {
    let tokens = parla_tokens(theme);
    div()
        .flex()
        .items_center()
        .gap(metrics::SPACE_3)
        .min_w_0()
        .when_some(spec.badge.as_ref(), |d, b| d.child(badge(b, theme)))
        .when(!spec.subtitle.is_empty(), |d| {
            d.child(
                div()
                    .debug_selector(|| "ph-subtitle".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics::FONT_SIZE_XS)
                    .text_color(tokens.text_subtle)
                    .child(SharedString::from(subtitle_text(spec))),
            )
        })
}

fn glyph(icon: &Option<String>, color: Hsla) -> Option<Icon> {
    icon.as_deref().map(|name| {
        Icon::new(icon_named(name))
            .size(metrics::ICON_SIZE_MD)
            .color(color)
    })
}

fn send(on_event: &OnViewEvent, id: &str) -> impl Fn(&mut Window, &mut App) + 'static {
    let on_event = on_event.clone();
    let id = id.to_string();
    move |window, cx| on_event(ViewEvent::Click(id.clone()), window, cx)
}

/// One plugin action: a labelled button in its look, or an icon button.
fn action(
    a: &HeaderAction,
    theme: &Theme,
    l: &i18n::Localizer,
    on_event: &OnViewEvent,
) -> Stateful<Div> {
    let colors = *theme.colors();
    let key = SharedString::from(format!("ph-action-{}", a.id));
    let selector = key.clone();
    let label = SharedString::from(a.label.clone());
    let enabled = !a.disabled;
    // An icon-only action with no icon has nothing to show but its label.
    let icon_only = a.icon_only && a.icon.is_some();
    if icon_only && enabled {
        let icon = a.icon.as_deref().map_or(IconName::Plug, icon_named);
        return controls::icon_button(key, icon, label, &colors, send(on_event, &a.id))
            .debug_selector(move || selector.to_string());
    }
    let (kind, text) = match a.look {
        ButtonLook::Primary => (ButtonKind::Primary, colors.text_on_accent),
        _ => (ButtonKind::Secondary, colors.text),
    };
    let mut frame = controls::compact(controls::button_frame(key, kind, enabled, &colors))
        .debug_selector(move || selector.to_string())
        .gap(metrics::SPACE_3)
        // A labelled action gives way (its label truncates) before the
        // title does.
        .flex_shrink_1()
        .min_w_0()
        .aria_label(crate::a11y::disabled_label(label.clone(), !enabled, l));
    match a.look {
        ButtonLook::Danger => {
            let fill = theme.status().error;
            frame = frame
                .bg(if enabled {
                    fill
                } else {
                    controls::dimmed(fill)
                })
                .border_color(if enabled {
                    fill
                } else {
                    gpui::transparent_black()
                })
                .text_color(parla_tokens(theme).danger_text);
        }
        ButtonLook::Ghost => {
            let hover = colors.element_hover;
            frame = frame
                .bg(gpui::transparent_black())
                .border_color(gpui::transparent_black())
                .text_color(if enabled {
                    colors.text_muted
                } else {
                    controls::dimmed(colors.text_muted)
                })
                .when(enabled, |d| d.hover(move |d| d.bg(hover)));
        }
        _ => {}
    }
    let frame = frame
        .when_some(glyph(&a.icon, text), |d, i| d.child(i))
        .when(!icon_only, |d| {
            d.child(div().min_w_0().truncate().child(label))
        });
    if enabled {
        on_activate_app(frame, send(on_event, &a.id))
    } else {
        frame
    }
}

/// One row of the More menu.
fn menu_item(
    item: &MenuItem,
    theme: &Theme,
    l: &i18n::Localizer,
    on_event: &OnViewEvent,
    on_select: Callback,
) -> AnyElement {
    let colors = *theme.colors();
    let tokens = parla_tokens(theme);
    let enabled = !item.disabled;
    let text = if item.danger {
        theme.status().error
    } else {
        colors.text
    };
    let text = if enabled {
        text
    } else {
        controls::dimmed(text)
    };
    let label = SharedString::from(item.label.clone());
    let hover = colors.element_hover;
    let row = div()
        .id(SharedString::from(format!("ph-menu-{}", item.id)))
        .debug_selector({
            let selector = format!("ph-menu-{}", item.id);
            move || selector.clone()
        })
        .role(Role::MenuItem)
        .flex()
        .items_center()
        .gap(metrics::SPACE_4)
        .min_h(metrics::LAYOUT_MENU_ROW_LG)
        .px(metrics::SPACE_4)
        .py(metrics::SPACE_2)
        .rounded(metrics::RADIUS_SM)
        .text_size(metrics::FONT_SIZE_MD)
        .text_color(text)
        .aria_label(crate::a11y::disabled_label(label.clone(), !enabled, l))
        .when_some(glyph(&item.icon, text), |d, i| d.child(i))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(label))
                .when_some(item.note.clone().filter(|_| !enabled), |d, note| {
                    d.child(
                        div()
                            .text_size(metrics::FONT_SIZE_XS)
                            .text_color(tokens.text_subtle)
                            .child(SharedString::from(note)),
                    )
                }),
        );
    let row = if enabled {
        let pick = send(on_event, &item.id);
        let row = row
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(controls::focus_style(&colors))
            .hover(move |d| d.bg(hover))
            .on_key_down(|ev, window, cx| match ev.keystroke.key.as_str() {
                "down" => {
                    window.focus_next(cx);
                    cx.stop_propagation();
                }
                "up" => {
                    window.focus_prev(cx);
                    cx.stop_propagation();
                }
                _ => {}
            });
        on_activate_app(row, move |window, cx| {
            pick(window, cx);
            on_select(window, cx);
        })
    } else {
        row
    };
    div()
        .flex()
        .flex_col()
        .when(item.separator_before, |d| {
            d.child(
                div()
                    .my(metrics::SPACE_2)
                    .border_t_1()
                    .border_color(tokens.border_subtle),
            )
        })
        .child(row)
        .into_any_element()
}

/// Told when the More menu opens or closes (a web page behind it hides while
/// it is open).
pub type OnMenuOpen = Rc<dyn Fn(bool)>;

/// The More button and its menu.
fn more(
    tree: &Arc<ViewTree>,
    theme: &Theme,
    l: &Arc<i18n::Localizer>,
    on_event: &OnViewEvent,
    label: SharedString,
    open: bool,
    on_open: Option<OnMenuOpen>,
) -> Popover {
    let l = l.clone();
    let colors = *theme.colors();
    let tree = tree.clone();
    let theme = theme.clone();
    let on_event = on_event.clone();
    let mut popover = Popover::new("ph-more-popover");
    if let Some(on_open) = on_open {
        popover = popover.on_open_change(move |open, _, _| on_open(*open));
    }
    popover
        .default_open(open)
        .placement(Placement::Bottom)
        .align(gpui_base::Align::End)
        .offset(metrics::SPACE_2)
        .width(metrics::LAYOUT_POPOVER_SM)
        .max_height(metrics::LAYOUT_POPOVER_MAX_HEIGHT)
        // The popover toggles itself on a press on the trigger.
        .trigger(
            controls::icon_button("ph-more", IconName::MoreV, label, &colors, |_, _| {})
                .debug_selector(|| "ph-more".into()),
        )
        .content(move |state, window, cx| {
            let view = window.current_view();
            let popover = cx.entity();
            let close: Callback = Rc::new(move |window, cx| {
                popover.update(cx, |state, cx| state.dismiss(window, cx));
                cx.notify(view);
            });
            let _ = state;
            div()
                .debug_selector(|| "ph-menu".into())
                .flex()
                .flex_col()
                .children(
                    tree.header
                        .iter()
                        .flat_map(|h| h.menu.iter())
                        .map(|item| menu_item(item, &theme, &l, &on_event, close.clone())),
                )
        })
}

/// The buttons of the header between the host's Refresh and Pop out: the
/// plugin's actions in order, then the More menu when it has items.
pub fn actions(
    tree: &Arc<ViewTree>,
    theme: &Theme,
    l: &Arc<i18n::Localizer>,
    more_label: SharedString,
    on_event: &OnViewEvent,
    menu_open: bool,
    on_menu_open: Option<OnMenuOpen>,
) -> Vec<AnyElement> {
    let Some(spec) = tree.header.as_ref() else {
        return Vec::new();
    };
    let mut out: Vec<AnyElement> = spec
        .actions
        .iter()
        .map(|a| action(a, theme, l, on_event).into_any_element())
        .collect();
    if !spec.menu.is_empty() {
        out.push(
            more(
                tree,
                theme,
                l,
                on_event,
                more_label,
                menu_open,
                on_menu_open,
            )
            .into_any_element(),
        );
    }
    out
}
