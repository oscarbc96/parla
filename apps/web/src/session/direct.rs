//! Opening a direct message with a person who has none yet: the reducer asks
//! the provider once, the answer joins the conversation list and opens it.

use domain::{CallOutput, Conversation, ProviderCall, ProviderError};

use super::*;

impl WebSession {
    /// The direct message with `user`, when the workspace lists one.
    pub fn direct_with(&self, user: &UserId) -> Option<ConversationId> {
        self.state.conversations.values().find_map(|c| {
            (c.kind == domain::ConversationKind::Direct && c.peer.as_ref() == Some(user))
                .then(|| c.id.clone())
        })
    }

    /// The person whose direct message is being opened, until it answers.
    pub fn direct_pending(&self) -> Option<&UserId> {
        self.pending_direct.as_ref()
    }

    /// Opens the direct message with `user`: the one there is, else the
    /// provider is asked and it opens on arrival, unless another pick or
    /// opening came first (the latest wins; an older answer only adds the
    /// conversation). Returns whether it acted: nothing happens where the
    /// provider cannot open one.
    pub fn open_direct(&mut self, user: UserId, cx: &mut Context<Self>) -> bool {
        if let Some(c) = self.direct_with(&user) {
            self.open(c, cx);
            return true;
        }
        if !self.caps.open_direct {
            return false;
        }
        // The same person again is already on its way.
        if self.pending_direct.replace(user.clone()).as_ref() != Some(&user) {
            self.apply(Input::OpenDirect(user), cx);
        }
        true
    }

    /// An answer is no longer waited for (the connection dropped).
    pub(super) fn forget_direct(&mut self, cx: &mut Context<Self>) {
        if self.pending_direct.take().is_some() {
            cx.notify();
        }
    }

    /// Runs the provider's `open_direct` for the reducer's call.
    pub(super) fn run_open_direct(&mut self, user: UserId, cx: &mut Context<Self>) {
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.open_direct(&user).await;
            this.update(cx, |s, cx| s.direct_finished(user, r, cx)).ok();
        })
        .detach();
    }

    fn direct_finished(
        &mut self,
        user: UserId,
        r: Result<Conversation, ProviderError>,
        cx: &mut Context<Self>,
    ) {
        let waiting = self.pending_direct.take_if(|p| *p == user).is_some();
        let opened = r.as_ref().ok().map(|c| c.id.clone());
        if let Err(e) = &r {
            log::warn!("opening a direct message failed: {e}");
        }
        self.apply(
            Input::CallFinished {
                call: ProviderCall::OpenDirect(user),
                result: r.map(CallOutput::Conversation),
            },
            cx,
        );
        match opened {
            Some(c) if waiting => self.open(c, cx),
            Some(_) => {}
            None if waiting => {
                self.notice(i18n::LocalizedText::new("web", "direct-message-failed"), cx);
                // The shell stops waiting to focus it.
                cx.notify();
            }
            None => {}
        }
    }
}
