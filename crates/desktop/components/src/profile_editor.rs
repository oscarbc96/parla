//! The "Edit profile" dialog: full name, display name, title, pronouns and
//! the workspace's custom fields, prefilled from the own profile. Save sends
//! only what changed. The dialog stays open while the save is in flight (Save
//! reads "Saving..."), closes when it settles, and on a failure stays open
//! with the typed values and an error line.

use std::sync::Arc;

use domain::{ProfileEdit, ProfileFieldDef};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Subscription, Window, div, prelude::*,
};
use themes::ActiveTheme as _;

use crate::controls::ButtonKind;
use crate::profile_panel::ProfileSource;
use crate::text_input::TextInput;

/// Key context of the dialog.
pub const KEY_CONTEXT: &str = "ProfileEditor";

#[derive(Clone, Debug, PartialEq)]
pub enum ProfileEditorEvent {
    /// Save these changes (never empty: an unchanged save is a cancel).
    Save(ProfileEdit),
    Cancel,
}

/// One input of the dialog, for [`ProfileEditor::set_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorField {
    RealName,
    DisplayName,
    Title,
    Pronouns,
    /// The `n`th custom field, in the workspace's order.
    Custom(usize),
}

struct CustomField {
    id: Arc<str>,
    /// The element id and test selector of its row.
    sel: SharedString,
    label: SharedString,
    hint: SharedString,
    input: Entity<TextInput>,
    initial: String,
}

/// The values the inputs started with (trimmed), to find what changed.
#[derive(Default)]
struct Initial {
    real_name: String,
    display_name: String,
    title: String,
    pronouns: String,
}

/// What the dialog shows beyond its inputs; a change of it redraws.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Shown {
    fields_built: bool,
    fields_failed: bool,
    saving: bool,
    failed: bool,
}

/// The fixed texts, looked up once at construction.
struct Texts {
    title: SharedString,
    real_name: SharedString,
    display_name: SharedString,
    display_hint: SharedString,
    title_field: SharedString,
    pronouns: SharedString,
    loading: SharedString,
    fields_failed: SharedString,
    save_failed: SharedString,
    saving: SharedString,
    save: String,
    cancel: String,
    close: String,
}

pub struct ProfileEditor<S: ProfileSource + 'static> {
    session: Entity<S>,
    focus: FocusHandle,
    real_name: Entity<TextInput>,
    display_name: Entity<TextInput>,
    title: Entity<TextInput>,
    pronouns: Entity<TextInput>,
    initial: Initial,
    custom: Vec<CustomField>,
    custom_built: bool,
    texts: Texts,
    /// Save was pressed and its answer is awaited.
    submitted: bool,
    /// The save was seen in flight (it may start a tick after the press).
    seen_saving: bool,
    /// The last save failed.
    failed: bool,
    shown: Shown,
    _sub: Subscription,
}

impl<S: ProfileSource + 'static> EventEmitter<ProfileEditorEvent> for ProfileEditor<S> {}

impl<S: ProfileSource + 'static> Focusable for ProfileEditor<S> {
    /// The first field, so opening the dialog puts the caret in it.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.real_name.read(cx).focus_handle(cx)
    }
}

fn input<T: 'static>(label: String, value: &str, cx: &mut Context<T>) -> Entity<TextInput> {
    let e = cx.new(TextInput::new);
    e.update(cx, |t, cx| {
        t.set_single_line(true);
        t.set_tab_stop(true);
        t.set_aria_label(label);
        t.set_text(value, cx);
    });
    e
}

impl<S: ProfileSource + 'static> ProfileEditor<S> {
    /// Opens the editor on the signed-in user's profile and asks the session
    /// for the custom field definitions.
    pub fn new(session: Entity<S>, cx: &mut Context<Self>) -> Self {
        let l = i18n::gpui::localizer(cx);
        let p = session.read(cx).own_profile().cloned();
        let text = |s: Option<&str>| s.unwrap_or("").trim().to_string();
        let initial = Initial {
            real_name: text(p.as_ref().map(|p| &*p.real_name)),
            display_name: text(p.as_ref().map(|p| &*p.own_display_name)),
            title: text(p.as_ref().and_then(|p| p.title.as_deref())),
            pronouns: text(p.as_ref().and_then(|p| p.pronouns.as_deref())),
        };
        let s = |k: String| SharedString::from(k);
        let texts = Texts {
            title: s(t!(l, "profile-editor-title").into_owned()),
            real_name: s(t!(l, "profile-editor-real-name").into_owned()),
            display_name: s(t!(l, "profile-editor-display-name").into_owned()),
            display_hint: s(t!(l, "profile-editor-display-name-hint").into_owned()),
            title_field: s(t!(l, "profile-editor-title-field").into_owned()),
            pronouns: s(t!(l, "profile-editor-pronouns").into_owned()),
            loading: s(t!(l, "profile-editor-fields-loading").into_owned()),
            fields_failed: s(t!(l, "profile-editor-fields-failed").into_owned()),
            save_failed: s(t!(l, "profile-save-failed").into_owned()),
            saving: s(t!(l, "profile-editor-saving").into_owned()),
            save: t!(l, "profile-editor-save").into_owned(),
            cancel: t!(l, "profile-editor-cancel").into_owned(),
            close: t!(l, "profile-editor-close").into_owned(),
        };
        let real_name = input(texts.real_name.to_string(), &initial.real_name, cx);
        let display_name = input(texts.display_name.to_string(), &initial.display_name, cx);
        let title = input(texts.title_field.to_string(), &initial.title, cx);
        let pronouns = input(texts.pronouns.to_string(), &initial.pronouns, cx);
        let sub = cx.observe(&session, |this, _, cx| this.on_session(cx));
        session.update(cx, |s, cx| s.edit_profile(cx));
        let mut this = Self {
            session,
            focus: cx.focus_handle(),
            real_name,
            display_name,
            title,
            pronouns,
            initial,
            custom: Vec::new(),
            custom_built: false,
            texts,
            submitted: false,
            seen_saving: false,
            failed: false,
            shown: Shown::default(),
            _sub: sub,
        };
        this.build_custom(cx);
        this.shown = this.shown_now(cx);
        this
    }

    fn shown_now(&self, cx: &App) -> Shown {
        Shown {
            fields_built: self.custom_built,
            fields_failed: !self.custom_built && self.session.read(cx).profile_field_defs_failed(),
            saving: self.submitted,
            failed: self.failed,
        }
    }

    /// The session changed: builds the custom inputs once their definitions
    /// are in, follows the save to its answer, and redraws only when what
    /// the dialog shows changed.
    fn on_session(&mut self, cx: &mut Context<Self>) {
        self.build_custom(cx);
        if self.submitted {
            let s = self.session.read(cx);
            if s.profile_saving() {
                self.seen_saving = true;
            } else if self.seen_saving {
                let failed = s.profile_write_failed() == Some(domain::ProfileWriteKind::Save);
                self.seen_saving = false;
                self.submitted = false;
                if failed {
                    self.failed = true;
                } else {
                    cx.emit(ProfileEditorEvent::Cancel);
                    return;
                }
            }
        }
        let now = self.shown_now(cx);
        if now != self.shown {
            self.shown = now;
            cx.notify();
        }
    }

    /// Adds one input per custom field definition, once they are loaded.
    fn build_custom(&mut self, cx: &mut Context<Self>) {
        if self.custom_built {
            return;
        }
        let s = self.session.read(cx);
        let Some(defs) = s.profile_field_defs() else {
            return;
        };
        let defs: Vec<ProfileFieldDef> = defs.to_vec();
        let profile = s.own_profile().cloned();
        self.custom_built = true;
        self.custom = defs
            .into_iter()
            .enumerate()
            .map(|(i, d)| {
                let initial = profile
                    .as_ref()
                    .and_then(|p| p.fields.iter().find(|f| f.id == d.id))
                    .map(|f| f.value.trim().to_string())
                    .unwrap_or_default();
                let sel = SharedString::from(format!("profile-editor-custom-{i}"));
                CustomField {
                    sel,
                    input: input(d.label.to_string(), &initial, cx),
                    label: d.label.to_string().into(),
                    hint: d.hint.to_string().into(),
                    id: d.id,
                    initial,
                }
            })
            .collect();
    }

    /// How many custom field inputs are shown.
    pub fn custom_count(&self) -> usize {
        self.custom.len()
    }

    /// Types `text` into `field` (replacing what it holds).
    pub fn set_text(&mut self, field: EditorField, text: &str, cx: &mut Context<Self>) {
        let input = match field {
            EditorField::RealName => &self.real_name,
            EditorField::DisplayName => &self.display_name,
            EditorField::Title => &self.title,
            EditorField::Pronouns => &self.pronouns,
            EditorField::Custom(i) => match self.custom.get(i) {
                Some(c) => &c.input,
                None => return,
            },
        };
        input.update(cx, |t, cx| t.set_text(text, cx));
    }

    /// The changed values only (trimmed); an emptied field is `Some("")`.
    pub fn edit(&self, cx: &App) -> ProfileEdit {
        let now = |i: &Entity<TextInput>| i.read(cx).text().trim().to_string();
        let changed = |now: String, was: &str| (now != was).then(|| Arc::<str>::from(now));
        ProfileEdit {
            real_name: changed(now(&self.real_name), &self.initial.real_name),
            display_name: changed(now(&self.display_name), &self.initial.display_name),
            title: changed(now(&self.title), &self.initial.title),
            pronouns: changed(now(&self.pronouns), &self.initial.pronouns),
            fields: self
                .custom
                .iter()
                .filter_map(|c| Some((c.id.clone(), changed(now(&c.input), &c.initial)?)))
                .collect(),
        }
    }

    /// Saves the changes; with none it only closes.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if self.submitted {
            return;
        }
        let e = self.edit(cx);
        if e == ProfileEdit::default() {
            cx.emit(ProfileEditorEvent::Cancel);
        } else {
            self.submitted = true;
            self.seen_saving = false;
            self.failed = false;
            self.shown = self.shown_now(cx);
            cx.notify();
            cx.emit(ProfileEditorEvent::Save(e));
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(ProfileEditorEvent::Cancel);
    }
}

impl<S: ProfileSource + 'static> Render for ProfileEditor<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let max_h = (window.viewport_size().height
            - themes::metrics::LAYOUT_DIALOG_TOP
            - themes::metrics::SPACE_9)
            .max(themes::metrics::LAYOUT_DIALOG_TOP);
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let this = cx.entity();

        // A label over a framed input, with an optional helper line.
        let field = |id: &SharedString,
                     label: SharedString,
                     hint: Option<SharedString>,
                     input: &Entity<TextInput>,
                     window: &Window,
                     cx: &App| {
            let focused = input.read(cx).focus_handle(cx).is_focused(window);
            let sel = id.clone();
            div()
                .id(id.clone())
                .flex()
                .flex_col()
                .gap(themes::metrics::SPACE_2)
                .child(
                    div()
                        .text_size(themes::metrics::font_size_xs())
                        .font_weight(themes::metrics::font_weight_semibold())
                        .text_color(colors.text_muted)
                        .child(label),
                )
                .child(
                    crate::controls::field_frame(focused, &colors, tokens.border_control)
                        .debug_selector(move || sel.to_string())
                        .child(div().flex_1().min_w_0().child(input.clone())),
                )
                .children(hint.filter(|h| !h.is_empty()).map(|h| {
                    div()
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(h)
                }))
        };

        let mut fields = div()
            .flex()
            .flex_col()
            .gap(themes::metrics::SPACE_5)
            .px(themes::metrics::SPACE_7)
            .py(themes::metrics::SPACE_5)
            .child(field(
                &"profile-editor-real-name".into(),
                self.texts.real_name.clone(),
                None,
                &self.real_name,
                window,
                cx,
            ))
            .child(field(
                &"profile-editor-display-name".into(),
                self.texts.display_name.clone(),
                Some(self.texts.display_hint.clone()),
                &self.display_name,
                window,
                cx,
            ))
            .child(field(
                &"profile-editor-title-field".into(),
                self.texts.title_field.clone(),
                None,
                &self.title,
                window,
                cx,
            ))
            .child(field(
                &"profile-editor-pronouns".into(),
                self.texts.pronouns.clone(),
                None,
                &self.pronouns,
                window,
                cx,
            ));
        for c in &self.custom {
            fields = fields.child(field(
                &c.sel,
                c.label.clone(),
                Some(c.hint.clone()),
                &c.input,
                window,
                cx,
            ));
        }
        if !self.custom_built {
            let (id, text) = if self.shown.fields_failed {
                ("profile-editor-fields-failed", &self.texts.fields_failed)
            } else {
                ("profile-editor-fields-loading", &self.texts.loading)
            };
            fields = fields.child(
                div()
                    .id(id)
                    .debug_selector(move || id.to_string())
                    .role(gpui::Role::Status)
                    .text_size(themes::metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(text.clone()),
            );
        }
        let saving = self.submitted;

        let button = |id: &'static str, label: String, kind: ButtonKind, enabled: bool| {
            crate::controls::no_focus_on_click(
                crate::controls::button(id, label, kind, enabled, &colors)
                    .debug_selector(move || id.to_string()),
            )
        };
        let v = this.clone();
        div()
            .id("profile-editor")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .role(gpui::Role::Dialog)
            .aria_label(self.texts.title.clone())
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" => this.cancel(cx),
                    "enter" => this.save(cx),
                    _ => {}
                }
            }))
            .flex()
            .flex_col()
            .max_h(max_h)
            .bg(colors.elevated_surface_background)
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .rounded(themes::metrics::radius_lg())
            .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
            .text_color(colors.text)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(themes::metrics::SPACE_4)
                    .pt(themes::metrics::SPACE_7)
                    .px(themes::metrics::SPACE_7)
                    .pb(themes::metrics::SPACE_5)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(themes::metrics::font_weight_semibold())
                            .text_size(themes::metrics::font_size_2xl())
                            .child(self.texts.title.clone()),
                    )
                    .child(
                        crate::controls::icon_button(
                            "profile-editor-close",
                            crate::icon::IconName::X,
                            self.texts.close.clone(),
                            &colors,
                            move |_, cx| v.update(cx, |d, cx| d.cancel(cx)),
                        )
                        .debug_selector(|| "profile-editor-close".into()),
                    ),
            )
            .child(
                div()
                    .id("profile-editor-body")
                    .debug_selector(|| "profile-editor-body".into())
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(fields),
            )
            .children(self.failed.then(|| {
                div()
                    .id("profile-editor-save-failed")
                    .debug_selector(|| "profile-editor-save-failed".into())
                    .role(gpui::Role::Status)
                    .flex_none()
                    .px(themes::metrics::SPACE_7)
                    .pb(themes::metrics::SPACE_4)
                    .text_size(themes::metrics::font_size_sm())
                    .text_color(theme.status().error)
                    .child(self.texts.save_failed.clone())
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_end()
                    .gap(themes::metrics::SPACE_4)
                    .px(themes::metrics::SPACE_7)
                    .py(themes::metrics::SPACE_5)
                    .bg(tokens.bg_sunken)
                    .border_t(themes::metrics::border_width_hairline())
                    .border_color(colors.border)
                    .rounded_b(themes::metrics::radius_lg())
                    .child(crate::controls::on_activate(
                        button(
                            "profile-editor-cancel",
                            self.texts.cancel.clone(),
                            ButtonKind::Secondary,
                            true,
                        ),
                        cx,
                        |d, _, cx| d.cancel(cx),
                    ))
                    .child(crate::controls::on_activate(
                        button(
                            "profile-editor-save",
                            if saving {
                                self.texts.saving.to_string()
                            } else {
                                self.texts.save.clone()
                            },
                            ButtonKind::Primary,
                            !saving,
                        ),
                        cx,
                        |d, _, cx| d.save(cx),
                    )),
            )
    }
}
