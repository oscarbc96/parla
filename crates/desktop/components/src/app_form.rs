//! The dialog an app opens for the user: a title, fields (text, choices,
//! pickers, date and time, read-only text), required markers, per-field errors,
//! Submit and Cancel. Presentation only: it emits the values or a close and the
//! host sends them.

use std::rc::Rc;
use std::sync::Arc;

use domain::{
    Block, ControlOption, Form, FormField, FormFieldKind, FormFieldValue, FormValue, PickKind,
    RichText, TextFormat,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, ParentElement as _, Render, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Toggled, Window, div, prelude::*,
};
use gpui_base::{Align, Placement};
use themes::{ActiveTheme as _, ThemeColors, metrics, parla_tokens};

use crate::controls::{ButtonKind, field_frame, on_activate, on_activate_app};
use crate::icon::{Icon, IconName};
use crate::popover::Popover;
use crate::rich_text::{OpenUrl, RichColors, RichTextCx, render_rich_text};
use crate::settings_controls::{SELECT_SEARCH_MIN, parse_time, select_matches, select_row};
use crate::text_input::TextInput;
use crate::timeline::TimelineSource;

/// Draws rich text the way messages do; the number keeps element ids apart.
type Draw = Rc<dyn Fn(&RichText, usize, &App) -> AnyElement>;

/// The most rows an open list draws; typing in its search narrows the rest.
const MAX_ROWS: usize = 50;

/// What the dialog asks the host to do.
#[derive(Clone, Debug, PartialEq)]
pub enum AppFormEvent {
    Submit(Vec<FormValue>),
    Close,
}

/// The people and conversations the workspace has loaded, for the pickers:
/// each option's value is the id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppFormChoices {
    pub people: Vec<ControlOption>,
    pub conversations: Vec<ControlOption>,
    pub channels: Vec<ControlOption>,
    /// The open conversation.
    pub current: Option<Arc<str>>,
}

/// What one field holds right now.
enum Slot {
    Text(Entity<TextInput>),
    Time(Entity<TextInput>),
    /// The values (or ids) chosen in a list.
    Chosen(Vec<Arc<str>>),
    Date(Option<Arc<str>>),
    None,
}

pub struct AppFormDialog {
    form: Form,
    errors: Vec<(Arc<str>, Arc<str>)>,
    /// What the last Submit found missing here, by field index.
    missing: Vec<(usize, SharedString)>,
    submitting: bool,
    slots: Vec<Slot>,
    choices: AppFormChoices,
    has_choices: bool,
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
            match &mut b {
                Block::Section { accessory, .. }
                    if matches!(accessory.as_deref(), Some(Block::Actions(_))) =>
                {
                    *accessory = None;
                }
                Block::Table { controls, .. } => controls.clear(),
                _ => {}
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
                Slot::Text(i) | Slot::Time(i) => Some(i.read(cx).focus_handle(cx)),
                _ => None,
            })
            .unwrap_or_else(|| self.focus.clone())
    }
}

/// What a screen reader says for a field: its name, the value, "Required"
/// and the error, joined with commas.
fn accessible_name(
    name: &str,
    required: bool,
    value: Option<&str>,
    error: Option<&str>,
    l: &i18n::Localizer,
) -> String {
    let mut name = name.to_string();
    if let Some(v) = value {
        name.push_str(": ");
        name.push_str(v);
    }
    if required {
        name.push_str(", ");
        name.push_str(&t!(l, "app-form-required"));
    }
    if let Some(e) = error {
        name.push_str(", ");
        name.push_str(e);
    }
    name
}

/// The field's label, else what says what it is for: the text above it (a
/// control beside a section's text), its placeholder, or "Choose".
fn field_name(fields: &[FormField], ix: usize, l: &i18n::Localizer) -> String {
    let f = &fields[ix];
    if !f.label.is_empty() {
        return f.label.to_string();
    }
    if let Some(FormFieldKind::Info(blocks)) = ix
        .checked_sub(1)
        .and_then(|i| fields.get(i))
        .map(|f| &f.kind)
    {
        return domain::RichText {
            blocks: Arc::from(blocks.clone()),
        }
        .plain_text();
    }
    match &f.kind {
        FormFieldKind::Select {
            placeholder: Some(p),
            ..
        }
        | FormFieldKind::MultiSelect {
            placeholder: Some(p),
            ..
        }
        | FormFieldKind::Pick {
            placeholder: Some(p),
            ..
        } => p.to_string(),
        _ => t!(l, "app-form-choose").into_owned(),
    }
}

/// Whether a view update keeps what the user did in a field: the same field
/// (ids and kind) with the same starting value.
fn keeps_slot(old: &FormField, new: &FormField) -> bool {
    use FormFieldKind as K;
    if old.block_id != new.block_id || old.action_id != new.action_id {
        return false;
    }
    match (&old.kind, &new.kind) {
        (
            K::Text {
                multiline: m0,
                format: f0,
                initial: i0,
                ..
            },
            K::Text {
                multiline: m1,
                format: f1,
                initial: i1,
                ..
            },
        ) => m0 == m1 && f0 == f1 && i0 == i1,
        (K::Select { initial: i0, .. }, K::Select { initial: i1, .. })
        | (K::Radio { initial: i0, .. }, K::Radio { initial: i1, .. })
        | (K::Date { initial: i0 }, K::Date { initial: i1 })
        | (K::Time { initial: i0 }, K::Time { initial: i1 }) => i0 == i1,
        (K::MultiSelect { initial: i0, .. }, K::MultiSelect { initial: i1, .. })
        | (K::Checkboxes { initial: i0, .. }, K::Checkboxes { initial: i1, .. }) => i0 == i1,
        (
            K::Pick {
                what: w0,
                multiple: m0,
                initial: i0,
                ..
            },
            K::Pick {
                what: w1,
                multiple: m1,
                initial: i1,
                ..
            },
        ) => w0 == w1 && m0 == m1 && i0 == i1,
        (K::Unsupported, K::Unsupported) | (K::Info(_), K::Info(_)) => true,
        _ => false,
    }
}

fn slot_for(
    field: &FormField,
    current: Option<&Arc<str>>,
    cx: &mut Context<AppFormDialog>,
) -> Slot {
    match &field.kind {
        FormFieldKind::Text {
            multiline,
            format,
            placeholder,
            initial,
        } => {
            let multiline = *multiline;
            let l = i18n::gpui::localizer(cx);
            let placeholder = placeholder.as_ref().map_or_else(
                || match format {
                    TextFormat::Plain => t!(l, "app-form-text-placeholder").into_owned(),
                    TextFormat::Email => t!(l, "app-form-email-placeholder").into_owned(),
                    TextFormat::Link => t!(l, "app-form-link-placeholder").into_owned(),
                    TextFormat::Number => t!(l, "app-form-number-placeholder").into_owned(),
                },
                |p| p.to_string(),
            );
            let initial = initial.clone();
            Slot::Text(cx.new(|cx| {
                let mut i = TextInput::new(cx);
                i.set_single_line(!multiline);
                i.set_placeholder(placeholder);
                if let Some(t) = initial {
                    i.set_text(&t, cx);
                }
                i
            }))
        }
        FormFieldKind::Time { initial } => {
            let placeholder = t!(cx, "app-form-time-placeholder").into_owned();
            let initial = initial.clone();
            Slot::Time(cx.new(|cx| {
                let mut i = TextInput::new(cx);
                i.set_single_line(true);
                i.set_placeholder(placeholder);
                if let Some(t) = initial {
                    i.set_text(&t, cx);
                }
                i
            }))
        }
        FormFieldKind::Select { initial, .. } | FormFieldKind::Radio { initial, .. } => {
            Slot::Chosen(initial.iter().cloned().collect())
        }
        FormFieldKind::MultiSelect { initial, .. } | FormFieldKind::Checkboxes { initial, .. } => {
            Slot::Chosen(initial.clone())
        }
        FormFieldKind::Pick {
            initial,
            current: at_current,
            ..
        } => {
            let mut chosen = initial.clone();
            if chosen.is_empty() && *at_current {
                chosen.extend(current.cloned());
            }
            Slot::Chosen(chosen)
        }
        FormFieldKind::Date { initial } => Slot::Date(initial.clone()),
        FormFieldKind::Unsupported | FormFieldKind::Info(_) => Slot::None,
    }
}

impl AppFormDialog {
    pub fn new(
        form: Form,
        errors: Vec<(Arc<str>, Arc<str>)>,
        submitting: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let slots = form.fields.iter().map(|f| slot_for(f, None, cx)).collect();
        let mut this = Self {
            form,
            errors,
            missing: Vec::new(),
            submitting,
            slots,
            choices: AppFormChoices::default(),
            has_choices: false,
            focus: cx.focus_handle(),
            draw: None,
        };
        this.name_inputs(cx);
        this
    }

    /// Gives the pickers what the workspace has loaded.
    pub fn set_choices(&mut self, choices: AppFormChoices, cx: &mut Context<Self>) {
        self.choices = choices;
        self.has_choices = true;
        for (ix, f) in self.form.fields.iter().enumerate() {
            if matches!(f.kind, FormFieldKind::Pick { .. })
                && matches!(&self.slots[ix], Slot::Chosen(c) if c.is_empty())
            {
                self.slots[ix] = slot_for(f, self.choices.current.as_ref(), cx);
            }
        }
        cx.notify();
    }

    /// Whether [`Self::set_choices`] has run.
    pub fn has_choices(&self) -> bool {
        self.has_choices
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

    /// `text` drawn with the form's custom emoji.
    fn label(&self, text: &str, cx: &App) -> AnyElement {
        label_element(
            text,
            &self.form.custom_emoji,
            &self.form.literal_texts,
            self.draw.as_ref(),
            cx,
        )
    }

    /// `text` as a screen reader says it.
    fn say(&self, text: &str) -> String {
        readable(
            text.to_string(),
            &self.form.custom_emoji,
            &self.form.literal_texts,
        )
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
            let current = self.choices.current.clone();
            if self.form.id != form.id || self.form.fields.len() != form.fields.len() {
                self.slots = form
                    .fields
                    .iter()
                    .map(|f| slot_for(f, current.as_ref(), cx))
                    .collect();
            } else {
                for (ix, (old, new)) in self.form.fields.iter().zip(&form.fields).enumerate() {
                    if !keeps_slot(old, new) {
                        self.slots[ix] = slot_for(new, current.as_ref(), cx);
                    }
                }
            }
            self.form = form.clone();
            self.drop_unoffered();
            self.missing.clear();
        }
        self.errors = errors.to_vec();
        self.submitting = submitting;
        self.name_inputs(cx);
        cx.notify();
    }

    /// Forgets chosen values an update no longer offers. A picker keeps its
    /// ids, which may not be loaded.
    fn drop_unoffered(&mut self) {
        for (f, slot) in self.form.fields.iter().zip(&mut self.slots) {
            if let (
                FormFieldKind::Select { options, .. }
                | FormFieldKind::MultiSelect { options, .. }
                | FormFieldKind::Radio { options, .. }
                | FormFieldKind::Checkboxes { options, .. },
                Slot::Chosen(chosen),
            ) = (&f.kind, slot)
            {
                chosen.retain(|v| options.iter().any(|o| &o.value == v));
            }
        }
    }

    /// Gives each text input the accessible name with its current error.
    fn name_inputs(&mut self, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        for (ix, (f, s)) in self.form.fields.iter().zip(&self.slots).enumerate() {
            if let Slot::Text(i) | Slot::Time(i) = s {
                let error = self.error_for(ix).map(|e| self.say(&e));
                let name = accessible_name(
                    &self.say(&field_name(&self.form.fields, ix, &l)),
                    !f.optional,
                    None,
                    error.as_deref(),
                    &l,
                );
                i.update(cx, |i, _| i.set_aria_label(name));
            }
        }
    }

    /// The choices of a list field.
    fn options(&self, ix: usize) -> &[ControlOption] {
        match &self.form.fields[ix].kind {
            FormFieldKind::Select { options, .. }
            | FormFieldKind::MultiSelect { options, .. }
            | FormFieldKind::Radio { options, .. }
            | FormFieldKind::Checkboxes { options, .. } => options,
            FormFieldKind::Pick { what, .. } => match what {
                PickKind::Person => &self.choices.people,
                PickKind::Conversation => &self.choices.conversations,
                PickKind::Channel => &self.choices.channels,
            },
            _ => &[],
        }
    }

    /// The option with `value`; one that is not loaded shows its id.
    fn option(&self, ix: usize, value: &Arc<str>) -> ControlOption {
        self.options(ix)
            .iter()
            .find(|o| &o.value == value)
            .cloned()
            .unwrap_or_else(|| ControlOption {
                label: value.clone(),
                value: value.clone(),
            })
    }

    fn value(&self, ix: usize, cx: &App) -> Option<FormFieldValue> {
        Some(match (&self.form.fields[ix].kind, &self.slots[ix]) {
            (_, Slot::Text(i)) => {
                let t = i.read(cx).text().to_string();
                if t.is_empty() {
                    FormFieldValue::Empty
                } else {
                    FormFieldValue::Text(t.into())
                }
            }
            (_, Slot::Time(i)) => parse_time(i.read(cx).text())
                .map_or(FormFieldValue::Empty, |t| FormFieldValue::Time(t.into())),
            (_, Slot::Chosen(c)) if c.is_empty() => FormFieldValue::Empty,
            (FormFieldKind::Select { .. } | FormFieldKind::Radio { .. }, Slot::Chosen(c)) => {
                FormFieldValue::Option(self.option(ix, &c[0]))
            }
            (FormFieldKind::Pick { .. }, Slot::Chosen(c)) => FormFieldValue::Picked(c.clone()),
            (_, Slot::Chosen(c)) => {
                FormFieldValue::Options(c.iter().map(|v| self.option(ix, v)).collect())
            }
            (_, Slot::Date(Some(d))) => FormFieldValue::Date(d.clone()),
            (_, Slot::Date(None)) => FormFieldValue::Empty,
            (_, Slot::None) => return None,
        })
    }

    /// The values as typed, in field order (info and unsupported fields have
    /// none).
    pub fn values(&self, cx: &App) -> Vec<FormValue> {
        self.form
            .fields
            .iter()
            .enumerate()
            .filter_map(|(ix, f)| {
                Some(FormValue {
                    block_id: f.block_id.clone(),
                    action_id: f.action_id.clone(),
                    value: self.value(ix, cx)?,
                })
            })
            .collect()
    }

    /// A required field this client cannot show: the form cannot be sent.
    fn blocked(&self) -> bool {
        self.form
            .fields
            .iter()
            .any(|f| !f.optional && f.kind == FormFieldKind::Unsupported)
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.submitting || self.blocked() {
            return;
        }
        let l = i18n::gpui::localizer(cx);
        let missing: Vec<(usize, SharedString)> = (0..self.form.fields.len())
            .filter_map(|ix| {
                if let Slot::Time(i) = &self.slots[ix] {
                    let text = i.read(cx).text();
                    if !text.is_empty() && parse_time(text).is_none() {
                        return Some((ix, t!(l, "app-form-time-invalid").into_owned().into()));
                    }
                }
                let required = !self.form.fields[ix].optional;
                (required && self.value(ix, cx) == Some(FormFieldValue::Empty))
                    .then(|| (ix, t!(l, "app-form-missing").into_owned().into()))
            })
            .collect();
        self.missing = missing;
        self.name_inputs(cx);
        cx.notify();
        if self.missing.is_empty() {
            let values = self.values(cx);
            cx.emit(AppFormEvent::Submit(values));
        }
    }

    /// Whether the focus is in a one-line text field.
    fn in_single_line(&self, window: &Window, cx: &App) -> bool {
        self.form.fields.iter().zip(&self.slots).any(|(f, s)| {
            let one_line = !matches!(
                f.kind,
                FormFieldKind::Text {
                    multiline: true,
                    ..
                }
            );
            one_line
                && matches!(s, Slot::Text(i) | Slot::Time(i) if i.read(cx).focus_handle(cx).is_focused(window))
        })
    }

    fn error_for(&self, ix: usize) -> Option<SharedString> {
        if let Some((_, m)) = self.missing.iter().find(|(i, _)| *i == ix) {
            return Some(m.clone());
        }
        let block = &self.form.fields[ix].block_id;
        self.errors
            .iter()
            .find(|(b, _)| b == block && !b.is_empty())
            .filter(|_| !matches!(self.form.fields[ix].kind, FormFieldKind::Info(_)))
            .map(|(_, m)| m.to_string().into())
    }

    /// Picks `value` in list field `ix`: replaces the choice, or with `many`
    /// adds or removes it.
    fn choose(&mut self, ix: usize, value: &Arc<str>, many: bool, cx: &mut Context<Self>) {
        if let Slot::Chosen(chosen) = &mut self.slots[ix] {
            if !many {
                *chosen = vec![value.clone()];
            } else if let Some(at) = chosen.iter().position(|v| v == value) {
                chosen.remove(at);
            } else {
                chosen.push(value.clone());
            }
        }
        self.missing.retain(|(i, _)| *i != ix);
        cx.notify();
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

/// The round mark of a radio button.
fn radio_mark(on: bool, colors: &ThemeColors, border: gpui::Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(metrics::SPACE_7)
        .rounded(metrics::radius_full())
        .border(metrics::border_width_hairline())
        .border_color(if on {
            colors.element_background
        } else {
            border
        })
        .bg(colors.surface_background)
        .when(on, |d| {
            d.child(
                div()
                    .size(metrics::SPACE_4)
                    .rounded(metrics::radius_full())
                    .bg(colors.element_background),
            )
        })
}

impl AppFormDialog {
    /// Radio buttons or check boxes, one per line.
    fn toggles(
        &self,
        ix: usize,
        radio: bool,
        name: String,
        border: gpui::Hsla,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let chosen: &[Arc<str>] = match &self.slots[ix] {
            Slot::Chosen(c) => c,
            _ => &[],
        };
        // Drawn first: a row's listener needs `cx` mutably.
        let drawn: Vec<(AnyElement, String)> = self
            .options(ix)
            .iter()
            .map(|o| (self.label(&o.label, cx), self.say(&o.label)))
            .collect();
        let rows = self.options(ix).iter().zip(drawn).enumerate();
        let rows = rows.map(|(k, (o, (shown, spoken)))| {
            let on = chosen.contains(&o.value);
            let id = SharedString::from(format!("app-form-option-{ix}-{k}"));
            let mark = if radio {
                radio_mark(on, colors, border)
            } else {
                crate::controls::check_box(
                    SharedString::from(format!("app-form-check-{ix}-{k}")),
                    on,
                    colors,
                    border,
                )
            };
            let row = div()
                .id(id.clone())
                .debug_selector(move || id.to_string())
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .min_h(metrics::SPACE_9)
                .px(metrics::SPACE_2)
                .rounded(metrics::radius_sm())
                .cursor_pointer()
                .text_size(metrics::font_size_sm())
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .role(if radio {
                    Role::RadioButton
                } else {
                    Role::CheckBox
                })
                .aria_label(spoken)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .child(mark)
                .child(shown);
            let value = o.value.clone();
            on_activate(row, cx, move |this, _, cx| {
                this.choose(ix, &value, !radio, cx)
            })
        });
        div()
            .id(SharedString::from(format!("app-form-group-{ix}")))
            .debug_selector(move || format!("app-form-field-{ix}"))
            .role(if radio { Role::RadioGroup } else { Role::Group })
            .aria_label(name)
            .flex()
            .flex_col()
            .gap(metrics::SPACE_1)
            .children(rows)
            .into_any_element()
    }

    /// A drop-down list: single choice (closes on pick) or many (stays open).
    #[allow(clippy::too_many_arguments)]
    fn list_popover(
        &self,
        ix: usize,
        trigger: Stateful<Div>,
        many: bool,
        search: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Popover {
        let this = cx.entity();
        let focus = window
            .use_keyed_state(
                gpui::ElementId::NamedInteger("app-form-focus".into(), ix as u64),
                cx,
                |_, cx| cx.focus_handle().tab_stop(true),
            )
            .read(cx)
            .clone();
        Popover::new(gpui::ElementId::NamedInteger(
            "app-form-popover".into(),
            ix as u64,
        ))
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(metrics::SPACE_2)
        .trigger_focus(focus)
        .trigger(trigger)
        .width(metrics::LAYOUT_POPOVER_MD)
        .max_height(metrics::LAYOUT_POPOVER_MAX_HEIGHT)
        .content(move |_, window, cx| {
            let colors = *cx.theme().colors();
            let input = search.then(|| {
                window.use_keyed_state(
                    gpui::ElementId::NamedInteger("app-form-search".into(), ix as u64),
                    cx,
                    |window, cx| {
                        let mut i = TextInput::new(cx);
                        i.set_single_line(true);
                        // Down walks into the list.
                        i.set_intercept_down(true);
                        i.set_placeholder(t!(cx, "select-search-placeholder").into_owned());
                        i.set_aria_label(t!(cx, "select-search-label").into_owned());
                        let focus = i.focus_handle(cx);
                        window.defer(cx, move |window, cx| window.focus(&focus, cx));
                        i
                    },
                )
            });
            let text = input
                .as_ref()
                .map(|i| i.read(cx).text().to_string())
                .unwrap_or_default();
            let popover = cx.entity();
            let state = window.use_keyed_state(
                gpui::ElementId::NamedInteger("app-form-rows-state".into(), ix as u64),
                cx,
                |_, _| (ScrollHandle::new(), Vec::<FocusHandle>::new()),
            );
            let count = this.read(cx).options(ix).len().min(MAX_ROWS);
            state.update(cx, |s, cx| {
                while s.1.len() < count {
                    s.1.push(cx.focus_handle().tab_stop(true));
                }
            });
            let (scroll, handles) = state.read(cx).clone();
            // Each shown option: its focus handle and place among the rows.
            let mut stops: Vec<(FocusHandle, usize)> = Vec::new();
            let mut first: Option<Arc<str>> = None;
            let pick = {
                let (this, popover) = (this.clone(), popover.clone());
                Rc::new(move |value: &Arc<str>, window: &mut Window, cx: &mut App| {
                    this.update(cx, |d, cx| d.choose(ix, value, many, cx));
                    if many {
                        popover.update(cx, |_, cx| cx.notify());
                    } else {
                        popover.update(cx, |s, cx| s.dismiss(window, cx));
                    }
                })
            };
            let dialog = this.read(cx);
            let options = dialog.options(ix);
            let labels: Vec<SharedString> =
                options.iter().map(|o| o.label.to_string().into()).collect();
            let headings = match &dialog.form.fields[ix].kind {
                FormFieldKind::Select { headings, .. }
                | FormFieldKind::MultiSelect { headings, .. } => headings.as_slice(),
                _ => &[],
            };
            let chosen: &[Arc<str>] = match &dialog.slots[ix] {
                Slot::Chosen(c) => c,
                _ => &[],
            };
            let mut rows: Vec<gpui::AnyElement> = Vec::new();
            let mut heading = None;
            for k in select_matches(&labels, &text).into_iter().take(MAX_ROWS) {
                let at = headings.iter().rposition(|(start, _)| *start <= k);
                if at != heading {
                    heading = at;
                    if let Some(at) = at {
                        rows.push(
                            div()
                                .flex_none()
                                .px(metrics::SPACE_3)
                                .py(metrics::SPACE_2)
                                .text_size(metrics::font_size_xs())
                                .font_weight(metrics::font_weight_semibold())
                                .text_color(colors.text_muted)
                                .child(dialog.label(&headings[at].1, cx))
                                .into_any_element(),
                        );
                    }
                }
                let o = &options[k];
                let on = chosen.contains(&o.value);
                let row = select_row(
                    SharedString::from(format!("app-form-option-{ix}-{k}")),
                    dialog.label(&o.label, cx),
                    on,
                    &colors,
                )
                .aria_label(dialog.say(&o.label))
                .flex_none();
                let row = if many {
                    row.role(Role::CheckBox).aria_toggled(if on {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                } else {
                    row.role(Role::MenuItem)
                };
                let handle = handles[stops.len()].clone();
                stops.push((handle.clone(), rows.len()));
                first.get_or_insert_with(|| o.value.clone());
                let (pick, value) = (pick.clone(), o.value.clone());
                rows.push(
                    on_activate_app(row.track_focus(&handle), move |window, cx| {
                        pick(&value, window, cx)
                    })
                    .into_any_element(),
                );
            }
            if rows.is_empty() {
                rows.push(
                    div()
                        .p(metrics::SPACE_3)
                        .text_size(metrics::font_size_sm())
                        .text_color(colors.text_muted)
                        .child(t!(cx, "select-no-matches").into_owned())
                        .into_any_element(),
                );
            }
            let field = input.as_ref().map(|i| i.focus_handle(cx));
            let walk = {
                let (field, scroll) = (field.clone(), scroll.clone());
                move |ev: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                    let k = &ev.keystroke;
                    let tab = k.key == "tab";
                    let forward = k.key == "down" || (tab && !k.modifiers.shift);
                    let back = k.key == "up" || (tab && k.modifiers.shift);
                    let in_field = field.as_ref().is_some_and(|f| f.is_focused(window));
                    if in_field && k.key == "enter" {
                        if let Some(first) = &first {
                            pick(first, window, cx);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    let at = stops.iter().position(|(f, _)| f.is_focused(window));
                    let next = match at {
                        None if forward && in_field => Some(0),
                        Some(i) if forward => Some(i + 1),
                        Some(i) if back => i.checked_sub(1),
                        _ => return,
                    };
                    if let Some((handle, row)) = next.and_then(|n| stops.get(n)) {
                        window.focus(handle, cx);
                        scroll.scroll_to_item(*row);
                    } else if let Some(f) = field.as_ref().filter(|_| back) {
                        window.focus(f, cx);
                    } else if tab {
                        // Past the ends Tab moves on out of the list.
                        return;
                    }
                    cx.stop_propagation();
                }
            };
            div()
                .flex()
                .flex_col()
                // What the popover leaves inside its padding.
                .max_h(metrics::LAYOUT_POPOVER_MAX_HEIGHT - metrics::SPACE_3 * 2.)
                .on_key_down(walk)
                .children(input.map(|i| {
                    let tokens = parla_tokens(cx.theme());
                    field_frame(false, &colors, tokens.border_control)
                        .debug_selector(move || format!("app-form-search-{ix}"))
                        .flex_none()
                        .child(i)
                }))
                .child(
                    div()
                        .id(SharedString::from(format!("app-form-rows-{ix}")))
                        .debug_selector(move || format!("app-form-rows-{ix}"))
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .children(rows),
                )
        })
    }

    /// The control of a list field: a drop-down, or with `many` the chosen
    /// items as removable chips beside it.
    #[allow(clippy::too_many_arguments)]
    fn list_field(
        &self,
        ix: usize,
        many: bool,
        placeholder: Option<&Arc<str>>,
        name: String,
        border: gpui::Hsla,
        colors: &ThemeColors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let l = i18n::gpui::localizer(cx);
        let tokens = parla_tokens(cx.theme());
        let chosen: Vec<ControlOption> = match &self.slots[ix] {
            Slot::Chosen(c) => c.iter().map(|v| self.option(ix, v)).collect(),
            _ => Vec::new(),
        };
        let search = matches!(self.form.fields[ix].kind, FormFieldKind::Pick { .. })
            || self.options(ix).len() > SELECT_SEARCH_MIN;
        let empty =
            placeholder.map_or_else(|| t!(l, "app-form-choose").into_owned(), |p| p.to_string());
        let label: SharedString = match chosen.first() {
            Some(o) if !many => o.label.to_string().into(),
            Some(_) => "".into(),
            None => empty.into(),
        };
        let value = if many {
            chosen
                .iter()
                .map(|o| self.say(&o.label))
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            self.say(&label)
        };
        let focus = window
            .use_keyed_state(
                gpui::ElementId::NamedInteger("app-form-focus".into(), ix as u64),
                cx,
                |_, cx| cx.focus_handle().tab_stop(true),
            )
            .read(cx)
            .clone();
        let focused = focus.is_focused(window);
        let base = if many {
            div()
                .flex()
                .flex_1()
                .items_center()
                .min_w(metrics::LAYOUT_FIELD_MD)
                .rounded(metrics::radius_sm())
                .when(focused, |d| d.shadow(crate::controls::ring(colors)))
        } else {
            field_frame(focused, colors, border)
        };
        let trigger = base
            .id(gpui::ElementId::NamedInteger(
                "app-form-trigger".into(),
                ix as u64,
            ))
            .debug_selector(move || {
                if many {
                    format!("app-form-add-{ix}")
                } else {
                    format!("app-form-field-{ix}")
                }
            })
            .role(Role::Button)
            .aria_label(accessible_name(&name, false, Some(&value), None, &l))
            .justify_between()
            .gap(metrics::SPACE_3)
            .cursor_pointer()
            .text_size(metrics::font_size_sm())
            .child(
                div()
                    .when(chosen.is_empty(), |d| d.text_color(tokens.text_subtle))
                    .child(self.label(&label, cx)),
            )
            .child(
                Icon::new(IconName::ChevDown)
                    .size(metrics::ICON_SIZE_SM)
                    .color(colors.text_muted),
            );
        let popover = self.list_popover(ix, trigger, many, search, window, cx);
        if !many {
            return popover.into_any_element();
        }
        let drawn: Vec<(AnyElement, String)> = chosen
            .iter()
            .map(|o| (self.label(&o.label, cx), self.say(&o.label)))
            .collect();
        let chips = chosen.iter().zip(drawn).enumerate();
        let chips = chips.map(|(k, (o, (shown, spoken)))| {
            let id = SharedString::from(format!("app-form-remove-{ix}-{k}"));
            let remove = div()
                .id(id.clone())
                .debug_selector(move || id.to_string())
                .flex()
                .items_center()
                .rounded(metrics::radius_sm())
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .role(Role::Button)
                .aria_label(t!(l, "app-form-remove", item = spoken).into_owned())
                .child(
                    Icon::new(IconName::X)
                        .size(metrics::ICON_SIZE_SM)
                        .color(colors.text_muted),
                );
            let value = o.value.clone();
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_2)
                .px(metrics::SPACE_3)
                .py(metrics::SPACE_1)
                .rounded(metrics::radius_sm())
                .bg(tokens.bg_sunken)
                .text_size(metrics::font_size_sm())
                .child(shown)
                .child(on_activate(remove, cx, move |this, _, cx| {
                    this.choose(ix, &value, true, cx)
                }))
        });
        field_frame(false, colors, border)
            .debug_selector(move || format!("app-form-field-{ix}"))
            .flex_wrap()
            .gap(metrics::SPACE_2)
            .children(chips)
            // Takes the rest of the line, so the arrow sits at the field's end.
            .child(
                div()
                    .flex_1()
                    .min_w(metrics::LAYOUT_FIELD_MD)
                    .child(popover),
            )
            .into_any_element()
    }

    fn control(
        &self,
        ix: usize,
        theme: &themes::Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let colors = *theme.colors();
        let tokens = parla_tokens(theme);
        let l = i18n::gpui::localizer(cx);
        let f = &self.form.fields[ix];
        let error = self.error_for(ix);
        let border = field_border(error.is_some(), theme, &tokens);
        let name = accessible_name(
            &self.say(&field_name(&self.form.fields, ix, &l)),
            !f.optional,
            None,
            error.as_deref().map(|e| self.say(e)).as_deref(),
            &l,
        );
        match (&f.kind, &self.slots[ix]) {
            (FormFieldKind::Info(blocks), _) => {
                let text = RichText {
                    blocks: text_blocks(blocks).into(),
                };
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text)
                    .child(match &self.draw {
                        Some(draw) => draw(&text, ix, cx),
                        None => text.plain_text().into_any_element(),
                    })
                    .into_any_element()
            }
            (FormFieldKind::Unsupported, _) => div()
                .id(SharedString::from(format!("app-form-unsupported-{ix}")))
                .debug_selector(move || format!("app-form-unsupported-{ix}"))
                .role(Role::Label)
                .aria_label(t!(l, "app-form-unsupported").into_owned())
                .text_size(metrics::font_size_sm())
                .text_color(colors.text_muted)
                .child(t!(l, "app-form-unsupported").into_owned())
                .into_any_element(),
            (FormFieldKind::Text { format, .. }, Slot::Text(input)) => {
                field_frame(false, &colors, border)
                    .debug_selector(move || format!("app-form-field-{ix}"))
                    .gap(metrics::SPACE_3)
                    .when(*format == TextFormat::Link, |d| {
                        d.child(
                            Icon::new(IconName::Link)
                                .size(metrics::ICON_SIZE_SM)
                                .color(colors.text_muted),
                        )
                    })
                    .child(div().flex_1().min_w_0().child(input.clone()))
                    .into_any_element()
            }
            (FormFieldKind::Time { .. }, Slot::Time(input)) => {
                let focused = input.read(cx).focus_handle(cx).is_focused(window);
                crate::settings_controls::time_field(
                    SharedString::from(format!("app-form-field-{ix}")),
                    input.clone(),
                    focused,
                    &colors,
                    border,
                    crate::live_settings::code_font(cx),
                )
                .into_any_element()
            }
            (FormFieldKind::Radio { .. }, _) => self.toggles(ix, true, name, border, &colors, cx),
            (FormFieldKind::Checkboxes { .. }, _) => {
                self.toggles(ix, false, name, border, &colors, cx)
            }
            (FormFieldKind::Select { placeholder, .. }, _) => {
                let placeholder = placeholder.clone();
                self.list_field(
                    ix,
                    false,
                    placeholder.as_ref(),
                    name,
                    border,
                    &colors,
                    window,
                    cx,
                )
            }
            (FormFieldKind::MultiSelect { placeholder, .. }, _) => {
                let placeholder = placeholder.clone();
                self.list_field(
                    ix,
                    true,
                    placeholder.as_ref(),
                    name,
                    border,
                    &colors,
                    window,
                    cx,
                )
            }
            (
                FormFieldKind::Pick {
                    multiple,
                    placeholder,
                    ..
                },
                _,
            ) => {
                let (multiple, placeholder) = (*multiple, placeholder.clone());
                self.list_field(
                    ix,
                    multiple,
                    placeholder.as_ref(),
                    name,
                    border,
                    &colors,
                    window,
                    cx,
                )
            }
            (FormFieldKind::Date { .. }, Slot::Date(chosen)) => {
                self.date_field(ix, chosen.clone(), name, border, &colors, window, cx)
            }
            _ => div().into_any_element(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn date_field(
        &self,
        ix: usize,
        chosen: Option<Arc<str>>,
        name: String,
        border: gpui::Hsla,
        colors: &ThemeColors,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let l = i18n::gpui::localizer(cx);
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
        let this = cx.entity();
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
            .aria_label(accessible_name(&name, false, Some(&label), None, &l))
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
        .width(metrics::LAYOUT_POPOVER_SEND_LATER)
        .content(move |_, window, cx| {
            let popover = cx.entity();
            let this = this.clone();
            let pick: crate::month_picker::OnPick = std::rc::Rc::new(move |date, window, cx| {
                this.update(cx, |d, cx| {
                    d.slots[ix] = Slot::Date(Some(date.to_string().into()));
                    d.missing.retain(|(i, _)| *i != ix);
                    cx.notify();
                });
                popover.update(cx, |s, cx| s.dismiss(window, cx));
            });
            let picker = window.use_keyed_state(
                gpui::ElementId::NamedInteger("app-form-picker".into(), ix as u64),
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
}

impl Render for AppFormDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let fields: Vec<gpui::AnyElement> = (0..self.form.fields.len())
            .map(|ix| {
                let control = self.control(ix, &theme, window, cx);
                let f = &self.form.fields[ix];
                let error = self.error_for(ix);
                let info = matches!(f.kind, FormFieldKind::Info(_));
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_2)
                    .when(!info && !f.label.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .gap(metrics::SPACE_1)
                                .text_size(metrics::font_size_xs())
                                .font_weight(metrics::font_weight_semibold())
                                .text_color(colors.text_muted)
                                .child(self.label(&f.label, cx))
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
                                .child(self.label(&h, cx)),
                        )
                    })
                    .when_some(error, |d, e| {
                        d.child(
                            div()
                                .debug_selector(move || format!("app-form-error-{ix}"))
                                .text_size(metrics::font_size_xs())
                                .text_color(theme.status().error)
                                .child(e),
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
        let blocked = self.blocked();
        let title = self.label(&self.form.title, cx);
        let title_name: SharedString = self.say(&self.form.title).into();
        let close = self.label(&close_label, cx);
        let close_name = self.say(&close_label);
        let submit = self.label(&submit_label, cx);
        let submit_name = self.say(&submit_label);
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
            .border(metrics::border_width_hairline())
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
            .when(blocked, |d| {
                d.child(
                    div()
                        .id("app-form-blocked")
                        .debug_selector(|| "app-form-blocked".into())
                        .role(Role::Label)
                        .aria_label(t!(l, "app-form-blocked").into_owned())
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text)
                        .child(t!(l, "app-form-blocked").into_owned()),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(metrics::SPACE_4)
                    .justify_end()
                    .child(on_activate(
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
                    .child(on_activate(
                        dialog_button(
                            "app-form-submit",
                            submit_name,
                            submit,
                            ButtonKind::Primary,
                            !submitting && !blocked,
                            &colors,
                        ),
                        cx,
                        |this, _, cx| this.submit(cx),
                    )),
            )
    }
}
