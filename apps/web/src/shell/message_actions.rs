//! What the timeline asks of the window for one's own messages: the delete
//! confirmation over the window and the editor in the row.

use components::inline_editor::{InlineEditEvent, InlineEditor};
use components::{ConfirmDialog, ConfirmEvent, TimelineSource as _};
use domain::MessageId;
use gpui::Focusable as _;

use super::*;

/// The open "Delete message?" dialog.
pub(super) struct DeleteConfirm {
    dialog: Entity<ConfirmDialog>,
    _sub: Subscription,
}

impl Shell {
    /// What the timeline asks of the window. Each event is named so that a
    /// new one cannot pass unseen.
    pub(super) fn on_timeline_event(
        &mut self,
        ev: &TimelineEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.answer(ev, window, cx);
    }

    fn answer(&mut self, ev: &TimelineEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TimelineEvent::EditRequested { id, text } => {
                self.start_edit(id.clone(), text, window, cx)
            }
            TimelineEvent::DeleteRequested { id, text } => {
                self.open_delete(id.clone(), text.clone(), window, cx)
            }
            TimelineEvent::DeleteCancelled => self.close_delete(false, window, cx),
            TimelineEvent::OpenThread(root) => self.open_thread(root.clone(), window, cx),
            TimelineEvent::OpenInNewWindow(_) => {}
        }
    }

    /// The delete confirmation, while it is open.
    pub fn delete_dialog(&self) -> Option<&Entity<ConfirmDialog>> {
        self.delete.as_ref().map(|d| &d.dialog)
    }

    /// The timeline of the open conversation.
    pub fn timeline(&self) -> Option<&Entity<Timeline<WebSession>>> {
        self.pane.as_ref().map(|p| &p.timeline)
    }

    fn open_delete(
        &mut self,
        id: MessageId,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.delete.is_some() {
            return;
        }
        let Some(timeline) = self.timeline().cloned() else {
            return;
        };
        let l = i18n::gpui::localizer(cx);
        let say = |t: i18n::LocalizedText| l.text(&t).into_owned();
        let card = timeline.read(cx).message_preview(&id, &l, cx);
        let body = match card.as_ref().and_then(|c| c.channel.clone()) {
            Some(channel) => l
                .text(
                    &i18n::LocalizedText::new("web", "delete-message-body")
                        .with("channel", channel.to_string()),
                )
                .into_owned(),
            None => say(i18n::LocalizedText::new(
                "web",
                "delete-message-body-conversation",
            )),
        };
        let (title, ok) = (
            say(i18n::LocalizedText::new("web", "delete-message-title")),
            say(i18n::LocalizedText::new("web", "delete-message-confirm")),
        );
        let dialog = cx.new(|cx| {
            let d = ConfirmDialog::new(title, body, ok, cx)
                .danger(true)
                .preview(text)
                .delete_confirms();
            match card {
                Some(card) => d.message_preview(card),
                None => d,
            }
        });
        let focus = dialog.read(cx).confirm_focus();
        let sub = cx.subscribe_in(&dialog, window, |this, _, ev: &ConfirmEvent, window, cx| {
            this.close_delete(*ev == ConfirmEvent::Confirm, window, cx)
        });
        self.set_overlay(Some((dialog.clone().into(), focus)), window, cx);
        self.delete = Some(DeleteConfirm { dialog, _sub: sub });
    }

    /// Answers the confirmation, if open: Delete runs the timeline's delete
    /// for the message that is still waiting for it; anything else keeps it.
    pub(super) fn close_delete(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.delete.take().is_none() {
            return;
        }
        self.set_overlay(None, window, cx);
        if let Some(t) = self.timeline().cloned() {
            t.update(cx, |t, cx| {
                if confirmed {
                    t.confirm_delete(cx);
                } else {
                    t.cancel_delete(cx);
                }
            });
            let h = t.read(cx).focus_handle(cx);
            window.focus(&h, cx);
        }
    }

    /// Opens the editor in the row of `id`; Enter saves, Escape leaves it.
    pub(super) fn start_edit(
        &mut self,
        id: MessageId,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((timeline, composer)) = self
            .pane
            .as_ref()
            .map(|p| (p.timeline.clone(), p.composer.clone()))
        else {
            return;
        };
        let session = self.session.clone();
        let composed = session.read(cx).decode(text);
        let editor = cx.new(|cx| InlineEditor::new(id, &composed, cx));
        // The timeline owns the editor: the subscription holds the views
        // weakly, or the two would keep each other alive.
        let (t, composer, session) = (
            timeline.downgrade(),
            composer.downgrade(),
            session.downgrade(),
        );
        cx.subscribe_in(
            &editor,
            window,
            move |_, _, ev: &InlineEditEvent, window, cx| {
                if let InlineEditEvent::Save { id, body } = ev {
                    session
                        .update(cx, |s, cx| {
                            let text = s.encode(body);
                            s.edit(id.clone(), text, cx)
                        })
                        .ok();
                }
                if matches!(ev, InlineEditEvent::Save { .. } | InlineEditEvent::Cancel) {
                    t.update(cx, |t, cx| t.set_inline_editor(None, cx)).ok();
                    if let Ok(h) = composer.read_with(cx, |c, cx| c.focus_handle(cx)) {
                        window.focus(&h, cx);
                    }
                }
            },
        )
        .detach();
        timeline.update(cx, |t, cx| t.set_inline_editor(Some(editor.clone()), cx));
        let h = editor.read(cx).focus_handle(cx);
        window.focus(&h, cx);
    }
}
