//! Catching up with the server after what the store kept: the same plan and
//! the same jobs as the desktop app (`domain::sync`), so a conversation that
//! moved while the tab was closed gets the messages after its newest kept one,
//! a hole the bound leaves is marked as a gap, and edits and deletes of the
//! kept window are reconciled by the newest page of the conversation on screen.

use super::*;

impl WebSession {
    /// Reads where the store ends, ordered with the writes (the writer's
    /// queue): everything persisted before this call is in the answer and
    /// nothing after, so a live post or a page stored later cannot move a
    /// start. The answer is min-merged into the starts. `on_disconnect`: the
    /// read the socket going down queues (one at a time); the others hold
    /// back the catch-up plan until they answered.
    pub(super) fn read_starts(&mut self, on_disconnect: bool, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        if on_disconnect {
            if !self.ready || std::mem::replace(&mut self.disconnect_read, true) {
                self.disconnect_read &= self.ready;
                return;
            }
        } else {
            self.starts_pending += 1;
        }
        let rx = self.writer.latest(&self.state.workspace);
        cx.spawn(async move |this, cx| {
            let stored = rx.await.ok().flatten();
            this.update(cx, |s, cx| {
                if on_disconnect {
                    s.disconnect_read = false;
                } else {
                    s.starts_pending = s.starts_pending.saturating_sub(1);
                }
                if s.closed {
                    return;
                }
                if let Some(stored) = &stored {
                    ::effects::catch_up::merge_min(&mut s.catch_up_from, stored);
                }
                s.plan_when_ready(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Plans the catch-up with the counts the bootstrap asked for, once every
    /// read of the starts answered (the badges never wait for them).
    pub(super) fn plan_when_ready(&mut self, cx: &mut Context<Self>) {
        if self.starts_pending == 0
            && !self.closed
            && let Some(counts) = self.counts_held.take()
        {
            self.plan_catch_up(counts, cx);
        }
        self.settle_sync(cx);
    }

    /// Opens the motion gate once this connection's counts are in, planned and
    /// caught up with.
    fn settle_sync(&mut self, cx: &mut Context<Self>) {
        if !self.synced
            && !self.counts_awaited
            && self.counts_held.is_none()
            && !self.catch_up_queue.is_running()
        {
            self.synced = true;
            cx.notify();
        }
    }

    /// The connection is back: counts asked for before it say nothing of what
    /// the starts read after it cover (a start they match would be dropped
    /// with nothing fetched), so an answer still out only moves the badges
    /// when it lands (never back past a newer one) and plans nothing, and one
    /// held back is forgotten. Simpler than re-merging the starts after the
    /// answer, and the bootstrap that follows asks again.
    pub(super) fn supersede_counts(&mut self) {
        self.counts_gen += 1;
        self.counts_held = None;
        self.counts_awaited = true;
        self.synced = false;
    }

    /// The server's counts: the sidebar badges at once, and, for the
    /// conversations that moved past what the store kept, the catch-up jobs
    /// once the starts are read ([`plan_when_ready`](Self::plan_when_ready)).
    /// Without counts nothing is planned and the starts stay for the next try.
    pub(super) fn load_counts(&mut self, cx: &mut Context<Self>) {
        if self.closed
            || (!self.caps.read_state && self.catch_up_from.is_empty() && self.starts_pending == 0)
        {
            // Nothing to wait for.
            self.counts_awaited = false;
            self.settle_sync(cx);
            return;
        }
        let p = self.provider.clone();
        self.counts_gen += 1;
        let generation = self.counts_gen;
        let asked = self.state.reconnects;
        cx.spawn(async move |this, cx| match p.counts().await {
            Ok(counts) => {
                this.update(cx, |s, cx| {
                    if s.closed {
                        return;
                    }
                    if generation < s.counts_applied {
                        // A newer answer is on screen: never move back.
                        return;
                    }
                    s.counts_applied = generation;
                    let counts_in = counts.clone();
                    s.apply(
                        if asked == s.state.reconnects {
                            Input::CountsLoaded(counts_in)
                        } else {
                            Input::OutdatedCounts(counts_in)
                        },
                        cx,
                    );
                    if s.counts_gen != generation {
                        // Asked before a newer request or a connection change:
                        // the badges are the best known, but its `latest`
                        // may predate the starts read since, so it plans
                        // nothing and consumes no start.
                        return;
                    }
                    s.counts_awaited = false;
                    s.counts_held = Some(counts);
                    s.plan_when_ready(cx);
                })
                .ok();
            }
            Err(e) => {
                log::debug!("counts failed: {e}");
                this.update(cx, |s, cx| {
                    if s.counts_gen == generation {
                        s.counts_awaited = false;
                        s.settle_sync(cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Plans the jobs for `counts` (already applied) and runs them one at a
    /// time, within `domain::sync`'s bound. A job that fails is
    /// `failed_catch_up`'s and is planned again with the next counts. Never
    /// notifies.
    fn plan_catch_up(&mut self, counts: Vec<domain::ConversationCounts>, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        let member_of =
            |c: &ConversationId| self.state.conversations.get(c).is_some_and(|c| c.is_member);
        let jobs = domain::sync::plan_retrying(
            &self.catch_up_from,
            &counts,
            member_of,
            &self.state.failed_catch_up,
        );
        ::effects::catch_up::take_planned(&mut self.catch_up_from, &counts, member_of);
        if jobs.is_empty() {
            return;
        }
        for job in jobs {
            self.catch_up_queue.push(job, ());
        }
        if !self.catch_up_queue.start() {
            return;
        }
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            loop {
                // Signed out meanwhile: nothing more is fetched.
                let Ok((Some((job, ())), asked)) = this.update(cx, |s, cx| {
                    if s.closed {
                        s.catch_up_queue.clear();
                        (None, 0)
                    } else {
                        let next = s.catch_up_queue.pop();
                        if next.is_none() {
                            s.settle_sync(cx);
                        }
                        (next, s.state.reconnects)
                    }
                }) else {
                    break;
                };
                let out = domain::sync::run(&*p, job.clone()).await;
                let alive = this.update(cx, |s, cx| {
                    if !s.closed {
                        let current = asked == s.state.reconnects;
                        s.apply(::effects::catch_up::settled(&job, Some(out), current), cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Nothing is known of `c` yet: no window, or an empty one the server has
    /// not answered for.
    pub(super) fn is_blank(&self, c: &ConversationId) -> bool {
        self.state
            .windows
            .get(c)
            .is_none_or(|w| w.is_empty() && !w.is_loaded())
    }

    /// A conversation opened with no rows in memory shows what the store kept
    /// of it (its newest page, the size of the first server page) while the
    /// server answers. That page then reconciles it like any painted window. A
    /// server page that came first, or a signed-out session, makes this a no-op.
    pub(super) fn paint_from_store(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        cx.spawn(async move |this, cx| {
            let messages =
                ::effects::cache::newest(st.as_ref(), &ws, &c, HISTORY_PAGE as usize).await;
            this.update(cx, |s, cx| {
                if s.closed || messages.is_empty() || !s.is_blank(&c) {
                    return;
                }
                s.apply(
                    Input::CacheLoaded {
                        conversations: Vec::new(),
                        members: Vec::new(),
                        conversation: Some(c.clone()),
                        messages,
                    },
                    cx,
                );
                s.apply(Input::KeptPainted(c.clone()), cx);
                s.refetch_kept(&c, cx);
            })
            .ok();
        })
        .detach();
    }

    /// A conversation whose window was painted from the store holds rows the
    /// server may have edited or deleted meanwhile: its newest page is fetched
    /// again (the whole painted window), once the server is reachable. The
    /// window stays flagged until a page lands, so a failed fetch is tried
    /// again at the next reconnect and the next time it is opened.
    pub(super) fn refetch_kept(&mut self, c: &ConversationId, cx: &mut Context<Self>) {
        let painted = self.state.windows.get(c).is_some_and(|w| w.is_painted());
        if self.ready && !self.closed && painted {
            self.apply(Input::Refetch(c.clone()), cx);
        }
    }
}
