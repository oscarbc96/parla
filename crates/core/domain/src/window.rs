use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::ids::{ClientMsgId, MessageId, MessageTs};
use crate::model::{DeliveryState, Message};

/// Rows the provider has not confirmed (pending or failed) carry a local ts,
/// which a busy server may stamp later than: they sort after every confirmed
/// row, in send order, so a confirmed send never lands above a queued one.
fn local(m: &Message) -> bool {
    m.state != DeliveryState::Delivered
}

fn order_key(m: &Message) -> (bool, &MessageTs) {
    (local(m), &m.id.ts)
}

/// Source of [`MessageWindow::revision`] values: no two changes share one,
/// in this window or another, so a window that was dropped and made again
/// never repeats a revision its reader has seen.
static NEXT_REV: AtomicU64 = AtomicU64::new(1);

fn next_rev() -> u64 {
    NEXT_REV.fetch_add(1, Ordering::Relaxed)
}

/// Why a window may be missing messages after `after`, the newest delivered
/// row it held when marked (`None`: it held none).
#[derive(Clone, Debug)]
struct Unconfirmed {
    after: Option<MessageTs>,
    /// The rows came from the store; otherwise a reconnect.
    stored: bool,
}

/// Bounded view of one conversation's newest messages: confirmed rows in ts
/// order, then the unconfirmed ones in ts order.
#[derive(Clone, Debug)]
pub struct MessageWindow {
    msgs: VecDeque<Message>,
    capacity: usize,
    has_more_before: bool,
    /// Newer messages exist beyond the held ones (a detached window).
    has_more_after: bool,
    /// A history page has arrived (even an empty one), so an empty window
    /// means an empty conversation, not one still loading.
    loaded: bool,
    /// The rows came from the store and no newest page has reconciled them
    /// with the server yet (see [`Self::is_painted`]).
    painted: bool,
    /// The newest confirmed row held when the window was painted: what a
    /// newest page is compared with (a live post landing later is above it).
    painted_top: Option<MessageTs>,
    /// Set until it is known that no message was missed after some row.
    unconfirmed: Option<Unconfirmed>,
    /// A reconnect happened and no newest page has landed since: edits,
    /// reactions and deletes made while away may be missing.
    stale: bool,
    /// The newest confirmed row held at that reconnect, while stale: what the
    /// refetched page lacks up to it was deleted.
    stale_top: Option<MessageTs>,
    /// See [`Self::revision`].
    rev: u64,
    /// See [`Self::loads`].
    loads: u64,
}

impl MessageWindow {
    pub fn new(capacity: usize) -> Self {
        Self {
            msgs: VecDeque::new(),
            capacity: capacity.max(1),
            has_more_before: false,
            has_more_after: false,
            loaded: false,
            painted: false,
            painted_top: None,
            unconfirmed: None,
            stale: false,
            stale_top: None,
            rev: next_rev(),
            loads: 0,
        }
    }

    /// Changes whenever the window does: a message added, replaced, removed
    /// or handed out for editing, or one of its flags flipped. A reader that
    /// saw this value has nothing to mirror again. A clone keeps it.
    pub fn revision(&self) -> u64 {
        self.rev
    }

    /// Changes whenever rows came in from a load (the store, a history page,
    /// a catch-up or a refetch) and not from a live event: a view that sees a
    /// new value shows what changed without announcing it.
    pub fn loads(&self) -> u64 {
        self.loads
    }

    /// Marks the change just made as a load (see [`Self::loads`]).
    pub(crate) fn note_load(&mut self) {
        self.touch();
        self.loads = self.rev;
    }

    fn touch(&mut self) {
        self.rev = next_rev();
    }

    pub fn messages(&self) -> &[Message] {
        // Kept contiguous by `insert` (make_contiguous on every mutation).
        self.msgs.as_slices().0
    }

    /// The row an older page is asked before: the first row held, in any
    /// delivery state. Every host asks below this ts, and the reducer joins an
    /// older page only when its `before` is still this one.
    pub fn older_anchor(&self) -> Option<&MessageTs> {
        self.msgs.front().map(|m| &m.id.ts)
    }

    pub fn has_more_before(&self) -> bool {
        self.has_more_before
    }

    pub fn has_more_after(&self) -> bool {
        self.has_more_after
    }

    /// Showing the newest messages of the conversation (not detached).
    pub fn is_live(&self) -> bool {
        !self.has_more_after
    }

    #[cfg(not(feature = "test-support"))]
    pub(crate) fn set_has_more_after(&mut self, v: bool) {
        if self.has_more_after != v {
            self.has_more_after = v;
            self.touch();
        }
    }

    /// Test helper: detach the window from the live end.
    #[cfg(feature = "test-support")]
    pub fn set_has_more_after(&mut self, v: bool) {
        if self.has_more_after != v {
            self.has_more_after = v;
            self.touch();
        }
    }

    /// History has been fetched at least once.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// The rows were painted from the store and the server has not answered
    /// with their newest page yet: edits, deletes and reactions made since
    /// are unknown. Only a host that asks for it sets this
    /// (`Input::KeptPainted`).
    pub fn is_painted(&self) -> bool {
        self.painted
    }

    pub(crate) fn set_painted(&mut self, v: bool) {
        self.painted_top = v.then(|| self.newest_delivered_ts().cloned()).flatten();
        if self.painted != v {
            self.painted = v;
            self.touch();
        }
    }

    /// The newest confirmed row the store painted (see [`Self::is_painted`]).
    pub(crate) fn painted_top(&self) -> Option<&MessageTs> {
        self.painted_top.as_ref()
    }

    /// The confirmed top-level rows the store painted (up to
    /// [`Self::painted_top`]): what a server that holds nothing no longer has.
    pub(crate) fn painted_rows(&self) -> Vec<MessageId> {
        let Some(top) = &self.painted_top else {
            return Vec::new();
        };
        self.msgs
            .iter()
            .filter(|m| !local(m) && m.thread_root.is_none() && m.id.ts <= *top)
            .map(|m| m.id.clone())
            .collect()
    }

    pub(crate) fn mark_loaded(&mut self) {
        if !self.loaded {
            self.loaded = true;
            self.touch();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.msgs.is_empty()
    }

    /// The highest ts held, confirmed or local.
    pub fn newest_ts(&self) -> Option<&MessageTs> {
        let last = self.msgs.back().map(|m| &m.id.ts);
        last.max(self.newest_delivered_ts())
    }

    pub(crate) fn set_has_more_before(&mut self, v: bool) {
        if self.has_more_before != v {
            self.has_more_before = v;
            self.touch();
        }
    }

    /// Replaces the contents with `msgs` (ascending), keeping at most
    /// `capacity` of them: the ones nearest `keep` when it is held.
    pub(crate) fn replace(
        &mut self,
        mut msgs: Vec<Message>,
        keep: Option<&MessageId>,
        before: bool,
        after: bool,
    ) {
        msgs.sort_by(|a, b| order_key(a).cmp(&order_key(b)));
        let pos = keep
            .and_then(|k| msgs.iter().position(|m| &m.id == k))
            .unwrap_or(msgs.len().saturating_sub(1));
        let extra = msgs.len().saturating_sub(self.capacity);
        let (mut before, mut after) = (before, after);
        if extra > 0 {
            // Trim evenly around `keep`, taking from the farther side first.
            let mut left = pos;
            let mut right = msgs.len() - 1 - pos;
            let (mut drop_l, mut drop_r) = (0, 0);
            for _ in 0..extra {
                if left >= right {
                    left -= 1;
                    drop_l += 1;
                } else {
                    right -= 1;
                    drop_r += 1;
                }
            }
            msgs.truncate(msgs.len() - drop_r);
            msgs.drain(..drop_l);
            before |= drop_l > 0;
            after |= drop_r > 0;
        }
        self.msgs = msgs.into();
        self.msgs.make_contiguous();
        self.has_more_before = before;
        self.has_more_after = after;
        self.painted = false;
        self.painted_top = None;
        self.unconfirmed = None;
        self.touch();
    }

    /// Index of the message with this id. Each part (confirmed, then local)
    /// is ts-sorted, so only the runs of equal ts values are scanned.
    fn index_of(&self, id: &MessageId) -> Option<usize> {
        [false, true].into_iter().find_map(|l| {
            let start = self
                .msgs
                .partition_point(|x| (local(x), &x.id.ts) < (l, &id.ts));
            self.msgs
                .iter()
                .enumerate()
                .skip(start)
                .take_while(|(_, x)| local(x) == l && x.id.ts == id.ts)
                .find(|(_, x)| x.id == *id)
                .map(|(i, _)| i)
        })
    }

    /// The caller may change the message, so finding it counts as a change.
    pub(crate) fn get_mut(&mut self, id: &MessageId) -> Option<&mut Message> {
        let i = self.index_of(id)?;
        self.touch();
        self.msgs.get_mut(i)
    }

    pub(crate) fn remove(&mut self, id: &MessageId) -> bool {
        match self.index_of(id) {
            Some(i) => {
                self.msgs.remove(i);
                self.msgs.make_contiguous();
                self.touch();
                true
            }
            None => false,
        }
    }

    /// Drops the unsent row of this send, if one is held.
    pub(crate) fn remove_unsent(&mut self, id: &ClientMsgId) -> bool {
        let found = self
            .msgs
            .iter()
            .find(|m| local(m) && m.client_msg_id.as_ref() == Some(id))
            .map(|m| m.id.clone());
        found.is_some_and(|m| self.remove(&m))
    }

    /// A confirmed (non-pending) message with this id is held.
    pub(crate) fn has_delivered(&self, id: &MessageId) -> bool {
        self.msgs
            .iter()
            .any(|m| &m.id == id && m.state == DeliveryState::Delivered)
    }

    /// Newest message the provider has confirmed (pending ones carry local ts).
    pub fn newest_delivered_ts(&self) -> Option<&MessageTs> {
        self.msgs
            .iter()
            .rev()
            .find(|m| m.state == DeliveryState::Delivered)
            .map(|m| &m.id.ts)
    }

    /// Whether the held rows may miss changes made while the host was away.
    pub(crate) fn is_stale(&self) -> bool {
        self.stale
    }

    /// Nothing draws this, so no revision changes.
    pub(crate) fn set_stale(&mut self, stale: bool) {
        self.stale = stale;
        // A later reconnect moves the bound: rows held by then can have been
        // deleted in its gap.
        self.stale_top = stale.then(|| self.newest_delivered_ts().cloned()).flatten();
    }

    /// See [`Self::stale`].
    pub(crate) fn stale_top(&self) -> Option<&MessageTs> {
        self.stale_top.as_ref()
    }

    /// Messages may have been missed from here on (a reconnect). The row of
    /// an earlier mark stays.
    pub(crate) fn mark_unconfirmed(&mut self) {
        let after = match self.unconfirmed.take() {
            Some(mark) => mark.after,
            None => self.newest_delivered_ts().cloned(),
        };
        self.unconfirmed = Some(Unconfirmed {
            after,
            stored: false,
        });
    }

    /// The rows came from the store, which may stop short of what was posted
    /// since. A reconnect mark already there stays as it is.
    pub(crate) fn mark_stored(&mut self) {
        if self.unconfirmed.is_none() {
            self.unconfirmed = Some(Unconfirmed {
                after: self.newest_delivered_ts().cloned(),
                stored: true,
            });
        }
    }

    /// The newest row the store gave, while its mark ([`Self::mark_stored`])
    /// is set.
    pub(crate) fn stored_top(&self) -> Option<&MessageTs> {
        self.unconfirmed
            .as_ref()
            .filter(|mark| mark.stored)
            .and_then(|mark| mark.after.as_ref())
    }

    /// Clears the mark if nothing newer than it exists (`latest`), or, with
    /// `None`, because the missed messages arrived.
    pub(crate) fn confirm(&mut self, latest: Option<&MessageTs>) {
        if let Some(mark) = &self.unconfirmed
            && latest.is_none_or(|l| mark.after.as_ref().is_some_and(|m| l <= m))
        {
            self.unconfirmed = None;
            self.touch();
        }
    }

    /// A newest page from the server landed. It settles a store mark when it
    /// reaches the marked row or nothing is older than it; a reconnect mark
    /// stays, as the page may have been asked for before the reconnect.
    pub(crate) fn confirm_stored(&mut self, page: &[Message], has_more: bool) {
        if let Some(Unconfirmed {
            after,
            stored: true,
        }) = &self.unconfirmed
            && (!has_more
                || after
                    .as_ref()
                    .is_some_and(|a| page.iter().any(|m| m.id.ts <= *a)))
        {
            self.unconfirmed = None;
            self.touch();
        }
    }

    /// Since a reconnect, or since the rows came from the store, nothing has
    /// said that no message was missed.
    pub fn may_have_hole(&self) -> bool {
        self.unconfirmed.is_some()
    }

    pub(crate) fn find_client(&self, id: &ClientMsgId) -> Option<MessageId> {
        self.msgs
            .iter()
            .find(|m| m.client_msg_id.as_ref() == Some(id))
            .map(|m| m.id.clone())
    }

    /// Insert in ts order, replacing a message with the same id or the same
    /// client id. Drops the oldest past capacity and flags `has_more_before`.
    pub(crate) fn insert(&mut self, m: Message) {
        self.insert_evicting(m, false);
    }

    /// Inserts a history page. A page that ends at or before the oldest held
    /// row is an older one: past capacity the window drops its newest
    /// confirmed rows to keep it, and is detached (`has_more_after`). Unsent
    /// rows are never dropped for it. Any other page drops the oldest, as
    /// [`Self::insert`] does.
    pub(crate) fn insert_page(&mut self, page: &[Message]) {
        // Only a confirmed row bounds the history held; local rows sort last.
        let older = self.msgs.front().filter(|f| !local(f)).is_some_and(|f| {
            let oldest = order_key(f);
            page.iter().all(|m| order_key(m) <= oldest)
        });
        for m in page {
            self.insert_evicting(m.clone(), older);
        }
    }

    /// A page wholly below the held confirmed rows: an older one.
    pub(crate) fn is_older_page(&self, page: &[Message]) -> bool {
        self.msgs
            .front()
            .filter(|f| !local(f))
            .is_some_and(|f| page.iter().all(|m| m.id.ts < f.id.ts))
    }

    /// The confirmed top-level rows a refetched newest page should hold but
    /// does not (deleted remotely): those from the page's oldest row (all
    /// below when the page ends the history) up to its newest, or up to
    /// `seen`, the newest row held at the reconnect, when that is higher.
    /// Rows above both (a post landed meanwhile) and unsent rows stay, and so
    /// do all rows of a detached window or for an empty page. Rows hold no
    /// ephemeral kind, so none needs skipping.
    pub(crate) fn missing_from(
        &self,
        page: &[Message],
        has_more: bool,
        seen: Option<&MessageTs>,
    ) -> Vec<MessageId> {
        let (Some(lo), Some(hi)) = (
            page.iter().map(|m| &m.id.ts).min(),
            page.iter().map(|m| &m.id.ts).max(),
        ) else {
            return Vec::new();
        };
        if self.has_more_after {
            return Vec::new();
        }
        let hi = seen.map_or(hi, |s| hi.max(s));
        self.msgs
            .iter()
            .filter(|m| {
                !local(m)
                    && m.thread_root.is_none()
                    && (!has_more || m.id.ts >= *lo)
                    && m.id.ts <= *hi
                    && !page.iter().any(|p| p.id == m.id)
            })
            .map(|m| m.id.clone())
            .collect()
    }

    fn insert_evicting(&mut self, m: Message, newest: bool) {
        if let Some(c) = &m.client_msg_id
            && let Some(old) = self.find_client(c)
        {
            self.remove(&old);
        }
        self.remove(&m.id);
        let key = order_key(&m);
        let pos = self.msgs.partition_point(|x| order_key(x) <= key);
        self.msgs.insert(pos, m);
        while self.msgs.len() > self.capacity {
            if newest {
                // Unsent rows stay to be retried: with no confirmed row left
                // to drop, the window holds them past its capacity.
                let Some(i) = self.msgs.iter().rposition(|x| !local(x)) else {
                    break;
                };
                self.msgs.remove(i);
                self.has_more_after = true;
            } else {
                self.msgs.pop_front();
                self.has_more_before = true;
            }
        }
        self.msgs.make_contiguous();
        self.touch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{cmid, msg};

    fn local(t: &str, id: &str) -> Message {
        let mut m = msg("c1", t, id);
        m.client_msg_id = Some(cmid(id));
        m.state = DeliveryState::Pending;
        m
    }

    /// A local row and a confirmed row with the same ts share an id (the
    /// parts are searched separately): the confirmed one replaces the local
    /// one instead of sitting next to it.
    #[test]
    fn index_of_finds_a_local_row_with_the_ts_of_a_confirmed_one() {
        let mut w = MessageWindow::new(10);
        w.insert(msg("c1", "9.000000", "before"));
        w.insert(local("10.000000", "p"));
        w.insert(msg("c1", "11.000000", "after"));
        let id = w.find_client(&cmid("p")).unwrap();
        assert!(w.get_mut(&id).is_some(), "found in the local part");
        w.insert(msg("c1", "10.000000", "x"));
        let texts: Vec<&str> = w.messages().iter().map(|m| &*m.text).collect();
        assert_eq!(texts, ["before", "x", "after"]);
        assert!(w.has_delivered(&id));
        assert!(w.remove(&id));
        assert_eq!(w.messages().len(), 2);
    }

    /// Every change gives the window a revision it never had; reading it or
    /// asking for what it already is does not.
    #[test]
    fn every_mutator_changes_the_revision() {
        let mut w = MessageWindow::new(2);
        let mut seen = vec![w.revision()];
        let mut changed = |w: &MessageWindow, what: &str| {
            assert!(!seen.contains(&w.revision()), "{what} changes the revision");
            seen.push(w.revision());
        };
        w.insert(msg("c1", "1.000000", "a"));
        changed(&w, "insert");
        // The same id again is a replaced message.
        w.insert(msg("c1", "1.000000", "a2"));
        changed(&w, "insert over the same id");
        let id = w.messages()[0].id.clone();
        w.get_mut(&id).unwrap().text = "edited".into();
        changed(&w, "get_mut");
        w.set_has_more_before(true);
        changed(&w, "set_has_more_before");
        w.set_has_more_after(true);
        changed(&w, "set_has_more_after");
        w.mark_loaded();
        changed(&w, "mark_loaded");
        w.replace(vec![msg("c1", "2.000000", "b")], None, false, false);
        changed(&w, "replace");
        w.insert_page(&[msg("c1", "1.500000", "older")]);
        changed(&w, "insert_page");
        w.insert_page(&[msg("c1", "1.000000", "oldest")]);
        changed(&w, "insert_page past capacity");
        assert!(w.has_more_after(), "the newest row made room");
        w.replace(vec![msg("c1", "2.000000", "b")], None, false, false);
        w.insert(local("3.000000", "p"));
        changed(&w, "insert of an unsent row");
        assert!(w.remove_unsent(&cmid("p")));
        changed(&w, "remove_unsent");
        assert!(!w.remove_unsent(&cmid("p")));
        let id = w.messages()[0].id.clone();
        assert!(w.remove(&id));
        changed(&w, "remove");

        // No change, no new revision.
        let rev = w.revision();
        assert!(!w.remove(&id));
        assert!(w.get_mut(&id).is_none());
        w.set_has_more_before(w.has_more_before());
        w.set_has_more_after(w.has_more_after());
        w.mark_loaded();
        let _ = (w.messages(), w.newest_ts(), w.is_live(), w.clone());
        assert_eq!(w.revision(), rev);
        assert_ne!(MessageWindow::new(2).revision(), rev, "a new window");
    }

    #[test]
    fn newest_delivered_ignores_local_rows_at_the_bottom() {
        let mut w = MessageWindow::new(10);
        w.insert(msg("c1", "10.000000", "x"));
        w.insert(local("5.000000", "p"));
        assert_eq!(w.messages().last().map(|m| &*m.text), Some("p"));
        assert_eq!(w.newest_delivered_ts().map(|t| &*t.0), Some("10.000000"));
        assert_eq!(w.newest_ts().map(|t| &*t.0), Some("10.000000"));
    }
}
