//! The dialog an app opens for the user: a title, fields (text, select, date,
//! read-only text), required markers, per-field errors, Submit and Cancel.
//! Presentation only: it emits the values or a close and the host sends them.

use std::rc::Rc;
use std::sync::Arc;

use domain::{
    Block, ControlOption, Form, FormField, FormFieldKind, FormFieldValue, FormValue, RichText,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, ParentElement as _, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::*,
};
use gpui_base::{Align, Placement};
use themes::{ActiveTheme as _, ThemeColors, metrics, parla_tokens};

use crate::controls::{ButtonKind, field_frame, on_activate_app};
use crate::icon::{Icon, IconName};
use crate::popover::Popover;
use crate::rich_text::{OpenUrl, RichColors, RichTextCx, render_rich_text};
use crate::settings_controls::select_row;
use crate::text_input::TextInput;
use crate::timeline::TimelineSource;

/// Draws rich text the way messages do; the number keeps element ids apart.
type Draw = Rc<dyn Fn(&RichText, usize, &App) -> AnyElement>;

/// What the dialog asks the host to do.
#[derive(Clone, Debug, PartialEq)]
pub enum AppFormEvent {
    Submit(Vec<FormValue>),
    Close,
}

/// What one field holds right now.
enum Slot {
    Text(Entity<TextInput>),
    Option(Option<ControlOption>),
    Date(Option<Arc<str>>),
    None,
}

pub struct AppFormDialog {
    form: Form,
    errors: Vec<(Arc<str>, Arc<str>)>,
    submitting: bool,
    slots: Vec<Slot>,
    focus: FocusHandle,
    draw: Option<Draw>,
}

/// A label as an element: its custom emoji (`names`) as images, unless it is
/// one of the `literal` texts.
fn label_element(
    text: &str,
    names: &[Arc<str>],
    literal: &[Arc<str>],
    draw: Option<&Draw>,
    cx: &App,
) -> AnyElement {
    match (draw, domain::custom_emoji_inlines(text, names, literal)) {
        (Some(draw), Some(inlines)) => {
            let blocks = Arc::from(vec![Block::Paragraph(inlines)]);
            draw(&RichText { blocks }, 0, cx)
        }
        _ => SharedString::from(text.to_string()).into_any_element(),
    }
}

/// `text` as a screen reader says it: custom emoji by name, without colons.
pub(crate) fn readable(mut text: String, names: &[Arc<str>], literal: &[Arc<str>]) -> String {
    if literal.iter().any(|l| **l == *text) {
        return text;
    }
    for n in names {
        text = text.replace(&format!(":{n}:"), n);
    }
    text
}

/// An info field's blocks without the controls, which are not drawn yet.
fn text_blocks(blocks: &[Block]) -> Vec<Block> {
    blocks
        .iter()
        .filter(|b| !matches!(b, Block::Actions(_)))
        .cloned()
        .map(|mut b| {
            if let Block::Section { accessory, .. } = &mut b
                && matches!(accessory.as_deref(), Some(Block::Actions(_)))
            {
                *accessory = None;
            }
            b
        })
        .collect()
}

impl EventEmitter<AppFormEvent> for AppFormDialog {}

impl Focusable for AppFormDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        // The first text field takes the focus, else the dialog itself.
        self.slots
            .iter()
            .find_map(|s| match s {
                Slot::Text(i) => Some(i.read(cx).focus_handle(cx)),
                _ => None,
            })
            .unwrap_or_else(|| self.focus.clone())
    }
}

/// What a screen reader says for a field: its label, the value, "Required"
/// and the error, joined with commas.
fn accessible_name(
    field: &FormField,
    value: Option<&str>,
    error: Option<&str>,
    custom: &[Arc<str>],
    literal: &[Arc<str>],
    l: &i18n::Localizer,
) -> String {
    let say = |s: &str| readable(s.to_string(), custom, literal);
    let mut name = say(&field.label);
    if let Some(v) = value {
        name.push_str(": ");
        name.push_str(&say(v));
    }
    if !field.optional {
        name.push_str(", ");
        name.push_str(&t!(l, "app-form-required"));
    }
    if let Some(e) = error {
        name.push_str(", ");
        name.push_str(&say(e));
    }
    name
}

/// Whether a view update keeps what the user did in a field: the same field
/// (ids and kind) with the same starting value.
fn keeps_slot(old: &FormField, new: &FormField) -> bool {
    if old.block_id != new.block_id || old.action_id != new.action_id {
        return false;
    }
    match (&old.kind, &new.kind) {
        (
            FormFieldKind::Text {
                multiline: m0,
                initial: i0,
                ..
            },
            FormFieldKind::Text {
                multiline: m1,
                initial: i1,
                ..
            },
        ) => m0 == m1 && i0 == i1,
        (FormFieldKind::Select { initial: i0, .. }, FormFieldKind::Select { initial: i1, .. }) => {
            i0 == i1
        }
        (FormFieldKind::Date { initial: i0 }, FormFieldKind::Date { initial: i1 }) => i0 == i1,
        (FormFieldKind::Info(_), FormFieldKind::Info(_)) => true,
        _ => false,
    }
}

fn slot_for(field: &FormField, cx: &mut Context<AppFormDialog>) -> Slot {
    match &field.kind {
        FormFieldKind::Text {
            multiline,
            placeholder,
            initial,
        } => {
            let (multiline, placeholder, initial) =
                (*multiline, placeholder.clone(), initial.clone());
            let label = accessible_name(field, None, None, &[], &[], &i18n::gpui::localizer(cx));
            Slot::Text(cx.new(|cx| {
                let mut i = TextInput::new(cx);
                i.set_single_line(!multiline);
                i.set_aria_label(label);
                if let Some(p) = placeholder {
                    i.set_placeholder(p.to_string());
                }
                if let Some(t) = initial {
                    i.set_text(&t, cx);
                }
                i
            }))
        }
        FormFieldKind::Select {
            options, initial, ..
        } => Slot::Option(
            initial
                .as_ref()
                .and_then(|v| options.iter().find(|o| &o.value == v))
                .cloned(),
        ),
        FormFieldKind::Date { initial } => Slot::Date(initial.clone()),
        FormFieldKind::Info(_) => Slot::None,
    }
}

impl AppFormDialog {
    pub fn new(
        form: Form,
        errors: Vec<(Arc<str>, Arc<str>)>,
        submitting: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let slots = form.fields.iter().map(|f| slot_for(f, cx)).collect();
        let mut this = Self {
            form,
            errors,
            submitting,
            slots,
            focus: cx.focus_handle(),
            draw: None,
        };
        this.name_inputs(cx);
        this
    }

    /// Draws text as messages do, with `source`'s names and custom emoji;
    /// links open through `open_url`.
    pub fn with_content<S: TimelineSource + 'static>(
        mut self,
        source: Entity<S>,
        open_url: Option<OpenUrl>,
    ) -> Self {
        self.draw = Some(Rc::new(move |text: &RichText, id: usize, cx: &App| {
            let mut rcx = RichTextCx::new(
                source.read(cx),
                RichColors::from_theme(cx.theme()),
                i18n::gpui::localizer(cx),
                crate::time_zone(cx),
            );
            rcx.id = id;
            rcx.on_open_url = open_url.clone();
            if media::has_image_cache(cx) {
                rcx.image = Some(&media::image_hook);
                rcx.emoji = Some(&media::emoji_hook);
            }
            render_rich_text(text, &rcx)
        }));
        self
    }

    /// Follows the session: the same form keeps what was typed, a different
    /// one starts over.
    pub fn sync(
        &mut self,
        form: &Form,
        errors: &[(Arc<str>, Arc<str>)],
        submitting: bool,
        cx: &mut Context<Self>,
    ) {
        if self.form != *form {
            if self.form.id != form.id || self.form.fields.len() != form.fields.len() {
                self.slots = form.fields.iter().map(|f| slot_for(f, cx)).collect();
            } else {
                for (ix, (old, new)) in self.form.fields.iter().zip(&form.fields).enumerate() {
                    if !keeps_slot(old, new) {
                        self.slots[ix] = slot_for(new, cx);
                    }
                }
            }
            self.form = form.clone();
        }
        self.errors = errors.to_vec();
        self.submitting = submitting;
        self.name_inputs(cx);
        cx.notify();
    }

    /// Gives each text input the accessible name with its current error.
    fn name_inputs(&mut self, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let (custom, literal) = (&self.form.custom_emoji, &self.form.literal_texts);
        for (f, s) in self.form.fields.iter().zip(&self.slots) {
            if let Slot::Text(i) = s {
                let error = self.error_for(f).map(|e| e.to_string());
                let name = accessible_name(f, None, error.as_deref(), custom, literal, &l);
                i.update(cx, |i, _| i.set_aria_label(name));
            }
        }
    }

    /// The values as typed, in field order (info blocks have none).
    pub fn values(&self, cx: &App) -> Vec<FormValue> {
        self.form
            .fields
            .iter()
            .zip(&self.slots)
            .filter_map(|(f, s)| {
                let value = match s {
                    Slot::Text(i) => {
                        let t = i.read(cx).text().to_string();
                        if t.is_empty() {
                            FormFieldValue::Empty
                        } else {
                            FormFieldValue::Text(t.into())
                        }
                    }
                    Slot::Option(Some(o)) => FormFieldValue::Option(o.clone()),
                    Slot::Date(Some(d)) => FormFieldValue::Date(d.clone()),
                    Slot::Option(None) | Slot::Date(None) => FormFieldValue::Empty,
                    Slot::None => return None,
                };
                Some(FormValue {
                    block_id: f.block_id.clone(),
                    action_id: f.action_id.clone(),
                    value,
                })
            })
            .collect()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        let values = self.values(cx);
        cx.emit(AppFormEvent::Submit(values));
    }

    /// Whether the focus is in a one-line text field.
    fn in_single_line(&self, window: &Window, cx: &App) -> bool {
        self.form.fields.iter().zip(&self.slots).any(|(f, s)| {
            matches!(
                f.kind,
                FormFieldKind::Text {
                    multiline: false,
                    ..
                }
            ) && matches!(s, Slot::Text(i) if i.read(cx).focus_handle(cx).is_focused(window))
        })
    }

    fn error_for(&self, field: &FormField) -> Option<&Arc<str>> {
        self.errors
            .iter()
            .find(|(b, _)| *b == field.block_id)
            .map(|(_, m)| m)
    }
}

/// A field's border: the control border, or the error colour.
// design: allow a return type, not a colour literal; both colours come from the theme
fn field_border(error: bool, theme: &themes::Theme, tokens: &themes::ParlaTokens) -> gpui::Hsla {
    if error {
        theme.status().error
    } else {
        tokens.border_control
    }
}

fn dialog_button(
    id: &'static str,
    name: String,
    label: AnyElement,
    kind: ButtonKind,
    enabled: bool,
    colors: &ThemeColors,
) -> Stateful<Div> {
    crate::controls::no_focus_on_click(
        crate::controls::button_frame(id, kind, enabled, colors)
            .aria_label(SharedString::from(name))
            .child(label)
            .debug_selector(move || id.to_string()),
    )
}

impl Render for AppFormDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let this = cx.entity();
        let custom: Arc<[Arc<str>]> = self.form.custom_emoji.as_slice().into();
        let literal: Arc<[Arc<str>]> = self.form.literal_texts.as_slice().into();
        let draw = self.draw.clone();
        let fields: Vec<gpui::AnyElement> = self
            .form
            .fields
            .iter()
            .enumerate()
            .map(|(ix, f)| {
                let error = self.error_for(f).cloned();
                let control: gpui::AnyElement = match (&f.kind, &self.slots[ix]) {
                    (FormFieldKind::Info(blocks), _) => {
                        let text = RichText {
                            blocks: text_blocks(blocks).into(),
                        };
                        div()
                            .text_size(metrics::font_size_sm())
                            .text_color(colors.text)
                            .child(match &draw {
                                Some(draw) => draw(&text, ix, cx),
                                None => text.plain_text().into_any_element(),
                            })
                            .into_any_element()
                    }
                    (FormFieldKind::Text { .. }, Slot::Text(input)) => {
                        let border = field_border(error.is_some(), &theme, &tokens);
                        field_frame(false, &colors, border)
                            .debug_selector(move || format!("app-form-field-{ix}"))
                            .child(input.clone())
                            .into_any_element()
                    }
                    (
                        FormFieldKind::Select {
                            options,
                            placeholder,
                            ..
                        },
                        Slot::Option(chosen),
                    ) => {
                        let label: SharedString = chosen
                            .as_ref()
                            .map(|o| o.label.to_string())
                            .or_else(|| placeholder.as_ref().map(|p| p.to_string()))
                            .unwrap_or_else(|| t!(l, "app-form-choose").into_owned())
                            .into();
                        let options = options.clone();
                        let chosen_value = chosen.as_ref().map(|o| o.value.clone());
                        let (this, label2) = (this.clone(), label.clone());
                        let name = accessible_name(
                            f,
                            Some(&*label),
                            error.as_deref(),
                            &custom,
                            &literal,
                            &l,
                        );
                        let border = field_border(error.is_some(), &theme, &tokens);
                        let shown = label_element(&label, &custom, &literal, draw.as_ref(), cx);
                        let (custom, draw) = (custom.clone(), draw.clone());
                        let literal = literal.clone();
                        self.picker_field(ix, shown, name, border, &colors, window, cx)
                            .width(metrics::LAYOUT_POPOVER_MD)
                            .max_height(metrics::LAYOUT_POPOVER_MAX_HEIGHT)
                            .content(move |state, _window, cx| {
                                let _ = (state, &label2);
                                let theme = cx.theme().clone();
                                let colors = *theme.colors();
                                let popover = cx.entity();
                                let this = this.clone();
                                let chosen_value = chosen_value.clone();
                                let shown: Vec<AnyElement> = options
                                    .iter()
                                    .map(|o| {
                                        label_element(
                                            &o.label,
                                            &custom,
                                            &literal,
                                            draw.as_ref(),
                                            cx,
                                        )
                                    })
                                    .collect();
                                let (custom, literal) = (custom.clone(), literal.clone());
                                div().flex().flex_col().children(
                                    options.iter().zip(shown).enumerate().map(
                                        move |(k, (o, shown))| {
                                            let row = select_row(
                                                SharedString::from(format!(
                                                    "app-form-option-{ix}-{k}"
                                                )),
                                                shown,
                                                chosen_value.as_ref() == Some(&o.value),
                                                &colors,
                                            )
                                            .role(Role::MenuItem)
                                            .aria_label(readable(
                                                o.label.to_string(),
                                                &custom,
                                                &literal,
                                            ));
                                            let (this, popover, option) =
                                                (this.clone(), popover.clone(), o.clone());
                                            on_activate_app(row, move |window, cx| {
                                                this.update(cx, |d, cx| {
                                                    d.slots[ix] =
                                                        Slot::Option(Some(option.clone()));
                                                    cx.notify();
                                                });
                                                popover.update(cx, |s, cx| s.dismiss(window, cx));
                                            })
                                        },
                                    ),
                                )
                            })
                            .into_any_element()
                    }
                    (FormFieldKind::Date { .. }, Slot::Date(chosen)) => {
                        let label: SharedString = chosen
                            .as_deref()
                            .map(|d| crate::datetime_picker::date_text(d, &l))
                            .unwrap_or_else(|| t!(l, "app-form-choose").into_owned())
                            .into();
                        let selected = chosen
                            .as_deref()
                            .and_then(crate::datetime_picker::parse_date);
                        let today = crate::now(cx)
                            .to_zoned_datetime(jiff::tz::TimeZone::system())
                            .date();
                        let this = this.clone();
                        let name = accessible_name(
                            f,
                            Some(&*label),
                            error.as_deref(),
                            &custom,
                            &literal,
                            &l,
                        );
                        let border = field_border(error.is_some(), &theme, &tokens);
                        let shown = label.into_any_element();
                        self.picker_field(ix, shown, name, border, &colors, window, cx)
                            .width(metrics::LAYOUT_POPOVER_SEND_LATER)
                            .content(move |state, window, cx| {
                                let _ = state;
                                let popover = cx.entity();
                                let this = this.clone();
                                let pick: crate::month_picker::OnPick =
                                    std::rc::Rc::new(move |date, window, cx| {
                                        this.update(cx, |d, cx| {
                                            d.slots[ix] = Slot::Date(Some(date.to_string().into()));
                                            cx.notify();
                                        });
                                        popover.update(cx, |s, cx| s.dismiss(window, cx));
                                    });
                                let picker = window.use_keyed_state(
                                    gpui::ElementId::NamedInteger(
                                        "app-form-picker".into(),
                                        ix as u64,
                                    ),
                                    cx,
                                    |_, cx| {
                                        gpui::AppContext::new(cx, |_| {
                                            crate::month_picker::MonthPicker::new(
                                                "app-form-date",
                                                selected,
                                                today,
                                                pick.clone(),
                                            )
                                        })
                                    },
                                );
                                picker.read(cx).clone()
                            })
                            .into_any_element()
                    }
                    _ => div().into_any_element(),
                };
                let info = matches!(f.kind, FormFieldKind::Info(_));
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_2)
                    .when(!info, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap(metrics::SPACE_1)
                                .text_size(metrics::font_size_xs())
                                .font_weight(metrics::font_weight_semibold())
                                .text_color(colors.text_muted)
                                .child(label_element(
                                    &f.label,
                                    &custom,
                                    &literal,
                                    draw.as_ref(),
                                    cx,
                                ))
                                .when(!f.optional, |d| {
                                    d.child(
                                        div()
                                            .debug_selector(move || {
                                                format!("app-form-required-{ix}")
                                            })
                                            .text_color(theme.status().error)
                                            .child("*"),
                                    )
                                }),
                        )
                    })
                    .child(control)
                    .when_some(f.hint.clone().filter(|_| !info), |d, h| {
                        d.child(
                            div()
                                .text_size(metrics::font_size_xs())
                                .text_color(tokens.text_subtle)
                                .child(label_element(&h, &custom, &literal, draw.as_ref(), cx)),
                        )
                    })
                    .when_some(error, |d, e| {
                        d.child(
                            div()
                                .debug_selector(move || format!("app-form-error-{ix}"))
                                .text_size(metrics::font_size_xs())
                                .text_color(theme.status().error)
                                .child(e.to_string()),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let submit_label = self
            .form
            .submit
            .as_ref()
            .map_or_else(|| t!(l, "app-form-submit").into_owned(), |s| s.to_string());
        let close_label = self
            .form
            .close
            .as_ref()
            .map_or_else(|| t!(l, "app-form-cancel").into_owned(), |s| s.to_string());
        let submitting = self.submitting;
        let title = label_element(&self.form.title, &custom, &literal, draw.as_ref(), cx);
        let title_name: SharedString =
            readable(self.form.title.to_string(), &custom, &literal).into();
        let close = label_element(&close_label, &custom, &literal, draw.as_ref(), cx);
        let close_name = readable(close_label, &custom, &literal);
        let submit = label_element(&submit_label, &custom, &literal, draw.as_ref(), cx);
        let submit_name = readable(submit_label, &custom, &literal);
        div()
            .id("app-form-dialog")
            .debug_selector(|| "app-form-dialog".into())
            .role(Role::Dialog)
            .aria_label(title_name)
            .key_context(crate::channel_admin::KEY_CONTEXT)
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .p(metrics::SPACE_6)
            .bg(colors.elevated_surface_background)
            .border_1()
            .border_color(colors.border)
            .rounded(metrics::radius_lg())
            .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
            .text_color(colors.text)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                match ev.keystroke.key.as_str() {
                    // A popover that is open takes the Escape first.
                    "escape" => cx.emit(AppFormEvent::Close),
                    // Enter in a one-line field submits; a multi-line field
                    // keeps it for the new line.
                    "enter" if !ev.keystroke.modifiers.shift && this.in_single_line(window, cx) => {
                        this.submit(cx)
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                div()
                    .font_weight(metrics::font_weight_bold())
                    .text_size(metrics::font_size_2xl())
                    .child(title),
            )
            .children(self.form.app_name.clone().map(|n| {
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text_muted)
                    .child(n.to_string())
            }))
            .child(
                div()
                    .id("app-form-body")
                    .debug_selector(|| "app-form-body".into())
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_5)
                    .max_h(metrics::LAYOUT_POPOVER_MAX_HEIGHT)
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(fields),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_2()
                    .justify_end()
                    .child(crate::controls::on_activate(
                        dialog_button(
                            "app-form-cancel",
                            close_name,
                            close,
                            ButtonKind::Secondary,
                            true,
                            &colors,
                        ),
                        cx,
                        |_, _, cx| cx.emit(AppFormEvent::Close),
                    ))
                    .child(crate::controls::on_activate(
                        dialog_button(
                            "app-form-submit",
                            submit_name,
                            submit,
                            ButtonKind::Primary,
                            !submitting,
                            &colors,
                        ),
                        cx,
                        |this, _, cx| this.submit(cx),
                    )),
            )
    }
}

impl AppFormDialog {
    /// A popover whose trigger looks like a field; the caller adds the content.
    #[allow(clippy::too_many_arguments)]
    fn picker_field(
        &self,
        ix: usize,
        label: AnyElement,
        name: String,
        border: gpui::Hsla,
        colors: &ThemeColors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Popover {
        let focus = window
            .use_keyed_state(
                gpui::ElementId::NamedInteger("app-form-focus".into(), ix as u64),
                cx,
                |_, cx| cx.focus_handle().tab_stop(true),
            )
            .read(cx)
            .clone();
        let focused = focus.is_focused(window);
        let trigger = field_frame(focused, colors, border)
            .id(gpui::ElementId::NamedInteger(
                "app-form-trigger".into(),
                ix as u64,
            ))
            .debug_selector(move || format!("app-form-field-{ix}"))
            .role(Role::Button)
            .aria_label(name)
            .justify_between()
            .gap(metrics::SPACE_3)
            .cursor_pointer()
            .text_size(metrics::font_size_sm())
            .child(label)
            .child(
                Icon::new(IconName::ChevDown)
                    .size(metrics::ICON_SIZE_SM)
                    .color(colors.text_muted),
            );
        Popover::new(gpui::ElementId::NamedInteger(
            "app-form-popover".into(),
            ix as u64,
        ))
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(metrics::SPACE_2)
        .trigger_focus(focus)
        .trigger(trigger)
    }
}
