//! The settings panel: language, theme and the notification choices the
//! `settings` crate models, over the shell. Changes apply at once and are kept
//! in this browser (see [`SettingsState`]). Escape and the Close button end it.

use components::controls::{ButtonKind, button, on_activate_app};
use components::dialog::Dialog;
use components::settings_controls::{chip, segment, segmented_group, settings_row, switch};
use gpui::{
    Context, Div, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Stateful, Styled as _, Window, div, prelude::*,
};
use settings::{DesktopNotifications, LocaleSetting, ThemeMode};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::settings_state::SettingsState;

/// What the panel asks of the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsPanelEvent {
    Close,
}

pub struct SettingsPanel {
    /// The first control: where the keyboard focus starts, so Escape and Tab
    /// work from the moment the panel is open.
    first: FocusHandle,
}

impl EventEmitter<SettingsPanelEvent> for SettingsPanel {}

impl SettingsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            first: cx.focus_handle().tab_stop(true),
        }
    }

    /// Where the keyboard focus starts.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.first
    }
}

/// `Parla High Contrast Dark` -> `parla-high-contrast-dark`, the control's id.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_owned()
}

/// A control that acts on a click and on Enter or Space.
fn act(el: Stateful<Div>, f: impl Fn(&mut Window, &mut gpui::App) + 'static) -> Stateful<Div> {
    on_activate_app(el, f)
}

impl Render for SettingsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let subtle = parla_tokens(&theme).text_subtle;
        let hairline = parla_tokens(&theme).border_subtle;
        let thumb = parla_tokens(&theme).switch_thumb;
        let l = i18n::gpui::localizer(cx);
        let say = |text: i18n::LocalizedText| -> SharedString { l.text(&text).into_owned().into() };
        let now = SettingsState::current(cx);

        let heading = |text: i18n::LocalizedText| {
            div()
                .text_size(metrics::FONT_SIZE_MD)
                .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                .text_color(colors.text)
                .child(say(text))
        };
        let help = |text: i18n::LocalizedText| {
            div()
                .text_size(metrics::FONT_SIZE_XS)
                .text_color(subtle)
                .child(say(text))
        };
        let section = |first: bool, body: Div| {
            let d = div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .py(metrics::SPACE_6);
            if first {
                d.child(body)
            } else {
                d.border_t_1().border_color(hairline).child(body)
            }
        };

        // Language: follow the browser, then each language the app has.
        let pick_locale = |value: LocaleSetting| {
            move |_: &mut Window, cx: &mut gpui::App| {
                let value = value.clone();
                SettingsState::update(cx, move |s| s.locale = value);
            }
        };
        let mut languages = vec![act(
            segment(
                "settings-language-system",
                say(i18n::LocalizedText::new("web", "settings-language-system")),
                now.locale == LocaleSetting::System,
                &colors,
            )
            .track_focus(&self.first),
            pick_locale(LocaleSetting::System),
        )];
        for info in &i18n::LocaleSet::embedded().locales {
            let code = info.code.to_string();
            let choice = LocaleSetting::Code(code.clone());
            languages.push(act(
                segment(
                    format!("settings-language-{code}"),
                    info.name.clone(),
                    now.locale == choice,
                    &colors,
                ),
                pick_locale(choice),
            ));
        }
        let language = section(
            true,
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .child(heading(i18n::LocalizedText::new(
                    "web",
                    "settings-language",
                )))
                .child(help(i18n::LocalizedText::new(
                    "web",
                    "settings-language-help",
                )))
                .child(
                    segmented_group(
                        "settings-language",
                        say(i18n::LocalizedText::new("web", "settings-language")),
                        languages,
                        &colors,
                    )
                    .self_start()
                    .flex_wrap(),
                ),
        );

        // Theme: follow the system, or one of the registered themes.
        let following = now.theme.mode == ThemeMode::System;
        let mut themes_row = vec![act(
            chip(
                "settings-theme-system",
                say(i18n::LocalizedText::new("web", "settings-theme-system")),
                following,
                &colors,
                parla_tokens(&theme).accent_soft_text,
            )
            .role(gpui::Role::RadioButton)
            .aria_selected(following),
            |_, cx| SettingsState::update(cx, |s| s.theme.mode = ThemeMode::System),
        )];
        for t in themes::ThemeRegistry::global(cx).list() {
            let name = t.name.to_string();
            let light = t.appearance == themes::Appearance::Light;
            let on = !following && theme.name == t.name;
            let picked = name.clone();
            themes_row.push(act(
                chip(
                    format!("settings-theme-{}", slug(&name)),
                    name,
                    on,
                    &colors,
                    parla_tokens(&theme).accent_soft_text,
                )
                .role(gpui::Role::RadioButton)
                .aria_selected(on),
                move |_, cx| {
                    let picked = picked.clone();
                    SettingsState::update(cx, move |s| {
                        if light {
                            s.theme.light = picked;
                            s.theme.mode = ThemeMode::Light;
                        } else {
                            s.theme.dark = picked;
                            s.theme.mode = ThemeMode::Dark;
                        }
                    });
                },
            ));
        }
        let theme_section = section(
            false,
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .child(heading(i18n::LocalizedText::new("web", "settings-theme")))
                .child(help(i18n::LocalizedText::new("web", "settings-theme-help")))
                .child(
                    div()
                        .id("settings-theme")
                        .role(gpui::Role::RadioGroup)
                        .aria_label(say(i18n::LocalizedText::new("web", "settings-theme")))
                        .flex()
                        .flex_wrap()
                        .gap(metrics::SPACE_3)
                        .children(themes_row),
                ),
        );

        // Notifications: what the settings model has; nothing is delivered yet.
        let level = |id: &'static str, text: i18n::LocalizedText, value: DesktopNotifications| {
            act(
                segment(id, say(text), now.notifications.desktop == value, &colors),
                move |_, cx| SettingsState::update(cx, |s| s.notifications.desktop = value),
            )
        };
        let preview_on = now.notifications.show_preview;
        let preview = act(
            switch("settings-notify-preview", preview_on, &colors, thumb)
                .role(gpui::Role::Switch)
                .aria_label(say(i18n::LocalizedText::new(
                    "web",
                    "settings-notify-preview",
                )))
                .aria_toggled(if preview_on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                }),
            |_, cx| {
                SettingsState::update(cx, |s| {
                    s.notifications.show_preview = !s.notifications.show_preview
                })
            },
        );
        let notifications = section(
            false,
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .child(heading(i18n::LocalizedText::new(
                    "web",
                    "settings-notifications",
                )))
                .child(help(i18n::LocalizedText::new(
                    "web",
                    "settings-notifications-help",
                )))
                .child(
                    segmented_group(
                        "settings-notify",
                        say(i18n::LocalizedText::new("web", "settings-notifications")),
                        [
                            level(
                                "settings-notify-all",
                                i18n::LocalizedText::new("web", "settings-notify-all"),
                                DesktopNotifications::All,
                            ),
                            level(
                                "settings-notify-mentions",
                                i18n::LocalizedText::new("web", "settings-notify-mentions"),
                                DesktopNotifications::Mentions,
                            ),
                            level(
                                "settings-notify-none",
                                i18n::LocalizedText::new("web", "settings-notify-none"),
                                DesktopNotifications::None,
                            ),
                        ],
                        &colors,
                    )
                    .self_start()
                    .flex_wrap(),
                )
                .child(settings_row(
                    say(i18n::LocalizedText::new("web", "settings-notify-preview")),
                    Some(say(i18n::LocalizedText::new(
                        "web",
                        "settings-notify-preview-help",
                    ))),
                    preview,
                    &colors,
                    subtle,
                )),
        );

        let this = cx.entity();
        let close = button(
            "settings-close",
            say(i18n::LocalizedText::new("web", "settings-close")),
            ButtonKind::Primary,
            true,
            &colors,
        )
        .debug_selector(|| "settings-close".to_string());
        let close = on_activate_app(close, move |_, cx| {
            this.update(cx, |_, cx| cx.emit(SettingsPanelEvent::Close))
        });
        let on_close = cx.entity();
        Dialog::new(cx)
            .open(true)
            .title(say(i18n::LocalizedText::new("web", "settings")))
            .description(say(i18n::LocalizedText::new("web", "settings-kept-here")))
            .width(metrics::LAYOUT_DIALOG_LG)
            .body(
                div()
                    .id("settings-panel")
                    .debug_selector(|| "settings-panel".to_string())
                    .flex()
                    .flex_col()
                    .child(language)
                    .child(theme_section)
                    .child(notifications),
            )
            .footer(div().flex().justify_end().child(close))
            .on_close(move |_, cx| on_close.update(cx, |_, cx| cx.emit(SettingsPanelEvent::Close)))
    }
}
