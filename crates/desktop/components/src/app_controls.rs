//! An app's live controls in a message: a button, a select or overflow menu
//! and a date picker. A press or a choice goes to the host as a
//! [`ControlPress`]; a control without an action, or a provider without
//! interactive controls, is drawn disabled by the rich text renderer instead.

use std::rc::Rc;
use std::sync::Arc;

use domain::{Control, ControlInput, ControlKind, ControlStyle, ImageRef, Inline, MessageId};
use gpui::{
    AnyElement, App, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_base::{Align, Placement};
use themes::{ActiveTheme as _, metrics};

use crate::controls::{focus_style, on_activate_app, ring};
use crate::icon::{Icon, IconName};
use crate::popover::Popover;
use crate::rich_text::{
    ControlAction, ControlPress, OnControl, OpenUrl, RichColors, open_link_external,
};
use crate::settings_controls::select_row;
use crate::text_selection::TextSelection;

/// The element id of one part of the control numbered `uid` (taken from the
/// rich text's element counter, so two actions blocks of a message differ).
fn id(uid: usize, part: &'static str) -> gpui::ElementId {
    gpui::ElementId::NamedInteger(part.into(), uid as u64)
}

/// A day as a small number (year, month, day), for a picker's element id.
fn day_code(d: jiff::civil::Date) -> u64 {
    d.year() as u64 * 512 + d.month() as u64 * 32 + d.day() as u64
}

/// The custom emoji of a control that have a picture, by name.
pub(crate) type Pictures = Vec<(Arc<str>, ImageRef)>;

fn names(pictures: &Pictures) -> Vec<Arc<str>> {
    pictures.iter().map(|(n, _)| n.clone()).collect()
}

/// `label` with each custom emoji of `pictures` as its picture, unless it is
/// one of the `literal` texts.
pub(crate) fn label_element(label: &str, pictures: &Pictures, literal: &[Arc<str>]) -> AnyElement {
    let inlines = (!pictures.is_empty())
        .then(|| domain::custom_emoji_inlines(label, &names(pictures), literal))
        .flatten();
    let Some(inlines) = inlines else {
        return SharedString::from(label.to_string()).into_any_element();
    };
    div()
        .flex()
        .items_center()
        .children(inlines.into_iter().filter_map(|i| match i {
            Inline::Text { text, .. } => Some(text.to_string().into_any_element()),
            Inline::Emoji(e) => {
                let (name, image) = pictures.iter().find(|(n, _)| *n == e.shortcode)?;
                let selector = name.clone();
                Some(
                    div()
                        .debug_selector(move || format!("app-control-emoji-{selector}"))
                        .child(media::emoji_hook(image, name))
                        .into_any_element(),
                )
            }
            _ => None,
        }))
        .into_any_element()
}

/// `label` as a screen reader says it: a pictured emoji by its name, unless it
/// is one of the `literal` texts.
pub(crate) fn spoken(label: &str, pictures: &Pictures, literal: &[Arc<str>]) -> SharedString {
    crate::app_form::readable(label.to_string(), &names(pictures), literal).into()
}

/// The fill, border and text of a control drawn in `style`, live or not.
pub(crate) fn frame_colors(style: ControlStyle, c: &RichColors) -> (Hsla, Hsla, Hsla) {
    match style {
        ControlStyle::Primary => (c.accent, c.accent, c.on_accent),
        ControlStyle::Danger => (c.danger, c.danger, c.on_danger),
        ControlStyle::Default => (c.raised, c.border, c.text),
    }
}

#[derive(IntoElement)]
pub(crate) struct AppControl {
    pub index: usize,
    /// Unique among the rich text's elements (its `next_id` counter).
    pub uid: usize,
    pub control: Control,
    pub pictures: Pictures,
    pub message: MessageId,
    pub on_control: OnControl,
    /// Opens a link button's address.
    pub on_open_url: Option<OpenUrl>,
    pub colors: RichColors,
    /// The selection of the text around it: a drag that ends on a button does
    /// not press it.
    pub selection: Option<TextSelection>,
}

impl AppControl {
    fn press(&self, input: ControlInput) -> impl Fn(&mut Window, &mut App) + 'static {
        let on = self.on_control.clone();
        let (link, open) = (self.control.url.clone(), self.on_open_url.clone());
        let action = match &link {
            Some(url) => Some(ControlAction::Open(url.clone(), open.clone())),
            None => self
                .control
                .action
                .clone()
                .map(|control| ControlAction::Send { control, input }),
        };
        let press = action.map(|action| ControlPress {
            message: self.message.clone(),
            action,
            confirm: self.control.confirm.clone(),
            danger: self.danger(),
        });
        let selection = self.selection.clone();
        move |window, cx| {
            if crate::text_selection::ends_drag(selection.as_ref()) {
                return;
            }
            if let Some(url) = &link
                && press.as_ref().is_some_and(|p| p.confirm.is_none())
            {
                open_link_external(url, &open, window, cx);
                return;
            }
            if let Some(p) = press.clone() {
                on(p, window, cx);
            }
        }
    }

    /// Whether the question's OK is drawn as destructive.
    fn danger(&self) -> bool {
        self.control.style == ControlStyle::Danger
            || self.control.confirm.as_ref().is_some_and(|q| q.danger)
    }

    /// The control's frame in the colours of its style.
    fn frame<E: gpui::Styled>(&self, el: E) -> E {
        let (fill, border, text) = frame_colors(self.control.style, &self.colors);
        el.flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(metrics::SPACE_3)
            .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
            .h(metrics::ruled_rows(
                metrics::LAYOUT_TITLEBAR_BUTTON,
                &[metrics::font_size_xs()],
                2,
            ))
            .px(metrics::SPACE_5)
            .rounded(metrics::radius_sm())
            .border_1()
            .border_color(border)
            .bg(fill)
            .text_color(text)
            .text_size(metrics::font_size_xs())
            .font_weight(metrics::font_weight_medium())
    }

    fn selected_label(&self) -> SharedString {
        let c = &self.control;
        c.initial
            .as_ref()
            .and_then(|v| c.options.iter().find(|o| &o.value == v))
            .map_or_else(|| c.label.to_string(), |o| o.label.to_string())
            .into()
    }
}

impl RenderOnce for AppControl {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let i = self.index;
        let l = i18n::gpui::localizer(cx);
        match self.control.kind {
            ControlKind::Select | ControlKind::Overflow | ControlKind::DatePicker => {
                let overflow = self.control.kind == ControlKind::Overflow;
                let label: SharedString = match self.control.kind {
                    ControlKind::Select => self.selected_label(),
                    ControlKind::DatePicker => self
                        .control
                        .initial
                        .as_ref()
                        .map_or_else(
                            || self.control.label.to_string(),
                            |d| crate::datetime_picker::date_text(d, &l),
                        )
                        .into(),
                    _ if overflow && self.control.label.is_empty() => {
                        t!(l, "app-control-more").into_owned().into()
                    }
                    _ => self.control.label.clone().into(),
                };
                let focus = window
                    .use_keyed_state(id(self.uid, "app-control-focus"), cx, |_, cx| {
                        cx.focus_handle().tab_stop(true)
                    })
                    .read(cx)
                    .clone();
                let focused = focus.is_focused(window);
                let trigger = self
                    .frame(div().id(id(self.uid, "app-control-trigger")))
                    .debug_selector(move || format!("app-control-{i}"))
                    .role(Role::Button)
                    .aria_label(spoken(&label, &self.pictures, &self.control.literal_texts))
                    .cursor_pointer()
                    .when(focused, |d| {
                        d.border_color(gpui::transparent_black())
                            .shadow(ring(&colors))
                    })
                    .when(overflow, |d| {
                        d.tooltip(crate::reactions::tooltip_shared(spoken(
                            &label,
                            &self.pictures,
                            &self.control.literal_texts,
                        )))
                    })
                    .when(!overflow, |d| {
                        d.child(label_element(
                            &label,
                            &self.pictures,
                            &self.control.literal_texts,
                        ))
                    })
                    .child(
                        Icon::new(match self.control.kind {
                            ControlKind::DatePicker => IconName::Calendar,
                            _ if overflow => IconName::MoreV,
                            _ => IconName::ChevDown,
                        })
                        .size(metrics::ICON_SIZE_SM)
                        .color(self.colors.muted),
                    );
                let popover = Popover::new(id(self.uid, "app-control-popover"))
                    .placement(Placement::Bottom)
                    .align(Align::Start)
                    .offset(metrics::SPACE_2)
                    .trigger_focus(focus)
                    .trigger(trigger);
                if self.control.kind == ControlKind::DatePicker {
                    let today = crate::now(cx)
                        .to_zoned_datetime(jiff::tz::TimeZone::system())
                        .date();
                    let selected = self
                        .control
                        .initial
                        .as_deref()
                        .and_then(crate::datetime_picker::parse_date);
                    let on = self.on_control.clone();
                    let (uid, message, action) =
                        (self.uid, self.message.clone(), self.control.action.clone());
                    let (confirm, danger) = (self.control.confirm.clone(), self.danger());
                    popover
                        .width(metrics::LAYOUT_POPOVER_SEND_LATER)
                        .content(move |state, window, cx| {
                            let _ = state;
                            let popover = cx.entity();
                            let view = window.current_view();
                            let (on, message, action) =
                                (on.clone(), message.clone(), action.clone());
                            let confirm = confirm.clone();
                            let pick: crate::month_picker::OnPick =
                                Rc::new(move |date, window, cx| {
                                    if let Some(control) = action.clone() {
                                        on(
                                            ControlPress {
                                                message: message.clone(),
                                                action: ControlAction::Send {
                                                    control,
                                                    input: ControlInput::Date(
                                                        date.to_string().into(),
                                                    ),
                                                },
                                                confirm: confirm.clone(),
                                                danger,
                                            },
                                            window,
                                            cx,
                                        );
                                    }
                                    popover.update(cx, |s, cx| s.dismiss(window, cx));
                                    cx.notify(view);
                                });
                            // A new value (the app updated the message) starts a
                            // fresh picker on its month.
                            let key = gpui::ElementId::NamedInteger(
                                "app-control-picker".into(),
                                (uid as u64)
                                    .wrapping_shl(23)
                                    .wrapping_add(selected.map_or(0, day_code)),
                            );
                            let picker = window.use_keyed_state(key, cx, |_, cx| {
                                gpui::AppContext::new(cx, |_| {
                                    crate::month_picker::MonthPicker::new(
                                        "app-date",
                                        selected,
                                        today,
                                        pick.clone(),
                                    )
                                })
                            });
                            picker.read(cx).clone()
                        })
                        .into_any_element()
                } else {
                    let options = self.control.options.clone();
                    let initial = self.control.initial.clone();
                    let pictures = self.pictures.clone();
                    let literal = self.control.literal_texts.clone();
                    let on = self.on_control.clone();
                    let (message, action) = (self.message.clone(), self.control.action.clone());
                    let (confirm, danger) = (self.control.confirm.clone(), self.danger());
                    let headings = self.control.headings.clone();
                    popover
                        .width(metrics::LAYOUT_POPOVER_SM)
                        .max_height(metrics::LAYOUT_POPOVER_MAX_HEIGHT)
                        .content(move |state, window, cx| {
                            let _ = state;
                            let theme = cx.theme().clone();
                            let colors = *theme.colors();
                            let popover = cx.entity();
                            let view = window.current_view();
                            div()
                                .flex()
                                .flex_col()
                                .children(options.iter().enumerate().flat_map(|(k, o)| {
                                    let heading =
                                        headings.iter().find(|(at, _)| *at == k).map(|(_, h)| {
                                            div()
                                                .flex_none()
                                                .px(metrics::SPACE_3)
                                                .py(metrics::SPACE_2)
                                                .text_size(metrics::font_size_xs())
                                                .font_weight(metrics::font_weight_semibold())
                                                .text_color(colors.text_muted)
                                                .child(label_element(h, &pictures, &literal))
                                                .into_any_element()
                                        });
                                    let selected = initial.as_ref() == Some(&o.value);
                                    let row = select_row(
                                        SharedString::from(format!("app-control-option-{k}")),
                                        label_element(&o.label, &pictures, &literal),
                                        selected,
                                        &colors,
                                    )
                                    .role(Role::MenuItem)
                                    .aria_label(spoken(&o.label, &pictures, &literal));
                                    let (on, message, action, option, popover) = (
                                        on.clone(),
                                        message.clone(),
                                        action.clone(),
                                        o.clone(),
                                        popover.clone(),
                                    );
                                    let confirm = confirm.clone();
                                    let row = on_activate_app(row, move |window, cx| {
                                        if let Some(control) = action.clone() {
                                            on(
                                                ControlPress {
                                                    message: message.clone(),
                                                    action: ControlAction::Send {
                                                        control,
                                                        input: ControlInput::Option(option.clone()),
                                                    },
                                                    confirm: confirm.clone(),
                                                    danger,
                                                },
                                                window,
                                                cx,
                                            );
                                        }
                                        popover.update(cx, |s, cx| s.dismiss(window, cx));
                                        cx.notify(view);
                                    });
                                    heading.into_iter().chain([row.into_any_element()])
                                }))
                        })
                        .into_any_element()
                }
            }
            _ => {
                let label: SharedString = self.control.label.clone().into();
                let press = self.press(ControlInput::Press);
                let button = self
                    .frame(div().id(id(self.uid, "app-control-button")))
                    .debug_selector(move || format!("app-control-{i}"))
                    .role(Role::Button)
                    .aria_label(spoken(&label, &self.pictures, &self.control.literal_texts))
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(focus_style(&colors))
                    .child(label_element(
                        &label,
                        &self.pictures,
                        &self.control.literal_texts,
                    ));
                on_activate_app(button, press).into_any_element()
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gpui::TestAppContext;
    use themes::{ThemeRegistry, contrast, load_user_themes};

    /// Applies a light theme whose accent is a yellow on which white, the
    /// text of the success green, cannot be read.
    pub(crate) fn light_accent(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let yellow = "#ffd400"; // design: allow the colour of a test theme file
        let json = format!(
            r#"{{ "name": "F", "themes": [ {{ "name": "Mine",
            "appearance": "light", "style": {{ "accents.ember": "{yellow}" }} }} ] }}"#
        );
        std::fs::write(dir.path().join("mine.json"), json).unwrap();
        cx.update(|cx| {
            themes::init(cx, &settings::Settings::default());
            let errors = load_user_themes(&ThemeRegistry::global(cx), dir.path());
            assert!(errors.is_empty(), "{errors:?}");
            let mut s = settings::Settings::default();
            s.theme.mode = settings::ThemeMode::Light;
            s.theme.light = "Mine".into();
            s.accent_preset = settings::AccentPreset::Ember;
            themes::apply(cx, &s);
        });
    }

    #[gpui::test]
    fn a_primary_app_button_reads_on_a_light_accent(cx: &mut TestAppContext) {
        light_accent(cx);
        let control = AppControl {
            index: 0,
            uid: 0,
            control: Control {
                style: ControlStyle::Primary,
                ..Control::inert("Go", ControlKind::Button)
            },
            pictures: Vec::new(),
            message: domain::test_support::mid("C1", "1"),
            on_control: Rc::new(|_, _, _| {}),
            on_open_url: None,
            colors: cx.update(|cx| RichColors::from_theme(cx.theme())),
            selection: None,
        };
        let mut frame = control.frame(div());
        let ink = frame.style().text.color.expect("text colour");
        let fill = control.colors.accent;
        assert_eq!(ink, control.colors.on_accent);
        assert!(contrast(ink, fill) >= 4.5, "{}", contrast(ink, fill));
    }
}
