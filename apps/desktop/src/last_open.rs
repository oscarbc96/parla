//! The conversation a workspace's main window showed, kept in the workspace's
//! store so the next launch reopens it.

use domain::ConversationId;
use gpui::Context;

use crate::session::{StoreWrite, WorkspaceSession};

impl WorkspaceSession {
    /// Reads the conversation shown when Parla last quit. It opens as soon as
    /// the workspace knows it (from the cache, or from the bootstrap), unless
    /// something else was opened first.
    #[doc(hidden)]
    pub fn load_last_open(&self, cx: &mut Context<Self>) {
        let (st, ws) = (self.store_handle(), self.state.workspace.clone());
        self.run(cx, async move { st.last_open(&ws).await }, |s, r, cx| {
            let Ok(Some(c)) = r else { return };
            if s.selected().is_none() {
                s.last_open = Some(c);
                s.reopen_last(cx);
            }
        });
    }

    /// Opens the remembered conversation once it is a known one the user is in.
    /// Dropped when something else opened first, or when the bootstrap did not
    /// list it (deleted or left while Parla was closed).
    pub(crate) fn reopen_last(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.last_open.take() else {
            return;
        };
        if self.selected().is_some() {
            return;
        }
        let known = self
            .state
            .conversations
            .get(&c)
            .is_some_and(|conv| conv.is_member && !conv.is_archived);
        if known {
            self.reopen(c, cx);
        } else if !self.bootstrapped {
            self.last_open = Some(c);
        }
    }

    /// Remembers the main window's conversation for the next launch (in
    /// order with the session's other writes).
    pub(crate) fn save_last_open(
        &mut self,
        conversation: Option<ConversationId>,
        cx: &mut Context<Self>,
    ) {
        let ws = self.state.workspace.clone();
        self.queue_write(StoreWrite::LastOpen { ws, conversation }, cx);
    }
}
