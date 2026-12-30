//! The settings panel: language, theme and the notification choices the
//! `settings` crate models, over the shell. Changes apply at once and are kept
//! in this browser (see [`SettingsState`]). Escape and the Close button end it.
//!
//! Each choice is a radio group: only the selected item is a tab stop, and the
//! arrow keys move the selection and the focus.

use std::collections::HashMap;
use std::rc::Rc;

use components::controls::{ButtonKind, button, on_activate_app};
use components::dialog::{BodyScroll, Dialog, enter_activates};
use components::icon::IconName;
use components::settings_controls::{chip, segment_icon, segmented_group, settings_row, switch};
use gpui::{
    App, Context, Div, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Stateful, Styled as _, Window, div, prelude::*,
};
use settings::{DesktopNotifications, LocaleSetting, ThemeMode};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::notify::{NotifierHandle, Permission};
use crate::settings_state::SettingsState;
use crate::web_settings::theme_selected;

/// What the panel asks of the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SettingsPanelEvent {
    Close,
}

type Pick = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct SettingsPanel {
    /// The focus handle of each choice, by control id: kept across renders so
    /// the arrow keys can move the focus to the item they select.
    handles: HashMap<String, FocusHandle>,
    /// Where the keyboard focus starts: the selected language.
    first: FocusHandle,
    /// The scroll state of the dialog body.
    scroll: BodyScroll,
}

impl EventEmitter<SettingsPanelEvent> for SettingsPanel {}

impl SettingsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut handles = HashMap::new();
        let now = SettingsState::current(cx);
        let mut first = None;
        for id in language_ids() {
            let handle = cx.focus_handle().tab_stop(true);
            if selected_language(&now.locale) == id {
                first = Some(handle.clone());
            }
            handles.insert(id, handle);
        }
        // A stored language the app does not ship: start on "Follow the
        // browser", which is the group's tab stop then.
        let first = first.unwrap_or_else(|| handles["settings-language-system"].clone());
        Self {
            handles,
            first,
            scroll: BodyScroll::new(cx),
        }
    }

    /// Where the keyboard focus starts.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.first
    }

    /// The ids of the controls that show as chosen now.
    pub fn selected_ids(cx: &App) -> Vec<String> {
        let now = SettingsState::current(cx);
        let mut out = vec![
            selected_language(&now.locale),
            format!("settings-theme-mode-{}", mode_name(now.theme.mode)),
        ];
        for t in themes::ThemeRegistry::global(cx).list() {
            if theme_selected(now.theme.mode, &now.theme.light, &now.theme.dark, &t.name) {
                out.push(format!("settings-theme-{}", slug(&t.name)));
            }
        }
        out.push(format!(
            "settings-notify-{}",
            level_name(now.notifications.desktop)
        ));
        if now.notifications.show_preview {
            out.push("settings-notify-preview".into());
        }
        out
    }

    /// The id of the choice that has the keyboard focus, if one does.
    pub fn focused_id(&self, window: &Window) -> Option<String> {
        self.handles
            .iter()
            .find(|(_, h)| h.is_focused(window))
            .map(|(id, _)| id.clone())
    }

    fn handle(&mut self, id: &str, cx: &mut Context<Self>) -> FocusHandle {
        self.handles
            .entry(id.to_string())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }
}

fn language_ids() -> Vec<String> {
    let mut ids = vec!["settings-language-system".to_string()];
    ids.extend(
        i18n::LocaleSet::embedded()
            .locales
            .iter()
            .map(|l| format!("settings-language-{}", l.code)),
    );
    ids
}

fn selected_language(locale: &LocaleSetting) -> String {
    match locale {
        LocaleSetting::System => "settings-language-system".into(),
        LocaleSetting::Code(c) => format!("settings-language-{c}"),
    }
}

fn mode_name(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::System => "system",
        ThemeMode::Light => "light",
        ThemeMode::Dark => "dark",
    }
}

fn level_name(level: DesktopNotifications) -> &'static str {
    match level {
        DesktopNotifications::All => "all",
        DesktopNotifications::Mentions => "mentions",
        DesktopNotifications::None => "none",
    }
}

/// One item of a radio group, before it is wired.
struct Choice {
    handle: FocusHandle,
    selected: bool,
    pick: Pick,
}

/// Wires a radio item: its focus handle, the tab stop (only for `stop`), and
/// the click, Enter and Space that pick it.
fn item(el: Stateful<Div>, c: &Choice, stop: bool, scroll: &BodyScroll) -> Stateful<Div> {
    let pick = c.pick.clone();
    let el = scroll.track(el, &c.handle);
    // The tab stop lives on the (shared) handle, not on the element.
    let el = el
        .track_focus(&c.handle.clone().tab_stop(stop))
        .role(gpui::Role::RadioButton)
        .aria_selected(c.selected);
    let again = pick.clone();
    enter_activates(
        on_activate_app(el, move |w, cx| pick(w, cx)),
        move |w, cx| again(w, cx),
    )
}

/// The index that is the group's tab stop: the first selected, else the first.
fn stop_of(choices: &[Choice]) -> usize {
    choices.iter().position(|c| c.selected).unwrap_or(0)
}

/// Arrow keys on a radio group: Right and Down pick the next item, Left and
/// Up the previous (wrapping), and the focus goes with the selection.
fn roving(group: Stateful<Div>, choices: &[Choice], scroll: &BodyScroll) -> Stateful<Div> {
    let scroll = scroll.clone();
    let stops: Vec<(FocusHandle, Pick)> = choices
        .iter()
        .map(|c| (c.handle.clone(), c.pick.clone()))
        .collect();
    let current = stop_of(choices);
    group.on_key_down(
        move |ev: &gpui::KeyDownEvent, window: &mut Window, cx: &mut App| {
            let n = stops.len();
            let step = match ev.keystroke.key.as_str() {
                "right" | "down" => 1,
                "left" | "up" => n - 1,
                _ => return,
            };
            let at = stops
                .iter()
                .position(|(h, _)| h.is_focused(window))
                .unwrap_or(current);
            let (handle, pick) = &stops[(at + step) % n];
            pick(window, cx);
            window.focus(handle, cx);
            scroll.reveal_focused(window, cx);
            cx.stop_propagation();
        },
    )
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

impl Render for SettingsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let subtle = parla_tokens(&theme).text_subtle;
        let hairline = parla_tokens(&theme).border_subtle;
        let thumb = parla_tokens(&theme).switch_thumb;
        let accent_text = parla_tokens(&theme).accent_soft_text;
        let l = i18n::gpui::localizer(cx);
        let say = |text: i18n::LocalizedText| -> SharedString { l.text(&text).into_owned().into() };
        let scroll = self.scroll.clone();
        let on = SettingsPanel::selected_ids(cx);
        let is_on = |id: &str| on.iter().any(|s| s == id);

        let heading = |text: i18n::LocalizedText| {
            div()
                .id(SharedString::from(format!("{}-heading", text.id)))
                .role(gpui::Role::Heading)
                .text_size(metrics::font_size_md())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text)
                .child(say(text))
        };
        let help = |text: i18n::LocalizedText| {
            div()
                .text_size(metrics::font_size_xs())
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
                d.border_t(metrics::border_width_hairline())
                    .border_color(hairline)
                    .child(body)
            }
        };
        // A wrapping row of chips as a labelled radio group.
        let chips = |id: &'static str, label: SharedString| {
            div()
                .id(id)
                .role(gpui::Role::RadioGroup)
                .aria_label(label)
                .flex()
                .flex_wrap()
                .gap(metrics::SPACE_3)
        };
        let setter = |f: Rc<dyn Fn(&mut crate::web_settings::WebSettings)>| -> Pick {
            Rc::new(move |_, cx| {
                let f = f.clone();
                SettingsState::update(cx, move |s| f(s));
            })
        };

        // Language: follow the browser, then each language the app has.
        let mut choices = Vec::new();
        let mut labels = Vec::new();
        let locales = &i18n::LocaleSet::embedded().locales;
        let mut values = vec![LocaleSetting::System];
        labels.push(say(i18n::LocalizedText::new(
            "web",
            "settings-language-system",
        )));
        for info in locales {
            values.push(LocaleSetting::Code(info.code.to_string()));
            labels.push(info.name.clone().into());
        }
        for (value, ids) in values.into_iter().zip(language_ids()) {
            let handle = self.handle(&ids, cx);
            let v = value.clone();
            choices.push(Choice {
                handle,
                selected: is_on(&ids),
                pick: setter(Rc::new(move |s| s.locale = v.clone())),
            });
        }
        let stop = stop_of(&choices);
        let mut language_chips = Vec::new();
        for (i, ((c, label), id)) in choices.iter().zip(labels).zip(language_ids()).enumerate() {
            language_chips.push(item(
                chip(id, label, c.selected, &colors, accent_text),
                c,
                i == stop,
                &scroll,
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
                .child(roving(
                    chips(
                        "settings-language",
                        say(i18n::LocalizedText::new("web", "settings-language")),
                    )
                    .children(language_chips),
                    &choices,
                    &scroll,
                )),
        );

        // Theme: the mode (system, light, dark), then the themes. Picking a
        // theme fills the slot of its appearance and moves a fixed mode with
        // it, as on the desktop; the system mode stays.
        let modes = [
            (
                ThemeMode::System,
                IconName::Monitor,
                i18n::LocalizedText::new("web", "settings-theme-system"),
            ),
            (
                ThemeMode::Light,
                IconName::Sun,
                i18n::LocalizedText::new("web", "settings-theme-light"),
            ),
            (
                ThemeMode::Dark,
                IconName::Moon,
                i18n::LocalizedText::new("web", "settings-theme-dark"),
            ),
        ];
        let mut mode_choices = Vec::new();
        for (mode, _, _) in &modes {
            let mode = *mode;
            let id = format!("settings-theme-mode-{}", mode_name(mode));
            mode_choices.push(Choice {
                handle: self.handle(&id, cx),
                selected: is_on(&id),
                pick: setter(Rc::new(move |s| s.theme.mode = mode)),
            });
        }
        let stop = stop_of(&mode_choices);
        let mode_segments: Vec<_> = modes
            .into_iter()
            .zip(&mode_choices)
            .enumerate()
            .map(|(i, ((mode, icon, text), c))| {
                item(
                    segment_icon(
                        format!("settings-theme-mode-{}", mode_name(mode)),
                        icon,
                        say(text),
                        c.selected,
                        &colors,
                    ),
                    c,
                    i == stop,
                    &scroll,
                )
            })
            .collect();
        let mode_group = roving(
            segmented_group(
                "settings-theme-mode",
                say(i18n::LocalizedText::new("web", "settings-theme-mode-label")),
                mode_segments,
                &colors,
            )
            .self_start(),
            &mode_choices,
            &scroll,
        );

        // The themes. Following the system there are two radio groups, one per
        // appearance, each with its own selected theme; with a fixed mode, one
        // group of all of them.
        let mode_now = SettingsState::current(cx).theme.mode;
        let all_themes: Vec<(String, bool)> = themes::ThemeRegistry::global(cx)
            .list()
            .iter()
            .map(|t| {
                (
                    t.name.to_string(),
                    t.appearance == themes::Appearance::Light,
                )
            })
            .collect();
        let groups: Vec<(&'static str, i18n::LocalizedText, Option<bool>)> =
            if mode_now == ThemeMode::System {
                vec![
                    (
                        "settings-theme-list-light",
                        i18n::LocalizedText::new("web", "settings-theme-light-label"),
                        Some(true),
                    ),
                    (
                        "settings-theme-list-dark",
                        i18n::LocalizedText::new("web", "settings-theme-dark-label"),
                        Some(false),
                    ),
                ]
            } else {
                vec![(
                    "settings-theme-list",
                    i18n::LocalizedText::new("web", "settings-theme"),
                    None,
                )]
            };
        let mut theme_groups = Vec::new();
        for (group_id, label, only) in groups {
            let mut theme_choices = Vec::new();
            let mut theme_names = Vec::new();
            for (name, light) in all_themes
                .iter()
                .filter(|(_, l)| only.is_none_or(|o| o == *l))
            {
                let (name, light) = (name.clone(), *light);
                let id = format!("settings-theme-{}", slug(&name));
                let picked = name.clone();
                let handle = self.handle(&id, cx);
                theme_choices.push(Choice {
                    handle,
                    selected: is_on(&id),
                    pick: setter(Rc::new(move |s| {
                        let want = if light {
                            ThemeMode::Light
                        } else {
                            ThemeMode::Dark
                        };
                        if light {
                            s.theme.light = picked.clone();
                        } else {
                            s.theme.dark = picked.clone();
                        }
                        if s.theme.mode != ThemeMode::System && s.theme.mode != want {
                            s.theme.mode = want;
                        }
                    })),
                });
                theme_names.push((id, name));
            }
            let stop = stop_of(&theme_choices);
            let theme_chips: Vec<_> = theme_choices
                .iter()
                .zip(theme_names)
                .enumerate()
                .map(|(i, (c, (id, name)))| {
                    item(
                        chip(id, name, c.selected, &colors, accent_text),
                        c,
                        i == stop,
                        &scroll,
                    )
                })
                .collect();
            theme_groups.push(roving(
                chips(group_id, say(label))
                    .debug_selector(move || group_id.to_string())
                    .children(theme_chips),
                &theme_choices,
                &scroll,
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
                .child(mode_group)
                .children(theme_groups),
        );

        // Notifications: the level, the preview, and the browser's permission.
        let levels = [
            (
                DesktopNotifications::All,
                "settings-notify-all",
                i18n::LocalizedText::new("web", "settings-notify-all"),
            ),
            (
                DesktopNotifications::Mentions,
                "settings-notify-mentions",
                i18n::LocalizedText::new("web", "settings-notify-mentions"),
            ),
            (
                DesktopNotifications::None,
                "settings-notify-none",
                i18n::LocalizedText::new("web", "settings-notify-none"),
            ),
        ];
        let level_choices: Vec<_> = levels
            .iter()
            .map(|(level, id, _)| {
                let level = *level;
                Choice {
                    handle: self.handle(id, cx),
                    selected: is_on(id),
                    pick: setter(Rc::new(move |s| s.notifications.desktop = level)),
                }
            })
            .collect();
        let stop = stop_of(&level_choices);
        let level_chips: Vec<_> = levels
            .iter()
            .zip(&level_choices)
            .enumerate()
            .map(|(i, ((_, id, text), c))| {
                item(
                    chip(*id, say(text.clone()), c.selected, &colors, accent_text),
                    c,
                    i == stop,
                    &scroll,
                )
            })
            .collect();
        let preview_on = is_on("settings-notify-preview");
        let toggle = |_: &mut Window, cx: &mut App| {
            SettingsState::update(cx, |s| {
                s.notifications.show_preview = !s.notifications.show_preview
            })
        };
        let preview_handle = self.handle("settings-notify-preview", cx);
        let preview = on_activate_app(
            scroll
                .track(
                    switch("settings-notify-preview", preview_on, &colors, thumb)
                        .track_focus(&preview_handle),
                    &preview_handle,
                )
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
            toggle,
        );
        let preview = enter_activates(preview, toggle);
        // The permission: asked only here, from a click; the state is read from
        // the page each render (no watching).
        let permission = crate::notify::permission(cx).unwrap_or(Permission::Unsupported);
        let state = match permission {
            Permission::Default => i18n::LocalizedText::new("web", "settings-notify-state-default"),
            Permission::Granted => i18n::LocalizedText::new("web", "settings-notify-state-granted"),
            Permission::Denied => i18n::LocalizedText::new("web", "settings-notify-state-denied"),
            Permission::Unsupported => {
                i18n::LocalizedText::new("web", "settings-notify-state-unsupported")
            }
        };
        // Off: nothing is delivered, so the permission has nothing to say yet.
        let off = is_on("settings-notify-none");
        let allow_handle = self.handle("settings-notify-allow", cx);
        let allow = (permission == Permission::Default && !off).then(|| {
            let this = cx.entity();
            let back = preview_handle.clone();
            let el = scroll
                .track(
                    button(
                        "settings-notify-allow",
                        say(i18n::LocalizedText::new("web", "settings-notify-allow")),
                        ButtonKind::Secondary,
                        true,
                        &colors,
                    )
                    .debug_selector(|| "settings-notify-allow".to_string()),
                    &allow_handle,
                )
                .track_focus(&allow_handle);
            let ask = Rc::new(move |window: &mut Window, cx: &mut App| {
                let Some(n) = cx.try_global::<NotifierHandle>().map(|n| n.0.clone()) else {
                    return;
                };
                // Called inside the click: the browser only asks then.
                let answer = n.request_permission();
                let back = back.clone();
                let this = this.clone();
                // The button goes once answered: the focus moves to a
                // control that stays.
                window
                    .spawn(cx, async move |cx| {
                        answer.await;
                        cx.update(|window, cx| {
                            window.focus(&back, cx);
                            this.update(cx, |_, cx| cx.notify());
                        })
                        .ok();
                    })
                    .detach();
            });
            let again = ask.clone();
            // Enter reaches the dialog's confirm action first, as on the switch.
            enter_activates(
                on_activate_app(el, move |w, cx| ask(w, cx)),
                move |w, cx| again(w, cx),
            )
        });
        let denied = permission == Permission::Denied;
        let state_text = say(state);
        let state_line = div()
            .id("settings-notify-state")
            .debug_selector(|| "settings-notify-state".to_string())
            .role(gpui::Role::Status)
            .aria_label(state_text.clone())
            .flex()
            .items_start()
            .gap(metrics::SPACE_2)
            .text_size(metrics::font_size_xs())
            .text_color(if denied {
                parla_tokens(&theme).warning_text
            } else {
                subtle
            })
            // Not colour alone: a blocked browser also gets a mark.
            .when(denied, |d| {
                d.child(
                    components::icon::Icon::new(IconName::Alert)
                        .size(metrics::ICON_SIZE_SM)
                        .color(parla_tokens(&theme).warning_text),
                )
            })
            .child(state_text);
        let permission_block = (!off).then(|| {
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(metrics::SPACE_3)
                .child(state_line)
                .children(allow)
        });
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
                .child(roving(
                    chips(
                        "settings-notify",
                        say(i18n::LocalizedText::new("web", "settings-notifications")),
                    )
                    .children(level_chips),
                    &level_choices,
                    &scroll,
                ))
                .child(settings_row(
                    say(i18n::LocalizedText::new("web", "settings-notify-preview")),
                    None,
                    preview,
                    &colors,
                    subtle,
                ))
                .children(permission_block),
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
            .scroll(&scroll)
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
