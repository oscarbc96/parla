//! Thread windows: replies live in their own window, keyed by the root.

use std::sync::Arc;

use crate::ids::{ConversationId, MessageId, MessageTs};
use crate::model::{HistoryPage, Message, PersistOp};
use crate::reduce::{Changed, Effect, window};
use crate::state::WorkspaceState;
use crate::window::MessageWindow;

/// At most this many reply authors are listed in a thread summary.
pub const MAX_SUMMARY_AUTHORS: usize = 3;

/// The words of the "N replies" row under a thread root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSummary {
    /// `"1 reply"` or `"N replies"`.
    pub label: String,
    /// Relative time of the latest reply, e.g. `"5 minutes ago"`; empty when
    /// unknown.
    pub latest: String,
}

/// Whether `m` shows a summary row: a thread root with replies.
pub fn has_summary(m: &Message) -> bool {
    m.thread_root.is_none() && m.reply_count > 0
}

/// The label and latest-reply time of the thread rooted at `m`, if it has
/// replies.
pub fn summary_for(m: &Message, now: i64, l: &i18n::Localizer) -> Option<ThreadSummary> {
    if !has_summary(m) {
        return None;
    }
    let latest = m
        .latest_reply
        .as_ref()
        .and_then(crate::timeline::secs)
        .map(|t| crate::timeline::relative_time(t, now, l))
        .unwrap_or_default();
    Some(ThreadSummary {
        label: crate::timeline::replies_text(m.reply_count, l).into_owned(),
        latest,
    })
}

/// The names of the reply authors a summary lists for `m`: up to
/// [`MAX_SUMMARY_AUTHORS`] of `m.reply_users`, in order, each the member's name
/// (shared) or the neutral placeholder while unresolved.
pub fn summary_author_names<'a>(
    m: &Message,
    member: impl Fn(&crate::UserId) -> Option<&'a crate::Member>,
    l: &i18n::Localizer,
) -> Vec<Arc<str>> {
    m.reply_users
        .iter()
        .take(MAX_SUMMARY_AUTHORS)
        .map(|u| crate::timeline::author_name(member(u), l))
        .collect()
}

/// One open thread: the root (when known) and its replies in ts order.
#[derive(Clone, Debug)]
pub struct ThreadWindow {
    pub root: Option<Message>,
    pub replies: MessageWindow,
    /// The reply to scroll to and highlight once (set by a jump).
    pub jump: Option<MessageId>,
    /// Open viewers (main panel and pop-outs); the thread is dropped when the
    /// last one closes.
    pub viewers: u32,
    /// Where this thread was last marked read (by us while held, or the
    /// provider's cursor from a load): the replies up to it have already left
    /// the conversation's thread mention count.
    pub read_to: Option<MessageTs>,
    /// Shown where the user has not looked yet (a pane restored without the
    /// focus): nothing is marked read until `Input::ThreadShown`.
    pub held: bool,
}

pub(crate) fn root_id(conversation: &ConversationId, root: &MessageTs) -> MessageId {
    MessageId {
        conversation: conversation.clone(),
        ts: root.clone(),
    }
}

/// Get or create the window for `root`, seeding the root from the channel.
pub(crate) fn entry<'a>(state: &'a mut WorkspaceState, root: &MessageId) -> &'a mut ThreadWindow {
    if !state.threads.contains_key(root) {
        let held = state
            .windows
            .get(&root.conversation)
            .and_then(|w| w.messages().iter().find(|m| m.id == *root).cloned());
        let cap = state.window_capacity;
        let read_to = state.thread_reads.get(root).cloned();
        state.threads.insert(
            root.clone(),
            ThreadWindow {
                root: held,
                replies: MessageWindow::new(cap),
                jump: None,
                viewers: 0,
                read_to,
                held: false,
            },
        );
    }
    state.threads.get_mut(root).expect("inserted above")
}

/// What a walk over the copies of one message reached.
#[derive(Default)]
pub(crate) struct Touched {
    /// Any copy of the message is held (changed or not).
    pub held: bool,
    /// The channel window's copy changed.
    pub timeline: bool,
    /// Roots of the open threads whose copy (reply or root) changed.
    pub threads: Vec<MessageId>,
    /// The `referenced` copy changed.
    pub referenced: bool,
}

impl Touched {
    pub(crate) fn merge(&mut self, t: Touched) {
        self.held |= t.held;
        self.timeline |= t.timeline;
        self.referenced |= t.referenced;
        for r in t.threads {
            if !self.threads.contains(&r) {
                self.threads.push(r);
            }
        }
    }

    /// Whether any copy in a view (window or thread) changed.
    pub(crate) fn in_view(&self) -> bool {
        self.timeline || !self.threads.is_empty()
    }

    /// Repaint what changed: the channel timeline and the touched threads.
    pub(crate) fn emit(&self, id: &MessageId, fx: &mut Vec<Effect>) {
        if self.timeline {
            fx.push(Effect::Changed(Changed::Timeline(id.conversation.clone())));
        }
        for r in &self.threads {
            fx.push(Effect::Changed(Changed::Thread(r.clone())));
        }
    }
}

/// Runs `f` on every held copy of `id`: the channel window's, each open
/// thread's reply or root, and the `referenced` one. `f` returns whether it
/// changed the copy. The single walker for edits, reactions, flags and file
/// changes, so no copy is missed.
pub(crate) fn for_each_copy(
    state: &mut WorkspaceState,
    id: &MessageId,
    mut f: impl FnMut(&mut Message) -> bool,
) -> Touched {
    let mut t = Touched::default();
    if let Some(m) = state
        .windows
        .get_mut(&id.conversation)
        .and_then(|w| w.get_mut(id))
    {
        t.held = true;
        t.timeline = f(m);
    }
    for (key, th) in state.threads.iter_mut() {
        let mut hit = false;
        if let Some(m) = th.root.as_mut().filter(|m| m.id == *id) {
            t.held = true;
            hit |= f(m);
        }
        if let Some(m) = th.replies.get_mut(id) {
            t.held = true;
            hit |= f(m);
        }
        if hit {
            t.threads.push(key.clone());
        }
    }
    if let Some(m) = state.referenced.get_mut(id) {
        t.held = true;
        t.referenced = f(m);
    }
    for m in crate::unread::held_copies(state, id) {
        f(m);
    }
    t
}

/// Puts a pending or delivered message where it belongs: replies in the
/// thread, plus the channel only when broadcast.
pub(crate) fn place(state: &mut WorkspaceState, m: Message) {
    let c = m.id.conversation.clone();
    match m.thread_root.clone() {
        Some(r) => {
            entry(state, &root_id(&c, &r)).replies.insert(m.clone());
            if m.broadcast {
                window(state, &c).insert(m);
            }
        }
        None => window(state, &c).insert(m),
    }
}

/// Removes the pending copy of a client id from every window it may be in.
pub(crate) fn remove_client(
    state: &mut WorkspaceState,
    conv: &ConversationId,
    thread: Option<&MessageTs>,
    id: &crate::ids::ClientMsgId,
) {
    let w = window(state, conv);
    if let Some(mid) = w.find_client(id) {
        w.remove(&mid);
    }
    if let Some(r) = thread
        && let Some(t) = state.threads.get_mut(&root_id(conv, r))
        && let Some(mid) = t.replies.find_client(id)
    {
        t.replies.remove(&mid);
    }
}

/// Sets the delivery state on every copy of a pending message.
pub(crate) fn set_state(
    state: &mut WorkspaceState,
    conv: &ConversationId,
    thread: Option<&MessageTs>,
    id: &crate::ids::ClientMsgId,
    ds: crate::model::DeliveryState,
) {
    let w = window(state, conv);
    if let Some(mid) = w.find_client(id)
        && let Some(m) = w.get_mut(&mid)
    {
        m.state = ds.clone();
    }
    if let Some(r) = thread
        && let Some(t) = state.threads.get_mut(&root_id(conv, r))
        && let Some(mid) = t.replies.find_client(id)
        && let Some(m) = t.replies.get_mut(&mid)
    {
        m.state = ds;
    }
}

fn bump(root: &mut Message, reply: &Message) {
    root.reply_count += 1;
    if root.latest_reply.as_ref().is_none_or(|l| *l < reply.id.ts) {
        root.latest_reply = Some(reply.id.ts.clone());
    }
    if let Some(a) = &reply.author
        && !root.reply_users.contains(a)
    {
        let mut u = root.reply_users.to_vec();
        u.push(a.clone());
        root.reply_users = Arc::from(u);
    }
}

/// A delivered reply arrived (live post or send result): file it in its
/// thread window and update the root summary wherever the root is held.
/// `create` makes the window when absent (own sends). `settled` says this
/// own send already settled (by its echo or its answer) before this copy: it
/// is counted, even when no window holds it any more.
pub(crate) fn deliver_reply(
    state: &mut WorkspaceState,
    m: &Message,
    create: bool,
    settled: bool,
    fx: &mut Vec<Effect>,
) {
    let Some(r) = m.thread_root.clone() else {
        return;
    };
    let c = m.id.conversation.clone();
    let tid = root_id(&c, &r);
    let already = settled
        || state
            .threads
            .get(&tid)
            .is_some_and(|t| t.replies.has_delivered(&m.id))
        || (m.broadcast
            && state
                .windows
                .get(&c)
                .is_some_and(|w| w.has_delivered(&m.id)));
    if create {
        entry(state, &tid);
    }
    let has_window = state.threads.contains_key(&tid);
    if let Some(t) = state.threads.get_mut(&tid) {
        t.replies.insert(m.clone());
    }
    if already {
        if has_window && !(create && release_unviewed(state, &tid)) {
            fx.push(Effect::Changed(Changed::Thread(tid)));
        }
        return;
    }
    let mut summary = None;
    let mut in_channel = false;
    if let Some(root) = state.windows.get_mut(&c).and_then(|w| w.get_mut(&tid)) {
        bump(root, m);
        summary = Some((
            root.reply_count,
            root.latest_reply.clone(),
            root.reply_users.clone(),
        ));
        in_channel = true;
    }
    if let Some(root) = state.threads.get_mut(&tid).and_then(|t| t.root.as_mut()) {
        // Keep the thread's copy in step when the channel copy is absent.
        if summary.is_none() {
            bump(root, m);
            summary = Some((
                root.reply_count,
                root.latest_reply.clone(),
                root.reply_users.clone(),
            ));
        } else if let Some((n, l, u)) = &summary {
            root.reply_count = *n;
            root.latest_reply = l.clone();
            root.reply_users = u.clone();
        }
    }
    if let Some((reply_count, latest_reply, reply_users)) = summary {
        fx.push(Effect::Persist(PersistOp::ThreadSummary {
            root: tid.clone(),
            reply_count,
            latest_reply,
            reply_users,
        }));
    }
    if in_channel {
        fx.push(Effect::Changed(Changed::Timeline(c)));
    }
    if has_window {
        if create && release_unviewed(state, &tid) {
            return;
        }
        fx.push(Effect::Changed(Changed::Thread(tid)));
    }
}

/// Drops a window nobody views once none of its replies is still pending, so
/// a send made with the panel closed does not leave a window behind. Returns
/// whether it was dropped.
fn release_unviewed(state: &mut WorkspaceState, root: &MessageId) -> bool {
    let idle = state.threads.get(root).is_some_and(|t| {
        t.viewers == 0
            && t.replies
                .messages()
                .iter()
                .all(|m| m.state == crate::model::DeliveryState::Delivered)
    });
    if idle {
        state.threads.remove(root);
    }
    idle
}

pub(crate) fn open(state: &mut WorkspaceState, root: MessageId, fx: &mut Vec<Effect>) {
    open_as(state, root, true, false, fx);
}

/// Opens the thread unread. It stays held only if nobody else views it.
pub(crate) fn open_held(state: &mut WorkspaceState, root: MessageId, fx: &mut Vec<Effect>) {
    open_as(state, root, true, true, fx);
}

/// The user looks at a held thread: what has landed of it is read.
pub(crate) fn shown(state: &mut WorkspaceState, root: MessageId, fx: &mut Vec<Effect>) {
    let Some(t) = state.threads.get_mut(&root) else {
        return;
    };
    if !std::mem::take(&mut t.held) || state.thread_reads_by_focus {
        return;
    }
    if let Some(ts) = t.replies.newest_delivered_ts().cloned() {
        seen(state, root, ts, fx);
    }
}

/// Opens the thread; `viewer` is false when it is already shown and this is
/// only a refresh (a jump to one of its replies), so one close still ends it.
pub(crate) fn open_as(
    state: &mut WorkspaceState,
    root: MessageId,
    viewer: bool,
    hold: bool,
    fx: &mut Vec<Effect>,
) {
    let t = entry(state, &root);
    t.held = hold && (t.held || t.viewers == 0);
    let held = t.held;
    if viewer || t.viewers == 0 {
        t.viewers = t.viewers.saturating_add(1);
    }
    let after = t.replies.newest_delivered_ts().cloned();
    fx.push(Effect::FetchReplies {
        root: root.clone(),
        after: after.clone(),
    });
    if let Some(ts) = after
        && !held
        && !state.thread_reads_by_focus
    {
        crate::unread::thread_read(state, &root, &ts, fx);
        fx.push(Effect::MarkThreadRead {
            root: root.clone(),
            ts,
        });
    }
    fx.push(Effect::Changed(Changed::Thread(root)));
}

/// After a reconnect: fetches again the whole thread of each open pane (not
/// only the newer replies), so replies, edits and reactions from the offline
/// gap land. Bounded by the open panes; threads nobody views are skipped.
pub(crate) fn refetch_open(state: &WorkspaceState, fx: &mut Vec<Effect>) {
    let mut roots: Vec<&MessageId> = state
        .threads
        .iter()
        .filter(|(_, t)| t.viewers > 0)
        .map(|(r, _)| r)
        .collect();
    roots.sort();
    for root in roots {
        fx.push(Effect::FetchReplies {
            root: root.clone(),
            after: None,
        });
    }
}

/// The user saw the thread up to `ts`: reads it locally and at the provider
/// unless it was already read that far.
pub(crate) fn seen(
    state: &mut WorkspaceState,
    root: MessageId,
    ts: MessageTs,
    fx: &mut Vec<Effect>,
) {
    let Some(t) = state.threads.get(&root) else {
        return;
    };
    if t.read_to.as_ref().is_some_and(|r| *r >= ts) {
        return;
    }
    crate::unread::thread_read(state, &root, &ts, fx);
    fx.push(Effect::MarkThreadRead { root, ts });
}

pub(crate) fn close(state: &mut WorkspaceState, root: &MessageId, fx: &mut Vec<Effect>) {
    let drop = if let Some(t) = state.threads.get_mut(root) {
        t.viewers = t.viewers.saturating_sub(1);
        t.viewers == 0
    } else {
        false
    };
    if drop {
        state.threads.remove(root);
        fx.push(Effect::Changed(Changed::Thread(root.clone())));
    }
}

pub(crate) fn loaded(
    state: &mut WorkspaceState,
    root: MessageId,
    page: HistoryPage,
    fx: &mut Vec<Effect>,
) {
    // A page that lands after the thread was closed has no window to fill.
    if !state.threads.contains_key(&root) {
        return;
    }
    let t = entry(state, &root);
    // The provider's own cursor (from before our mark for this open, as the
    // mark follows this load): what it holds as read has already left its
    // thread mention count, so those mentions must not leave it again.
    if let Some(read) = page.thread_read
        && t.read_to.as_ref().is_none_or(|r| *r < read)
    {
        t.read_to = Some(read);
    }
    t.replies.mark_loaded();
    let held = t.held;
    let before = t.replies.newest_delivered_ts().cloned();
    let mut replies = Vec::new();
    for m in page.messages {
        if m.id == root {
            t.root = Some(m);
        } else {
            t.replies.insert(m.clone());
            replies.push(m);
        }
    }
    t.replies.note_load();
    let after = t.replies.newest_delivered_ts().cloned();
    fx.push(Effect::Persist(PersistOp::Messages {
        conversation: root.conversation.clone(),
        messages: replies,
    }));
    if let Some(ts) = after
        && before.as_ref() != Some(&ts)
        && !held
        && !state.thread_reads_by_focus
    {
        crate::unread::thread_read(state, &root, &ts, fx);
        fx.push(Effect::MarkThreadRead {
            root: root.clone(),
            ts,
        });
    }
    fx.push(Effect::Changed(Changed::Thread(root)));
}
