//! The session's store: what is kept between sessions of one workspace (the
//! outbox of unsent messages and the composers' drafts) and the one ordered
//! writer that gets it there. The reducer's `Persist` effects go through the
//! same writer, so the store sees every write in the order it was emitted.

use super::*;

use ::effects::{Write, Writer};
use domain::{ComposedText, DraftKey, OutboxOp};

impl WebSession {
    /// The writer's task, spawned once at start.
    pub(super) fn start_writer(store: Arc<dyn ::store::Store>, cx: &mut Context<Self>) -> Writer {
        let (writer, work) = Writer::new(store);
        cx.spawn(async move |_, _| work.await).detach();
        writer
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
                s.drafts_loaded = true;
                // The open composer may be waiting for its draft.
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        self.drafts.clear();
        self.writer.push(Write::Wipe(self.state.workspace.clone()));
        self.writer.flushed()
    }
}
