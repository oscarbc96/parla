//! What the timeline asks of the window for one's own messages: the delete
//! confirmation over the window and the edit, which goes to the composer.

use components::{ConfirmDialog, ConfirmEvent};
use domain::MessageId;
use gpui::Focusable as _;

use super::*;

/// The open "Delete message?" dialog, or an app control's question.
pub(super) struct DeleteConfirm {
    dialog: Entity<ConfirmDialog>,
    /// The question is an app control's.
    control: bool,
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
            // The message goes into the composer, which marks it in the timeline.
            TimelineEvent::EditRequested { .. } => {
                let Some(composer) = self.pane.as_ref().map(|p| p.composer.clone()) else {
                    return;
                };
                composer.update(cx, |c, cx| c.handle_timeline_event(ev, cx));
                let h = composer.read(cx).focus_handle(cx);
                window.focus(&h, cx);
            }
            TimelineEvent::DeleteRequested { id, text } => {
                self.open_delete(id.clone(), text.clone(), window, cx)
            }
            TimelineEvent::DeleteFileRequested { name, .. } => {
                self.open_delete_file(name.clone(), window, cx)
            }
            TimelineEvent::ControlConfirmRequested { confirm, danger } => {
                self.open_control_confirm(confirm, *danger, window, cx)
            }
            TimelineEvent::DeleteCancelled => self.close_delete(false, window, cx),
            TimelineEvent::OpenThread(root) => self.open_thread(root.clone(), window, cx),
            TimelineEvent::OpenInNewWindow(_) => {}
            // Not offered: the browser timelines are no split host.
            TimelineEvent::OpenThreadInSplit(_) => {}
            // The browser app has no forward dialog yet; its sessions do not offer the action.
            TimelineEvent::ForwardRequested { .. } => {}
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
        self.delete = Some(DeleteConfirm {
            dialog,
            control: false,
            _sub: sub,
        });
    }

    /// The "Delete file?" dialog; the timeline knows which file it is, so
    /// `close_delete` answers it like a message delete.
    fn open_delete_file(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.delete.is_some() {
            return;
        }
        let l = i18n::gpui::localizer(cx);
        let dialog = cx.new(|cx| ConfirmDialog::delete_file(&name, &l, cx));
        let focus = dialog.read(cx).confirm_focus();
        let sub = cx.subscribe_in(&dialog, window, |this, _, ev: &ConfirmEvent, window, cx| {
            this.close_delete(*ev == ConfirmEvent::Confirm, window, cx)
        });
        self.set_overlay(Some((dialog.clone().into(), focus)), window, cx);
        self.delete = Some(DeleteConfirm {
            dialog,
            control: false,
            _sub: sub,
        });
    }

    fn open_control_confirm(
        &mut self,
        question: &domain::ControlConfirm,
        danger: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.delete.is_some() {
            if let Some(t) = self.timeline().cloned() {
                t.update(cx, |t, _| t.cancel_control());
            }
            return;
        }
        let l = i18n::gpui::localizer(cx);
        let dialog = cx.new(|cx| ConfirmDialog::app_control(question, danger, &l, cx));
        let focus = dialog.read(cx).confirm_focus();
        let sub = cx.subscribe_in(&dialog, window, |this, _, ev: &ConfirmEvent, window, cx| {
            this.close_delete(*ev == ConfirmEvent::Confirm, window, cx)
        });
        self.set_overlay(Some((dialog.clone().into(), focus)), window, cx);
        self.delete = Some(DeleteConfirm {
            dialog,
            control: true,
            _sub: sub,
        });
    }

    /// Answers the confirmation, if open: Delete runs the timeline's delete
    /// for the message that is still waiting for it; anything else keeps it.
    pub(super) fn close_delete(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(asked) = self.delete.take() else {
            return;
        };
        self.set_overlay(None, window, cx);
        if let Some(t) = self.timeline().cloned() {
            t.update(cx, |t, cx| match (asked.control, confirmed) {
                (true, true) => t.confirm_control(window, cx),
                (true, false) => t.cancel_control(),
                (false, true) => t.confirm_delete(cx),
                (false, false) => t.cancel_delete(cx),
            });
            let h = t.read(cx).focus_handle(cx);
            window.focus(&h, cx);
        }
    }
}
