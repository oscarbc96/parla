//! Reload, asked from the new version's offer: the page is loaded again only
//! when nothing is lost without the user knowing. The open composer's draft is
//! written first; a thread reply, an edit or a staged file is named. It waits
//! for the store at most [`SAVE_WAIT`].

use std::time::Duration;

use futures::future::{BoxFuture, Either, select};

use gpui::App;

use super::*;
use crate::update;

/// The open composer's draft, where it says something about the stored one.
type OpenDraft = Option<(ConversationId, domain::ComposedText)>;

/// How long one click on Reload waits for the store.
const SAVE_WAIT: Duration = Duration::from_secs(5);

impl Shell {
    /// One click on Reload, or on Reload anyway: rounds of writing until
    /// nothing is left to wait for, under one deadline.
    pub(super) fn reload_asked(&mut self, anyway: bool, cx: &mut Context<Self>) {
        if anyway && self.reload_stalled {
            // Accepted already: the draft is handed over, not waited for.
            if let Some((_, saved)) = self.reload_step(anyway, None, cx) {
                drop(saved);
                update::reload(cx);
            }
            return;
        }
        self.reload_stalled = false;
        let mut deadline = cx.background_executor().timer(SAVE_WAIT);
        self.reload_wait = Some(cx.spawn(async move |this, cx| {
            let mut written = None;
            loop {
                let step = this.update(cx, |this, cx| {
                    this.reload_step(anyway, written.as_ref(), cx)
                });
                let Ok(Some((open, saved))) = step else {
                    return;
                };
                match select(saved, &mut deadline).await {
                    Either::Left((true, _)) => written = Some(open),
                    Either::Left((false, _)) => {
                        this.update(cx, |this, cx| this.not_saved(cx)).ok();
                        return;
                    }
                    Either::Right(_) => {
                        this.update(cx, |this, cx| this.save_stalled(anyway, cx))
                            .ok();
                        return;
                    }
                }
            }
        }));
    }

    /// `written` is what the store just took. Ends here (reloads, warns or
    /// withdraws), or answers the draft to write and the wait for it: something
    /// typed or started since is looked at again.
    fn reload_step(
        &mut self,
        anyway: bool,
        written: Option<&OpenDraft>,
        cx: &mut Context<Self>,
    ) -> Option<(OpenDraft, BoxFuture<'static, bool>)> {
        if self.session.read(cx).call_state().active().is_some() {
            update::withdraw(cx);
            return None;
        }
        let open: OpenDraft = self.pane.as_ref().and_then(|p| {
            let text = p.composer.read(cx).draft_text(cx);
            (p.shown_draft || !text.text.trim().is_empty()).then(|| (p.conversation.clone(), text))
        });
        // Judged only after the writes, refused ones tried again included. On
        // its own the page goes only with nothing queued or in flight.
        if written == Some(&open) && (anyway || !self.session.read(cx).holds_unsettled_writes()) {
            if !anyway {
                let (unsent, files) = self.would_lose(open.as_ref(), cx);
                if unsent || files {
                    update::warn(self.session.downgrade(), unsent, files, cx);
                    return None;
                }
            }
            update::reload(cx);
            return None;
        }
        let saved = self
            .session
            .update(cx, |s, cx| s.save_draft_now(open.clone(), cx));
        Some((open, saved))
    }

    fn not_saved(&mut self, cx: &mut Context<Self>) {
        if self.session.read(cx).call_state().active().is_some() {
            // Offered again when the call ends.
            update::withdraw(cx);
        } else {
            update::not_saved(self.session.downgrade(), cx);
        }
    }

    /// The store did not answer in time: that counts as not saved.
    fn save_stalled(&mut self, anyway: bool, cx: &mut Context<Self>) {
        if self.session.read(cx).call_state().active().is_some() {
            update::withdraw(cx);
        } else if anyway {
            update::reload(cx);
        } else {
            self.reload_stalled = true;
            let files = self.session.read(cx).has_staged_files();
            update::warn(self.session.downgrade(), true, files, cx);
        }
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
