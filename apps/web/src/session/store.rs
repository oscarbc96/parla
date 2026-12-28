//! The session's store: what is kept between sessions of one workspace (the
//! outbox of unsent messages and the composers' drafts) and the one ordered
//! writer that gets it there. The reducer's `Persist` effects go through the
//! same writer, so the store sees every write in the order it was emitted.

use super::*;

use ::effects::{Write, Writer};
use domain::{ComposedText, DraftKey, OutboxOp};
use futures::FutureExt as _;

impl WebSession {
    /// The writer's task, spawned once at start.
    pub(super) fn start_writer(store: Arc<dyn ::store::Store>, cx: &mut Context<Self>) -> Writer {
        let (writer, work) = Writer::new(store);
        cx.spawn(async move |_, _| work.await).detach();
        writer
    }

    /// Paints what the store kept (the conversations, the members, the user
    /// groups and the newest window of the most recently active conversation)
    /// while the server has not answered. The painted window is flagged as
    /// the store's (`Input::KeptPainted`): the first newest page reconciles
    /// it, fetched when the conversation is opened
    /// ([`refetch_kept`](Self::refetch_kept)). Where each catch-up starts is
    /// read apart, ordered with the writes
    /// ([`read_starts`](Self::read_starts)). Once the bootstrap landed the
    /// server's answer is newer, so a late store answer changes nothing.
    /// Never waits for the provider.
    pub(super) fn load_cache(&self, cx: &mut Context<Self>) {
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        let window = self.state.window_capacity;
        cx.spawn(async move |this, cx| {
            let cache = ::effects::cache::load(st.as_ref(), &ws, window, false).await;
            this.update(cx, |s, cx| {
                if s.closed || s.ready {
                    return;
                }
                log::debug!(
                    "cache painted: {} conversations, {} members, {} messages",
                    cache.conversations.len(),
                    cache.members.len(),
                    cache.messages.len()
                );
                s.painted = cache.conversations.iter().map(|c| c.id.clone()).collect();
                let kept = cache.conversation.clone();
                s.apply(
                    Input::CacheLoaded {
                        conversations: cache.conversations,
                        members: cache.members,
                        conversation: cache.conversation,
                        messages: cache.messages,
                    },
                    cx,
                );
                // The rows are the store's, not yet the server's.
                if let Some(c) = kept {
                    s.apply(Input::KeptPainted(c), cx);
                }
                if !cache.groups.is_empty() {
                    s.apply(Input::UserGroupsCached(cache.groups), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// After the first bootstrap: the conversations the cache painted that the
    /// server's listing lacks are gone for good (a channel deleted while the
    /// tab was closed). The native provider has no lookup to confirm them, so
    /// the full listing is the word. One holding an unsent message or a draft is
    /// kept; a store that cannot say keeps all of them. Once per session.
    pub(super) fn drop_unlisted(
        &mut self,
        listed: HashSet<ConversationId>,
        cx: &mut Context<Self>,
    ) {
        let stale: Vec<ConversationId> = std::mem::take(&mut self.painted)
            .into_iter()
            .filter(|c| !listed.contains(c))
            .collect();
        if stale.is_empty() || self.closed {
            return;
        }
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        cx.spawn(async move |this, cx| {
            let (outbox, drafts) = (st.outbox(&ws).await, st.drafts(&ws).await);
            let (Ok(outbox), Ok(drafts)) = (outbox, drafts) else {
                return;
            };
            this.update(cx, |s, cx| {
                let gone: Vec<ConversationId> = stale
                    .into_iter()
                    .filter(|c| {
                        !outbox.iter().any(|o| &o.conversation == c)
                            && !drafts.iter().any(|(k, _, _)| &k.conversation == c)
                            && !s.drafts.keys().any(|k| &k.conversation == c)
                    })
                    .collect();
                if !s.closed && !gone.is_empty() {
                    s.apply(Input::ConversationsUnlisted(gone), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads the unsent messages once the bootstrap told who the user is
    /// (pending messages have an author), and the saved drafts. Once per
    /// session: a reconnect keeps what memory holds, which is newer.
    pub(super) fn load_kept(&mut self, cx: &mut Context<Self>) {
        if self.closed || std::mem::replace(&mut self.kept_loaded, true) {
            return;
        }
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        cx.spawn(async move |this, cx| {
            let outbox = st.outbox(&ws).await;
            let drafts = st.drafts(&ws).await;
            let searches = st
                .recent_searches(&ws, ::store::RECENT_SEARCH_CAP)
                .await
                .unwrap_or_default();
            let folded = st.sidebar_collapsed(&ws).await;
            this.update(cx, |s, cx| {
                // Signed out while the store was answering: nothing comes back.
                if s.closed {
                    return;
                }
                match outbox {
                    Ok(items) => s.apply(Input::OutboxLoaded(items), cx),
                    Err(e) => log::warn!("could not read the outbox: {e}"),
                }
                match drafts {
                    Ok(all) => s.merge_drafts(all, cx),
                    Err(e) => log::warn!("could not read the drafts: {e}"),
                }
                s.merge_recent_searches(searches);
                match folded {
                    Ok(keys) => s.merge_collapsed(&keys),
                    Err(e) => log::warn!("could not read the collapsed sections: {e}"),
                }
                s.drafts_loaded = true;
                // The open composer may be waiting for its draft.
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Folds or unfolds a sidebar section and keeps the choice.
    pub(super) fn fold_section(&mut self, section: SidebarSection, cx: &mut Context<Self>) {
        if !section.collapsible() {
            return;
        }
        let folded = !self.collapsed.remove(&section);
        if folded {
            self.collapsed.insert(section);
        }
        self.folded_here.insert(section);
        cx.notify();
        if self.closed {
            return;
        }
        let (st, ws) = (self.store.clone(), self.state.workspace.clone());
        cx.spawn(async move |_, _| {
            let key = section.key().to_string();
            if let Err(e) = st.sidebar_collapsed_put(&ws, key, folded).await {
                log::warn!("could not keep a collapsed section: {e}");
            }
        })
        .detach();
    }

    fn merge_collapsed(&mut self, keys: &BTreeSet<String>) {
        for section in keys.iter().filter_map(|k| SidebarSection::from_key(k)) {
            if !self.folded_here.contains(&section) {
                self.collapsed.insert(section);
            }
        }
    }

    pub(super) fn write_persist(&self, op: domain::PersistOp) {
        if self.closed {
            return;
        }
        self.writer
            .push(Write::persist(self.state.workspace.clone(), op));
    }

    pub(super) fn write_outbox(&self, op: OutboxOp) {
        if self.closed {
            return;
        }
        self.writer
            .push(Write::outbox(self.state.workspace.clone(), op));
    }

    /// The saved draft of a conversation's composer.
    pub fn draft(&self, c: &ConversationId) -> Option<ComposedText> {
        self.drafts
            .get(&DraftKey {
                conversation: c.clone(),
                thread: None,
            })
            .map(|(b, _)| b.clone())
    }

    /// Whether the saved drafts were read (a composer opened before that gets
    /// its draft when they arrive).
    pub fn drafts_loaded(&self) -> bool {
        self.drafts_loaded
    }

    /// Saves the draft of `c` (a blank one deletes it). Called when the
    /// conversation is left, never on a timer.
    pub fn set_draft(&mut self, c: &ConversationId, body: ComposedText, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        let key = DraftKey {
            conversation: c.clone(),
            thread: None,
        };
        let body = (!body.text.trim().is_empty()).then_some(body);
        // An unchanged body keeps its edit time and costs no write. Nothing
        // known to delete (a blank body, no draft in memory) touches nothing:
        // the store may hold one that has not been read yet.
        let edited = match (&body, self.drafts.get(&key)) {
            (Some(b), Some((old, _))) if old == b => return,
            (None, None) => return,
            _ => components::now_secs(cx),
        };
        self.drafts_touched.insert(key.clone());
        match &body {
            Some(b) => {
                self.drafts.insert(key.clone(), (b.clone(), edited));
            }
            None => {
                self.drafts.remove(&key);
            }
        }
        self.writer.push(Write::draft(
            self.state.workspace.clone(),
            key,
            body,
            edited,
        ));
    }

    /// Writes the open composer's draft (`None`: it has nothing to say about
    /// the stored one) and answers, once every write pushed so far settled,
    /// whether the store took it. A body unchanged in this tab is written only
    /// if its last write failed: another tab may have saved a newer one.
    pub(crate) fn save_draft_now(
        &mut self,
        open: Option<(ConversationId, ComposedText)>,
        cx: &mut Context<Self>,
    ) -> futures::future::BoxFuture<'static, bool> {
        if self.closed {
            return futures::future::ready(false).boxed();
        }
        let open = open.map(|(c, body)| {
            let key = DraftKey {
                conversation: c,
                thread: None,
            };
            (key, body)
        });
        let open_key = open.as_ref().map(|(key, _)| key.clone());
        let answer = open.and_then(|(key, body)| {
            let body = (!body.text.trim().is_empty()).then_some(body);
            let kept = self.drafts.get(&key);
            let unchanged = kept.map(|(old, _)| old) == body.as_ref();
            if unchanged
                && !self
                    .writer
                    .failed_drafts(&self.state.workspace)
                    .contains(&key)
            {
                return None;
            }
            let edited = match kept {
                Some((_, at)) if unchanged => *at,
                _ => components::now_secs(cx),
            };
            self.drafts_touched.insert(key.clone());
            match &body {
                Some(b) => {
                    self.drafts.insert(key.clone(), (b.clone(), edited));
                }
                None => {
                    self.drafts.remove(&key);
                }
            }
            Some(
                self.writer
                    .draft_answered(self.state.workspace.clone(), key, body, edited),
            )
        });
        self.write_failed_drafts(open_key.as_ref());
        // Drafts of conversations left just before may still be in flight.
        let flushed = self.writer.flushed();
        async move {
            let taken = match answer {
                Some(a) => a.await.unwrap_or(false),
                None => true,
            };
            flushed.await.is_ok() && taken
        }
        .boxed()
    }

    /// Tries once more to write the drafts in memory that the store refused
    /// (not `open`, which is written apart).
    fn write_failed_drafts(&self, open: Option<&DraftKey>) {
        for key in self.writer.failed_drafts(&self.state.workspace) {
            if Some(&key) == open {
                continue;
            }
            if let Some((body, edited)) = self.drafts.get(&key) {
                let ws = self.state.workspace.clone();
                let write = Write::draft(ws, key, Some(body.clone()), *edited);
                self.writer.push(write);
            }
        }
    }

    /// Whether a draft or an unsent message in memory could not be written.
    pub(crate) fn holds_failed_writes(&self) -> bool {
        let ws = &self.state.workspace;
        let drafts = self.writer.failed_drafts(ws);
        drafts.iter().any(|k| self.drafts.contains_key(k)) || self.writer.failed_outbox(ws)
    }

    /// Whether a draft or an unsent message is still on its way to the store.
    pub(crate) fn holds_unsettled_writes(&self) -> bool {
        self.writer.unsettled(&self.state.workspace)
    }

    /// Unsent text a reload would discard apart from the open composer's:
    /// thread replies (not the one of `open_thread`, whose composer says), and
    /// where nothing outlives the tab the drafts and unsent messages too.
    pub(crate) fn holds_unsent_text(&self, open_thread: Option<&MessageId>) -> bool {
        self.thread_drafts
            .iter()
            .any(|(root, _)| Some(root) != open_thread)
            || (!self.durable && (!self.drafts.is_empty() || !self.state.outbox().is_empty()))
    }

    /// Whether what is stored outlives the tab (see [`crate::Started`]).
    pub(crate) fn set_durable(&mut self, durable: bool) {
        self.durable = durable;
    }

    pub(crate) fn durable(&self) -> bool {
        self.durable
    }

    /// Adds the recent searches the store held behind the ones made since.
    fn merge_recent_searches(&mut self, stored: Vec<Arc<str>>) {
        for q in stored {
            if !self.recent_searches.contains(&q) {
                self.recent_searches.push(q);
            }
        }
        self.recent_searches.truncate(::store::RECENT_SEARCH_CAP);
    }

    /// Records a search the user opened a hit with: it leads the recent
    /// searches (a repeat moves up) and the store keeps it.
    pub(super) fn search_used(&mut self, query: &str, cx: &mut Context<Self>) {
        let q: Arc<str> = Arc::from(query.trim());
        if self.closed || q.is_empty() {
            return;
        }
        self.recent_searches.retain(|r| *r != q);
        self.recent_searches.insert(0, q.clone());
        self.recent_searches.truncate(::store::RECENT_SEARCH_CAP);
        self.writer.push(Write::SearchUsed {
            ws: self.state.workspace.clone(),
            query: q,
            at_ms: components::now(cx).as_millisecond(),
        });
        cx.notify();
    }

    /// Forgets the recent searches, here and in the store.
    pub(super) fn clear_recent_searches(&mut self, cx: &mut Context<Self>) {
        if self.closed {
            return;
        }
        self.recent_searches.clear();
        self.writer
            .push(Write::ClearSearches(self.state.workspace.clone()));
        cx.notify();
    }

    /// Adds the drafts the store held. One saved or deleted this session wins.
    fn merge_drafts(&mut self, all: Vec<::store::Draft>, cx: &mut Context<Self>) {
        let mut changed = false;
        for (key, body, at) in all {
            if self.drafts_touched.contains(&key) {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(e) = self.drafts.entry(key) {
                e.insert((body, at));
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// Sign-out: closes the session's side of the store and wipes what the
    /// store holds for this workspace, rows memory never read included. A
    /// send settling or a read answering later finds the session closed and
    /// changes nothing. Answers once the wipe settled.
    pub(super) fn forget_kept(&mut self) -> futures::channel::oneshot::Receiver<()> {
        self.closed = true;
        self.catch_up_queue.clear();
        self.drop_search();
        self.drafts.clear();
        self.recent_searches.clear();
        self.writer.push(Write::Wipe(self.state.workspace.clone()));
        self.writer.flushed()
    }
}
