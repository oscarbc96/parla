//! Threads: what the thread panel reads and asks, and the provider round
//! trips behind it. The same arms the desktop session has: the replies load
//! once at a time and a failure is kept for the panel's Retry, a reply goes
//! through the reducer's outbox, and a follow toggle is the reducer's own
//! optimistic call (a refusal is put back by it).

use components::ThreadSource;

use super::*;

/// Unsent thread replies kept at once (the oldest is dropped).
pub const THREAD_DRAFTS_MAX: usize = 8;

impl WebSession {
    /// The unsent reply kept for the thread under `root`, if any.
    pub fn thread_draft(&self, root: &MessageId) -> Option<&domain::ComposedText> {
        self.thread_drafts
            .iter()
            .find(|(r, _)| r == root)
            .map(|(_, t)| t)
    }

    /// How many unsent replies are kept.
    pub fn thread_draft_count(&self) -> usize {
        self.thread_drafts.len()
    }

    /// Keeps `text` as the unsent reply of the thread under `root` (blank
    /// text forgets it). Memory only, at most [`THREAD_DRAFTS_MAX`], the
    /// oldest dropped first; sign-out clears them.
    pub fn set_thread_draft(
        &mut self,
        root: MessageId,
        text: domain::ComposedText,
        _cx: &mut Context<Self>,
    ) {
        self.thread_drafts.retain(|(r, _)| *r != root);
        if text.text.trim().is_empty() {
            return;
        }
        if self.thread_drafts.len() >= THREAD_DRAFTS_MAX {
            self.thread_drafts.remove(0);
        }
        self.thread_drafts.push((root, text));
    }

    /// Whether the replies of `root` failed to load and have not been retried.
    pub fn replies_failed(&self, root: &MessageId) -> bool {
        self.replies_failed.contains(root)
    }

    /// Replies in the thread under `root`; `broadcast` also posts it to the
    /// conversation. Nothing happens where the provider has no threads.
    fn reply_in(&mut self, root: MessageId, text: String, broadcast: bool, cx: &mut Context<Self>) {
        if !self.caps.threads {
            return;
        }
        let (now, now_ms) = now_pair(cx);
        self.apply(
            Input::Reply {
                root,
                text: Arc::from(text),
                broadcast,
                id: client_id(),
                now,
                now_ms,
            },
            cx,
        );
    }

    /// Closes one view of the thread; its error goes with the thread entry.
    fn close_thread_view(&mut self, root: MessageId, cx: &mut Context<Self>) {
        self.drop_staged_thread(&root);
        self.apply(Input::CloseThread(root.clone()), cx);
        if !self.state.threads.contains_key(&root) {
            self.replies_failed.remove(&root);
        }
    }

    /// Asks the provider again for the replies that failed to load.
    fn retry_replies_of(&mut self, root: MessageId, cx: &mut Context<Self>) {
        if self.replies_failed.contains(&root) {
            let after = self
                .state
                .threads
                .get(&root)
                .and_then(|t| t.replies.newest_delivered_ts().cloned());
            self.fetch_replies(root, after, cx);
        }
    }

    /// One fetch per thread at a time; a new one clears the error.
    pub(super) fn fetch_replies(
        &mut self,
        root: MessageId,
        after: Option<MessageTs>,
        cx: &mut Context<Self>,
    ) {
        if !self.replies_pending.insert(root.clone()) {
            return;
        }
        self.replies_failed.remove(&root);
        cx.notify();
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p
                .replies(&root.conversation, &root.ts, after, HISTORY_PAGE)
                .await;
            this.update(cx, |s, cx| {
                s.replies_pending.remove(&root);
                match r {
                    Ok(page) => s.apply(Input::RepliesLoaded { root, page }, cx),
                    Err(e) => {
                        log::warn!("thread replies load failed: {e}");
                        // A thread closed meanwhile has no panel to show it.
                        if s.state.threads.contains_key(&root) {
                            s.replies_failed.insert(root);
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// The provider write of a follow toggle (the only call run here).
    async fn follow_call(
        p: &dyn ChatProvider,
        call: &domain::ProviderCall,
    ) -> Result<domain::CallOutput, domain::ProviderError> {
        match call {
            domain::ProviderCall::SetThreadFollowed {
                root,
                follow,
                last_read,
            } => p
                .set_thread_followed(root, *follow, last_read.as_ref())
                .await
                .map(|()| domain::CallOutput::None),
            _ => Ok(domain::CallOutput::None),
        }
    }

    /// The provider round trip of a reply or a follow toggle.
    pub(super) fn run_thread_effect(&mut self, e: domain::Effect, cx: &mut Context<Self>) {
        use domain::Effect;
        let p = self.provider.clone();
        match e {
            Effect::FetchReplies { root, after } => self.fetch_replies(root, after, cx),
            Effect::CallReply {
                root,
                text,
                broadcast,
                id,
            } => {
                cx.spawn(async move |this, cx| {
                    let i = id.clone();
                    let r = p
                        .reply(&root.conversation, &root.ts, &text, broadcast, i)
                        .await;
                    this.update(cx, |s, cx| {
                        s.apply(
                            Input::SendFinished {
                                conversation: root.conversation,
                                id,
                                result: r,
                            },
                            cx,
                        )
                    })
                    .ok();
                })
                .detach();
            }
            Effect::Call(call @ domain::ProviderCall::SetThreadFollowed { .. }) => {
                cx.spawn(async move |this, cx| {
                    let result = Self::follow_call(&*p, &call).await;
                    this.update(cx, |s, cx| {
                        s.apply(Input::CallFinished { call, result }, cx)
                    })
                    .ok();
                })
                .detach();
            }
            _ => {}
        }
    }
}

impl ThreadSource for WebSession {
    fn thread(&self, root: &MessageId) -> Option<&domain::ThreadWindow> {
        self.state.threads.get(root)
    }

    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }

    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }

    fn open_thread(&mut self, root: MessageId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            if s.caps.threads {
                s.apply(Input::OpenThread(root), cx)
            }
        });
    }

    fn close_thread(&mut self, root: MessageId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.close_thread_view(root, cx));
    }

    fn replies_failed(&self, root: &MessageId) -> bool {
        WebSession::replies_failed(self, root)
    }

    fn retry_replies(&mut self, root: MessageId, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.retry_replies_of(root, cx));
    }

    fn thread_follow(&self, root: &MessageId) -> Option<bool> {
        self.caps
            .thread_follow
            .then(|| self.state.thread_followed(root))
    }

    fn set_thread_followed(&mut self, root: MessageId, follow: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| {
            s.apply(Input::SetThreadFollowed { root, follow }, cx)
        });
    }

    fn reply(&mut self, root: MessageId, text: String, broadcast: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.reply_in(root, text, broadcast, cx));
    }

    fn react(&mut self, id: MessageId, emoji: EmojiRef, add: bool, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.react_message(id, emoji, add, cx));
    }

    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        self.custom_image(shortcode)
    }
}
