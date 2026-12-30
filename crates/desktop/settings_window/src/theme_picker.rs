//! The theme cards of the Appearance page: one scrolling row of the light
//! themes and one of the dark themes, each with its own pick.

use std::collections::HashMap;

use components::a11y::Named as _;
use components::controls::{ButtonKind, small_button_with_icon};
use components::icon::IconName;
use components::settings_controls::{ThemePreview, theme_card};
use gpui::{FocusHandle, ScrollHandle, SharedString, Window, div, prelude::*};
use settings::{DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME};
use themes::{ActiveTheme as _, Appearance, Theme, ThemeKind, ThemeRegistry, metrics};

use super::{SettingsView, slug};

/// What a row remembers between renders.
#[derive(Default)]
pub(super) struct ThemeRow {
    scroll: ScrollHandle,
    focus: HashMap<String, FocusHandle>,
    /// The card that had the focus at the last render.
    focused: Option<usize>,
    /// The picked theme at the last render.
    shown: Option<String>,
}

/// The groups of a row, in order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Default,
    BuiltIn,
    Yours,
}

fn group(theme: &Theme) -> Group {
    if matches!(
        theme.name.as_ref(),
        DEFAULT_LIGHT_THEME | DEFAULT_DARK_THEME
    ) {
        Group::Default
    } else if theme.kind() == ThemeKind::User {
        Group::Yours
    } else {
        Group::BuiltIn
    }
}

fn preview(theme: &Theme) -> ThemePreview {
    let colors = theme.colors();
    let status = theme.status();
    let tokens = themes::parla_tokens(theme);
    ThemePreview {
        background: colors.background,
        sidebar: tokens.sidebar_background,
        sidebar_text: tokens.sidebar_text,
        text: colors.text,
        accent: colors.element_background,
        swatches: [
            colors.text_accent,
            tokens.signal,
            status.success,
            status.warning,
            status.error,
            status.info,
        ],
    }
}

impl SettingsView {
    /// The section of the themes that look `side`: its title, whether it is
    /// the one in use, "New" and the row of cards.
    pub(super) fn theme_section(
        &mut self,
        side: Appearance,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let subtle = themes::parla_tokens(cx.theme()).text_subtle;
        let chosen = self.settings(cx).theme;
        // Mark what renders: under "Increase contrast" that is the high
        // contrast theme unless the user chose one.
        let (light_name, dark_name) = themes::rendered_names(cx, &chosen);
        let dark = side == Appearance::Dark;
        let selected_name = if dark { dark_name } else { light_name };
        let active = themes::dark_in_use(cx, chosen.mode) == dark;
        let key = if dark { "dark" } else { "light" };
        let (title, new_label) = if dark {
            (
                t!(l, "settings-theme-dark-section").into_owned(),
                t!(l, "settings-theme-new-dark").into_owned(),
            )
        } else {
            (
                t!(l, "settings-theme-light-section").into_owned(),
                t!(l, "settings-theme-new-light").into_owned(),
            )
        };

        let mut list: Vec<_> = ThemeRegistry::global(cx)
            .list()
            .into_iter()
            // And the pick itself, so a theme chosen for the other side
            // (by hand in settings.json) is still marked.
            .filter(|t| themes::picker_appearance(t) == side || t.name.as_ref() == selected_name)
            .collect();
        list.sort_by_key(|t| group(t));
        let names: Vec<String> = list.iter().map(|t| t.name.to_string()).collect();

        let row = &mut self.theme_rows[usize::from(dark)];
        let handles: Vec<FocusHandle> = names
            .iter()
            .map(|n| {
                row.focus
                    .entry(n.clone())
                    .or_insert_with(|| cx.focus_handle().tab_stop(true))
                    .clone()
            })
            .collect();
        // A new pick (and the first render) comes into view.
        if row.shown.as_ref() != Some(&selected_name)
            && let Some(i) = names.iter().position(|n| *n == selected_name)
        {
            row.shown = Some(selected_name.clone());
            row.scroll.scroll_to_item(i);
        }
        // A card that takes the focus from the keyboard comes into view; a
        // pointer scroll is left where the user put it.
        let focused = handles.iter().position(|h| h.is_focused(window));
        if focused != row.focused {
            row.focused = focused;
            if let Some(i) = focused.filter(|_| window.last_input_was_keyboard()) {
                row.scroll.scroll_to_item(i);
            }
        }
        let scroll = row.scroll.clone();

        let row_id = format!("settings-theme-row-{key}");
        let mut cards = div()
            .id(SharedString::from(row_id.clone()))
            .debug_selector(move || row_id)
            .flex()
            .items_start()
            .gap(metrics::SPACE_3)
            .w_full()
            .min_w_0()
            .p(metrics::SPACE_3)
            .rounded(metrics::radius_lg())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&scroll)
            .when(self.a11y, |el| {
                let label = SharedString::from(title.clone());
                el.role(gpui::Role::RadioGroup).aria_label(label)
            });
        let mut last = None;
        for (i, theme) in list.iter().enumerate() {
            let name = names[i].clone();
            let selected = name == selected_name;
            let g = group(theme);
            let heading = (last != Some(g)).then(|| match g {
                Group::Default => t!(l, "settings-theme-group-default").into_owned(),
                Group::BuiltIn => t!(l, "settings-theme-kind-built-in").into_owned(),
                Group::Yours => t!(l, "settings-theme-kind-yours").into_owned(),
            });
            last = Some(g);
            let around = handles.clone();
            let card = theme_card(
                format!("settings-theme-{}", slug(&name)),
                name.clone(),
                selected,
                preview(theme),
                &colors,
            )
            .track_focus(&handles[i])
            .a11y_radio(self.a11y, || name.clone(), selected)
            .on_key_down(move |ev: &gpui::KeyDownEvent, window, cx| {
                let next = match ev.keystroke.key.as_str() {
                    "left" => i.checked_sub(1),
                    "right" => Some(i + 1),
                    _ => return,
                };
                if ev.keystroke.modifiers.modified() {
                    return;
                }
                if let Some(h) = next.and_then(|n| around.get(n)) {
                    window.focus(h, cx);
                }
                cx.stop_propagation();
            });
            let card = self.wire(card, cx, move |v, _, cx| v.pick_theme(&name, !dark, cx));
            cards = cards.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(metrics::SPACE_2)
                    .child(
                        div()
                            .px(metrics::SPACE_2)
                            .text_size(metrics::font_size_xs())
                            .text_color(subtle)
                            .child(heading.unwrap_or_else(|| "\u{a0}".to_string())),
                    )
                    .child(card),
            );
        }

        let new_id = SharedString::from(format!("settings-theme-new-{key}"));
        let new = small_button_with_icon(
            new_id.clone(),
            IconName::Plus,
            t!(l, "settings-theme-new").into_owned(),
            ButtonKind::Secondary,
            &colors,
        )
        .debug_selector(move || new_id.to_string())
        .when(self.a11y, |el| el.a11y_button(true, || new_label));
        let new = self.wire(new, cx, move |v, _, cx| v.new_theme(side, cx));

        let section_id = format!("settings-theme-section-{key}");
        let active_id = format!("settings-theme-active-{key}");
        div()
            .debug_selector(move || section_id)
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(metrics::SPACE_3)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .child(
                        div()
                            .font_weight(metrics::font_weight_semibold())
                            .text_color(colors.text)
                            .child(title),
                    )
                    .when(active, |d| {
                        d.child(
                            div()
                                .debug_selector(move || active_id)
                                .text_color(subtle)
                                .child(t!(l, "settings-theme-active").into_owned()),
                        )
                    })
                    .child(div().flex_1())
                    .child(new),
            )
            .child(cards)
    }
}
