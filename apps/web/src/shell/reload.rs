//! Reload, asked from the new version's offer: the page is loaded again only
//! when nothing is lost without the user knowing. The open composer's draft is
//! written first; a thread reply, an edit or a staged file is named.

use gpui::App;

use super::*;
use crate::update;

/// The open composer's draft, where it says something about the stored one.
type OpenDraft = Option<(ConversationId, domain::ComposedText)>;

impl Shell {
    /// `written` is what the store just took; anything typed or started since
    /// is looked at again, so this ends in a reload only when all still holds.
    pub(super) fn reload_asked(
        &mut self,
        anyway: bool,
        written: Option<OpenDraft>,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).call_state().active().is_some() {
            update::withdraw(cx);
            return;
        }
        let open: OpenDraft = self.pane.as_ref().and_then(|p| {
            let text = p.composer.read(cx).draft_text(cx);
            (p.shown_draft || !text.text.trim().is_empty()).then(|| (p.conversation.clone(), text))
        });
        // Judged only after the writes, refused ones tried again included.
        if written.as_ref() == Some(&open) {
            if !anyway {
                let (unsent, files) = self.would_lose(open.as_ref(), cx);
                if unsent || files {
                    update::warn(self.session.downgrade(), unsent, files, cx);
                    return;
                }
            }
            update::reload(cx);
            return;
        }
        let saved = self
            .session
            .update(cx, |s, cx| s.save_draft_now(open.clone(), cx));
        cx.spawn(async move |this, cx| {
            let taken = saved.await;
            this.update(cx, |this, cx| {
                if taken {
                    this.reload_asked(anyway, Some(open), cx);
                } else if this.session.read(cx).call_state().active().is_some() {
                    // Offered again when the call ends.
                    update::withdraw(cx);
                } else {
                    update::not_saved(this.session.downgrade(), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Whether unsent text, and whether staged files, go with the page.
    fn would_lose(
        &self,
        open: Option<&(ConversationId, domain::ComposedText)>,
        cx: &App,
    ) -> (bool, bool) {
        let session = self.session.read(cx);
        let thread = self.thread.as_ref().map(|t| t.panel.read(cx));
        let replying = thread.is_some_and(|p| {
            let c = p.composer().read(cx);
            c.editing().is_some() || !c.draft_text(cx).text.trim().is_empty()
        });
        let editing = self
            .pane
            .as_ref()
            .is_some_and(|p| p.composer.read(cx).editing().is_some());
        let memory_only =
            !session.durable() && open.is_some_and(|(_, t)| !t.text.trim().is_empty());
        let unsent = replying
            || editing
            || memory_only
            || session.holds_failed_writes()
            || session.holds_unsent_text(thread.map(|p| p.root()));
        (unsent, session.has_staged_files())
    }
}
