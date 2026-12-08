//! Read state: marking conversations read (coalesced) and the unread counts.

use super::*;

impl WebSession {
    /// A `MarkRead` effect. Requests of one conversation go out one at a
    /// time; only the latest that arrived meanwhile follows.
    pub(super) fn run_mark_read(
        &mut self,
        conversation: ConversationId,
        ts: MessageTs,
        cx: &mut Context<Self>,
    ) {
        if !self.caps.read_state {
            // Never sent: tell the reducer, which has the mark on record.
            self.apply(
                Input::MarkReadSettled {
                    conversation,
                    ok: false,
                },
                cx,
            );
            return;
        }
        if let Some(ts) = self.mark_read.request(conversation.clone(), ts) {
            self.send_mark_read(conversation, ts, cx);
        }
    }

    /// Sends one read-marker request; when it ends, sends the one queued
    /// behind it, else tells the reducer how the last one went.
    fn send_mark_read(
        &mut self,
        conversation: ConversationId,
        ts: MessageTs,
        cx: &mut Context<Self>,
    ) {
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.mark_read(&conversation, &ts).await;
            if let Err(e) = &r {
                log::debug!("mark read failed: {e}");
            }
            this.update(cx, |s, cx| match s.mark_read.settle(&conversation) {
                Some(ts) => s.send_mark_read(conversation, ts, cx),
                None => s.apply(
                    Input::MarkReadSettled {
                        conversation,
                        ok: r.is_ok(),
                    },
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    /// The server's unread counts, so the sidebar badges are right after a
    /// bootstrap or a reconnect.
    pub(super) fn load_counts(&self, cx: &mut Context<Self>) {
        if !self.caps.read_state {
            return;
        }
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| match p.counts().await {
            Ok(counts) => {
                this.update(cx, |s, cx| s.apply(Input::CountsLoaded(counts), cx))
                    .ok();
            }
            Err(e) => log::debug!("counts failed: {e}"),
        })
        .detach();
    }
}
