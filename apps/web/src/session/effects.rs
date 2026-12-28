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
            Effect::FetchBetween {
                conversation,
                after,
                before,
            } => {
                let p = self.provider.clone();
                cx.spawn(async move |this, cx| {
                    let page =
                        ::effects::between(&*p, &conversation, after.clone(), before.clone()).await;
                    // Answered or failed, the next fill may be asked for.
                    match page {
                        Ok(page) => {
                            this.update(cx, |s, cx| {
                                s.loading_older.remove(&conversation);
                                if s.closed {
                                    return;
                                }
                                s.apply(
                                    Input::GapPageLoaded {
                                        conversation,
                                        after,
                                        before,
                                        page,
                                    },
                                    cx,
                                )
                            })
                            .ok();
                        }
                        Err(e) => {
                            log::debug!("gap fill failed: {e}");
                            this.update(cx, |s, _| s.loading_older.remove(&conversation))
                                .ok();
                        }
                    }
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
                        log::debug!("decline live call failed: {e}");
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
            Effect::FetchUserGroups => {
                let p = self.provider.clone();
                cx.spawn(async move |this, cx| {
                    let r = ::effects::user_groups(&*p).await;
                    this.update(cx, |s, cx| match r {
                        Ok(all) => s.apply(Input::UserGroupsLoaded(all), cx),
                        Err(e) => {
                            log::warn!("user groups load failed: {e}");
                            s.apply(Input::UserGroupsFailed, cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Effect::FetchCustomEmoji if self.caps.custom_emoji => self.fetch_custom_emoji(cx),
            Effect::OpenLiveCall { conversation } => self.open_call(conversation, false, cx),
            Effect::CallEdit { .. }
            | Effect::CallDelete { .. }
            | Effect::CallDeleteFile { .. }
            | Effect::CallReact { .. } => self.run_message_effect(e, cx),
            Effect::FetchReplies { .. }
            | Effect::CallReply { .. }
            | Effect::Call(domain::ProviderCall::SetThreadFollowed { .. }) => {
                self.run_thread_effect(e, cx)
            }
            Effect::FetchAround { target } => {
                let p = self.provider.clone();
                let (st, ws) = (self.store.clone(), self.state.workspace.clone());
                cx.spawn(async move |this, cx| {
                    let r = ::effects::around(&*p, &*st, &ws, &target, HISTORY_PAGE).await;
                    this.update(cx, |s, cx| match r {
                        Ok(page) => s.apply(Input::AroundLoaded { target, page }, cx),
                        Err(e) => {
                            log::warn!("jump failed: {e}");
                            // A conversation with nothing to show would stay on
                            // its skeleton: land on the newest messages.
                            let c = target.conversation;
                            let empty = s.state.windows.get(&c).is_none_or(|w| w.is_empty());
                            if empty {
                                s.fetch_history(c, None, cx);
                            }
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Effect::FetchNewer {
                conversation,
                after,
            } => {
                let p = self.provider.clone();
                let (st, ws) = (self.store.clone(), self.state.workspace.clone());
                cx.spawn(async move |this, cx| {
                    let r =
                        ::effects::newer(&*p, &*st, &ws, &conversation, &after, HISTORY_PAGE).await;
                    this.update(cx, |s, cx| match r {
                        Ok(Some(page)) => s.apply(
                            Input::NewerLoaded {
                                conversation,
                                after,
                                page,
                            },
                            cx,
                        ),
                        // Out of reach (`Ok(None)`) or failed: the reducer
                        // clears its mark. A bottom that never loads sends the
                        // window back to the newest messages.
                        r => {
                            if let Err(e) = &r {
                                log::warn!("newer page failed: {e}");
                            }
                            let stuck = r.is_ok()
                                && ::effects::newer_stuck(&s.state, &conversation, &after);
                            s.apply(
                                Input::NewerFailed {
                                    conversation: conversation.clone(),
                                    after,
                                },
                                cx,
                            );
                            if stuck {
                                s.jump_to_latest(conversation, cx);
                            }
                        }
                    })
                    .ok();
                })
                .detach();
            }
            // Back to the newest messages after a jump: a page from the
            // provider (the window was dropped).
            Effect::Reload(conversation) => self.fetch_history(conversation, None, cx),
            Effect::MaybeNotify {
                conversation,
                message,
            } => self.maybe_notify(&conversation, &message, cx),
            Effect::NotifyHeld(m) => self.notify_held(*m, cx),
            Effect::Changed(c) => {
                if matches!(c, domain::Changed::Conversations) {
                    self.people_dirty = true;
                }
                self.notify_changed(&c, cx)
            }
            // The rest has no view yet (persistence).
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
        // A window painted from the store is reconciled by one page as big as
        // the window, so every kept row is covered.
        let limit = if first && self.state.windows.get(&c).is_some_and(|w| w.is_painted()) {
            (self.state.window_capacity as u32).max(HISTORY_PAGE)
        } else {
            HISTORY_PAGE
        };
        if first {
            if !self.history_pending.insert(c.clone()) {
                return;
            }
            self.history_failed.remove(&c);
            cx.notify();
        }
        if !first {
            // An older fetch (load more's, or the reducer asking again for a
            // page that did not join) holds load more until it answers, so a
            // scroll cannot ask below the same row meanwhile.
            self.loading_older.insert(c.clone());
        }
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.history(&c, before.clone(), limit).await;
            this.update(cx, |s, cx| {
                // Only the older fetch frees the load more it belongs to.
                if first {
                    s.history_pending.remove(&c);
                } else {
                    s.loading_older.remove(&c);
                }
                match r {
                    Ok(page) => {
                        s.history_failed.remove(&c);
                        // An older answer is never the newest page: an empty
                        // one only says nothing is below.
                        let input = match before {
                            Some(before) => Input::OlderLoaded {
                                conversation: c,
                                before,
                                page,
                            },
                            None => Input::HistoryLoaded {
                                conversation: c,
                                page,
                            },
                        };
                        s.apply(input, cx);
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
        let Some(before) = w.older_anchor().cloned() else {
            return;
        };
        self.loading_older.insert(c.clone());
        // The store first, as on the desktop: what it kept up to the nearest
        // recorded hole, the provider for a hole or for older history.
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        cx.spawn(async move |this, cx| {
            let older =
                ::effects::older(st.as_ref(), &ws, &c, &before, HISTORY_PAGE as usize).await;
            this.update(cx, |s, cx| {
                if s.closed {
                    return;
                }
                match older {
                    ::effects::Older::Store(messages) => {
                        s.loading_older.remove(&c);
                        s.apply(
                            Input::OlderLoaded {
                                conversation: c,
                                before,
                                page: domain::HistoryPage {
                                    messages,
                                    has_more: true,
                                    thread_read: None,
                                },
                            },
                            cx,
                        );
                    }
                    ::effects::Older::Remote {
                        after: None,
                        before,
                    } => s.fetch_history(c, Some(before), cx),
                    ::effects::Older::Remote { after, before } => {
                        // Held until the fill answers (or fails).
                        s.run_effect(
                            domain::Effect::FetchBetween {
                                conversation: c,
                                after,
                                before,
                            },
                            cx,
                        );
                    }
                }
            })
            .ok();
        })
        .detach();
    }
}
