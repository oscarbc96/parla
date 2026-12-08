//! Running the effects the reducer asks for, and the paged history.

use super::*;

impl WebSession {
    pub(super) fn run_effect(&mut self, e: domain::Effect, cx: &mut Context<Self>) {
        use domain::Effect;
        match e {
            Effect::FetchHistory {
                conversation,
                before,
            } => self.fetch_history(conversation, before, cx),
            Effect::CallSend {
                conversation,
                text,
                id,
            } => {
                let p = self.provider.clone();
                cx.spawn(async move |this, cx| {
                    let r = p.send(&conversation, &text, None, id.clone()).await;
                    this.update(cx, |s, cx| {
                        s.apply(
                            Input::SendFinished {
                                conversation,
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
            // The outbox's one-shot retry after a network failure while the
            // socket is up; a drop is retried by the next `Connected`.
            Effect::RetryOutbox { after_secs } => {
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(u64::from(after_secs)))
                        .await;
                    this.update(cx, |s, cx| s.apply(Input::OutboxRetry, cx))
                        .ok();
                })
                .detach();
            }
            Effect::Persist(op) => self.write_persist(op),
            Effect::Outbox(op) => self.write_outbox(op),
            Effect::MarkRead { conversation, ts } => self.run_mark_read(conversation, ts, cx),
            Effect::SendTyping {
                conversation,
                thread,
            } => self.provider.typing(&conversation, thread.as_ref()),
            Effect::TypingWakeAt(at) => self.typing_wake_at(at, cx),
            Effect::Call(domain::ProviderCall::WatchPresence(users)) => {
                self.watch_presence(users, cx)
            }
            Effect::Changed(domain::Changed::Conversations) => self.people_dirty = true,
            Effect::MarkThreadRead { root, ts } if self.caps.threads => {
                let p = self.provider.clone();
                cx.spawn(async move |_, _| {
                    if let Err(e) = p.mark_thread_read(&root.conversation, &root.ts, &ts).await {
                        log::debug!("mark thread read failed: {e}");
                    }
                })
                .detach();
            }
            Effect::StartRing(r) => {
                // One one-shot at the ring's deadline; a stop drops it.
                let (since, wait) = (r.since, domain::RING_TIMEOUT);
                self.ring_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    this.update(cx, |s, cx| {
                        s.ring_timer = None;
                        s.apply(Input::RingTimeout { now: since + wait }, cx)
                    })
                    .ok();
                }));
            }
            Effect::Call(domain::ProviderCall::DeclineLiveCall { conversation, id }) => {
                let p = self.provider.clone();
                cx.spawn(async move |_, _| {
                    if let Err(e) = p.decline_live_call(&conversation, &id).await {
                        log::debug!("decline huddle failed: {e}");
                    }
                })
                .detach();
            }
            Effect::Call(domain::ProviderCall::OpenDirect(u)) => self.run_open_direct(u, cx),
            Effect::StopRing { .. } => self.ring_timer = None,
            Effect::Load(domain::Load::LiveCalls) => {
                let p = self.provider.clone();
                cx.spawn(async move |this, cx| {
                    let r = p
                        .live_calls()
                        .await
                        .map(domain::Loaded::LiveCalls)
                        .map_err(|e| (domain::Load::LiveCalls, e));
                    this.update(cx, |s, cx| s.apply(Input::Loaded(r), cx)).ok();
                })
                .detach();
            }
            Effect::OpenLiveCall { conversation } => self.open_call(conversation, false, cx),
            Effect::CallEdit { .. } | Effect::CallDelete { .. } | Effect::CallReact { .. } => {
                self.run_message_effect(e, cx)
            }
            Effect::FetchReplies { .. }
            | Effect::CallReply { .. }
            | Effect::Call(domain::ProviderCall::SetThreadFollowed { .. }) => {
                self.run_thread_effect(e, cx)
            }
            // The rest has no view yet (persistence, notifications).
            _ => {}
        }
    }

    pub(super) fn fetch_history(
        &mut self,
        c: ConversationId,
        before: Option<MessageTs>,
        cx: &mut Context<Self>,
    ) {
        let first = before.is_none();
        if first {
            if !self.history_pending.insert(c.clone()) {
                return;
            }
            self.history_failed.remove(&c);
            cx.notify();
        }
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.history(&c, before, HISTORY_PAGE).await;
            this.update(cx, |s, cx| {
                s.loading_older.remove(&c);
                if first {
                    s.history_pending.remove(&c);
                }
                match r {
                    Ok(page) => {
                        s.history_failed.remove(&c);
                        s.apply(
                            Input::HistoryLoaded {
                                conversation: c,
                                page,
                            },
                            cx,
                        );
                    }
                    Err(e) => {
                        log::warn!("history failed: {e}");
                        if first {
                            s.history_failed.insert(c.clone());
                            s.apply(Input::HistoryFailed(c), cx);
                        }
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Runs `f` on the session after the current update (a view calls the
    /// source traits while it is being updated itself).
    pub(super) fn defer_to(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let this = self.this.clone();
        cx.defer(move |cx| {
            this.update(cx, f).ok();
        });
    }

    pub(super) fn load_older_page(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        let Some(w) = self.state.windows.get(&c) else {
            return;
        };
        if !w.has_more_before() || self.loading_older.contains(&c) {
            return;
        }
        let Some(before) = w.messages().first().map(|m| m.id.ts.clone()) else {
            return;
        };
        self.loading_older.insert(c.clone());
        self.fetch_history(c, Some(before), cx);
    }
}
