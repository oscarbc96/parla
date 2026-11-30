//! The inline message editor (board MessageStates): the message being edited
//! is rewritten in place, in a framed field inside its row, with "esc to
//! cancel · enter to save" and Cancel / Save buttons under it.
//!
//! The editor only holds the text; the host turns [`InlineEditEvent::Save`]
//! into the provider's markup and sends the edit.

use domain::{ComposedText, MessageId};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Render, Subscription,
    Window, div, prelude::*,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::controls::{ButtonKind, button_small, on_activate};
use crate::text_input::{TextInput, TextInputEvent};

#[derive(Clone, Debug, PartialEq)]
pub enum InlineEditEvent {
    /// Save `body` as the message's new text (trimmed, never empty, and
    /// different from what the message said).
    Save { id: MessageId, body: ComposedText },
    /// Leave the message as it is.
    Cancel,
    /// The text changed: the row may have grown or shrunk.
    Resized,
}

pub struct InlineEditor {
    id: MessageId,
    input: Entity<TextInput>,
    /// The text the edit started from, trimmed: saving it unchanged cancels.
    original: Option<ComposedText>,
    send_key: settings::SendKey,
    hint: crate::keycap::Glyphs,
    _sub: Subscription,
}

impl EventEmitter<InlineEditEvent> for InlineEditor {}

impl Focusable for InlineEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl InlineEditor {
    /// Opens the editor on message `id` with its current text.
    pub fn new(id: MessageId, text: &ComposedText, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_composed(&text.text, &text.spans, cx);
            i
        });
        let sub = cx.subscribe(&input, |_, _, _: &TextInputEvent, cx| {
            cx.emit(InlineEditEvent::Resized);
            cx.notify();
        });
        let send_key = cx
            .try_global::<settings::SettingsStore>()
            .map_or(settings::SendKey::Enter, |s| s.current().send_key);
        let save = match send_key {
            settings::SendKey::Enter => t!(cx, "composer-key-enter").into_owned(),
            settings::SendKey::CmdEnter if cfg!(target_os = "macos") => {
                t!(cx, "composer-key-cmd-enter-mac").into_owned()
            }
            settings::SendKey::CmdEnter => t!(cx, "composer-key-cmd-enter").into_owned(),
        };
        let hint = crate::keycap::Glyphs::new(
            t!(cx, "composer-edit-key-hint", save = save.as_str()).into_owned(),
            cx,
        );
        Self {
            id,
            input,
            original: crate::composer::trimmed_body(text),
            send_key,
            hint,
            _sub: sub,
        }
    }

    /// The message being edited.
    pub fn message(&self) -> &MessageId {
        &self.id
    }

    /// The text in the field, as typed.
    pub fn text<'a>(&self, cx: &'a App) -> &'a str {
        self.input.read(cx).text()
    }

    /// The field, for tests and hosts that type into it.
    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }

    /// Saves the text: an empty or unchanged text cancels instead.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        let i = self.input.read(cx);
        let composed = ComposedText::new(i.text(), i.spans().to_vec());
        match crate::composer::trimmed_body(&composed) {
            Some(body) if Some(&body) != self.original.as_ref() => {
                cx.emit(InlineEditEvent::Save {
                    id: self.id.clone(),
                    body,
                });
            }
            _ => cx.emit(InlineEditEvent::Cancel),
        }
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        cx.emit(InlineEditEvent::Cancel);
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if k.key == "escape" {
            cx.stop_propagation();
            self.cancel(cx);
            return;
        }
        if k.key != "enter" || ev.is_held {
            return;
        }
        let m = &k.modifiers;
        let saves = match self.send_key {
            settings::SendKey::Enter => !m.shift && !m.platform && !m.control && !m.alt,
            settings::SendKey::CmdEnter => m.platform || m.control,
        };
        cx.stop_propagation();
        if saves {
            self.save(cx);
        } else {
            self.input.update(cx, |i, cx| i.replace_selection("\n", cx));
        }
    }
}

impl Render for InlineEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        div()
            .id("inline-editor")
            .debug_selector(|| "inline-editor".into())
            .capture_key_down(cx.listener(Self::on_key))
            .w_full()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_3)
            .pt(metrics::SPACE_2)
            .child(
                div()
                    .debug_selector(|| "inline-editor-field".into())
                    .w_full()
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_4)
                    .rounded(metrics::RADIUS_CONTROL_LG)
                    .border(metrics::LAYOUT_EDIT_BORDER)
                    .border_color(colors.border_focused)
                    .bg(colors.surface_background)
                    .text_color(colors.text)
                    .child(self.input.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .child(
                        self.hint
                            .capped_row(colors.border, tokens.text_subtle)
                            .flex_1()
                            .min_w_0()
                            .text_size(metrics::FONT_SIZE_XS),
                    )
                    .child(on_activate(
                        button_small(
                            "inline-edit-cancel",
                            t!(l, "channel-cancel").into_owned(),
                            ButtonKind::Secondary,
                            &colors,
                        )
                        .debug_selector(|| "inline-edit-cancel".into()),
                        cx,
                        |this, _, cx| this.cancel(cx),
                    ))
                    .child(on_activate(
                        button_small(
                            "inline-edit-save",
                            t!(l, "inline-edit-save").into_owned(),
                            ButtonKind::Primary,
                            &colors,
                        )
                        .debug_selector(|| "inline-edit-save".into()),
                        cx,
                        |this, _, cx| this.save(cx),
                    )),
            )
    }
}
