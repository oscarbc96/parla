//! Unread and mention engine: pure helpers used by the reducer.

use std::collections::HashMap;

use crate::calls::{Load, Loaded};
use crate::ids::{ConversationId, MessageId, MessageTs, UserId};
use crate::model::PersistOp;
use crate::model::{
    Conversation, ConversationKind, ConversationMeta, DeliveryState, Message, ProviderError,
};
use crate::reduce::{Changed, Effect};
use crate::rich::Mention;
use crate::state::WorkspaceState;
use crate::sync_types::ConversationCounts;
use crate::user_groups::{UserGroups, mentions_my_group};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnreadTotals {
    pub conversations: u32,
    pub mentions: u32,
}

/// Which conversation has the user's attention.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Focus {
    pub conversation: ConversationId,
    pub at_bottom: bool,
    pub window_active: bool,
}

/// Direct mention of the user.
pub(crate) fn direct_mention(m: &Message, me: &UserId) -> bool {
    m.mentions
        .iter()
        .any(|x| matches!(x, Mention::User(u) if u == me))
}

/// True for `Mention::User(self)`, any broadcast, a group the user is in
/// (from `groups`), and every message in a direct or group conversation.
pub fn mentions_self(
    m: &Message,
    self_user: &UserId,
    kind: ConversationKind,
    groups: Option<&UserGroups>,
) -> bool {
    matches!(kind, ConversationKind::Direct | ConversationKind::Group)
        || direct_mention(m, self_user)
        || m.mentions
            .iter()
            .any(|x| matches!(x, Mention::Broadcast(_)))
        || mentions_my_group(&m.mentions, groups)
}

/// Mention rule for one incoming message (`muted`, from
/// `WorkspaceState::is_muted`: direct mentions only).
pub(crate) fn counts_as_mention(
    m: &Message,
    me: &UserId,
    conv: &Conversation,
    muted: bool,
    groups: &UserGroups,
) -> bool {
    if muted {
        direct_mention(m, me)
    } else {
        mentions_self(m, me, conv.kind, Some(groups))
    }
}

impl WorkspaceState {
    /// The new-messages marker the main view took when it arrived at `c`, or a
    /// pop-out's or a split pane's when the main view shows another one:
    /// `Some(None)` when `c` had nothing unread, `None` when none holds it.
    pub fn opened_marker(&self, c: &ConversationId) -> Option<Option<MessageTs>> {
        match &self.main_marker {
            Some((held, marker)) if held == c => Some(marker.clone()),
            _ => self
                .popout_marker(c)
                .or_else(|| self.pane_markers.get(c).cloned()),
        }
    }

    /// Whether a split pane without the focus shows `c`.
    pub fn is_in_pane(&self, c: &ConversationId) -> bool {
        self.pane_markers.contains_key(c)
    }

    /// What the split panes without the focus show.
    pub fn in_panes(&self) -> impl Iterator<Item = &ConversationId> {
        self.pane_markers.keys()
    }

    /// The new-messages marker of the pop-out showing `c`, `None` without one.
    pub fn popout_marker(&self, c: &ConversationId) -> Option<Option<MessageTs>> {
        self.popout_markers.get(c).cloned()
    }

    pub fn totals(&self) -> UnreadTotals {
        let mut t = UnreadTotals::default();
        // Only conversations the user is in count (a previewed channel is not).
        for c in self.conversations.values().filter(|c| c.is_member) {
            if !self.is_muted(c) && c.unread {
                t.conversations += 1;
            }
            t.mentions += c.badge();
        }
        t
    }
}

/// Most posts remembered per conversation while it is being asked for.
pub(crate) const MAX_PENDING_POSTS: usize = 20;

/// Most conversations the cache does not hold that are remembered before the
/// first bootstrap.
const MAX_EARLY_UNCACHED: usize = 200;

/// What reached a conversation before it was held.
#[derive(Clone, Debug, Default)]
pub(crate) struct PendingUnread {
    counts: Option<ConversationCounts>,
    /// A read marker that came before the first bootstrap.
    marker: Option<MessageTs>,
    /// The newest message known when the chat was closed before the first
    /// bootstrap; a later post forgets it.
    closed: Option<MessageTs>,
    /// The newest message a lookup's answer counted before the first bootstrap.
    covered: Option<MessageTs>,
    posts: Vec<HeldPost>,
}

/// A post kept until it can be counted and judged.
#[derive(Clone, Debug)]
pub(crate) struct HeldPost {
    message: Message,
    /// Not to be notified: read in its thread, or delivered again since.
    silent: bool,
    /// It raised the mention count while the mutes were not known.
    counted: bool,
}

/// The posts from before the first bootstrap that wait for the provider's
/// mutes, levels, keywords, user groups and do-not-disturb. Empty from their
/// answers on, also when they fail; bounded like `conversation_pending`, where
/// the posts come from.
#[derive(Clone, Debug, Default)]
pub(crate) struct HeldNews {
    posts: Vec<HeldPost>,
    /// The notification preferences have not answered.
    prefs: bool,
    /// The provider's keyword snapshot has not arrived.
    keywords: bool,
    /// The provider's user groups have not answered.
    groups: bool,
    /// The do-not-disturb state has not answered.
    dnd: bool,
    /// The preferences could not be read: any conversation may be muted.
    unknown: bool,
}

/// Asks for a conversation not held and remembers what reached it, if the
/// lookup is under way; `ask_for` ignores it without the capability.
fn remember_unknown(
    state: &mut WorkspaceState,
    id: &ConversationId,
    note: impl FnOnce(&mut PendingUnread),
    fx: &mut Vec<Effect>,
) {
    crate::channel_admin::ask_for(state, ConversationMeta::new(id.clone()), fx);
    if state.conversation_fetching.contains_key(id) {
        note(state.conversation_pending.entry(id.clone()).or_default());
    }
}

/// Applies what was remembered once the conversation is held: the counts
/// first, then the posts after them.
pub(crate) fn apply_pending(state: &mut WorkspaceState, p: PendingUnread, fx: &mut Vec<Effect>) {
    if let Some(k) = p.counts {
        counts_loaded(state, vec![k], true, fx);
    }
    for p in &p.posts {
        on_live_post(state, &p.message);
    }
}

/// The provider's read state from one snapshot over a held row, the one rule
/// for the counts and the bootstrap. A snapshot older than a live post must not
/// move `latest` back, nor call that post read unless its marker reaches it.
fn apply_snapshot(c: &mut Conversation, k: &ConversationCounts, marked_here: bool) {
    let newer_post = c.unread && k.latest < c.latest && k.last_read < c.latest;
    c.latest = c.latest.take().max(k.latest.clone());
    // The provider keeps the thread badge apart from the marker.
    c.thread_mentions = k.thread_mentions;
    if marked_here && c.last_read != k.last_read {
        // A mark of ours is on its way or newer than the snapshot: its marker
        // and counts are stale. Otherwise the provider's state wins, even
        // behind the local marker (marked unread elsewhere, or a mark that
        // never reached it).
        return;
    }
    c.last_read.clone_from(&k.last_read);
    if newer_post {
        c.mentions = c.mentions.max(k.mentions);
        return;
    }
    c.unread = k.unread;
    c.mentions = k.mentions;
}

/// A bootstrap row about to replace `held`: its read state goes through
/// [`apply_snapshot`], every other field stays the bootstrap's.
pub(crate) fn keep_read_state(held: &Conversation, row: &mut Conversation, marked_here: bool) {
    let k = ConversationCounts {
        conversation: row.id.clone(),
        latest: row.latest.take(),
        last_read: row.last_read.take(),
        unread: row.unread,
        mentions: row.mentions,
        thread_mentions: row.thread_mentions,
    };
    let mut merged = held.clone();
    apply_snapshot(&mut merged, &k, marked_here);
    row.latest = merged.latest;
    row.last_read = merged.last_read;
    row.unread = merged.unread;
    row.mentions = merged.mentions;
    row.thread_mentions = merged.thread_mentions;
}

pub(crate) fn counts_loaded(
    state: &mut WorkspaceState,
    all: Vec<ConversationCounts>,
    current: bool,
    fx: &mut Vec<Effect>,
) {
    for k in all {
        // The provider's thread count is the truth from here on.
        state
            .thread_reads
            .retain(|r, _| r.conversation != k.conversation);
        let marked_here = state.read_marks.contains_key(&k.conversation);
        if current
            && let (Some(w), Some(latest)) = (state.windows.get_mut(&k.conversation), &k.latest)
        {
            w.confirm(Some(latest));
        }
        if let Some(c) = state.conversations.get_mut(&k.conversation) {
            apply_snapshot(c, &k, marked_here);
            if c.mentions == k.mentions {
                // The provider's own count: nothing of ours to take back.
                for p in &mut state.held_news.posts {
                    p.counted &= p.message.id.conversation != k.conversation;
                }
            }
        } else if k.unread {
            let id = k.conversation.clone();
            remember_unknown(state, &id, |p| p.counts = Some(k), fx);
        }
    }
    // A confirmed mark has outlived the snapshot that may have predated it.
    state.read_marks.retain(|_, confirmed| !*confirmed);
    fx.push(Effect::Changed(Changed::Conversations));
}

impl PendingUnread {
    /// Whether the chat is open, when what happened here is newer than an
    /// answer whose newest message is `latest`: a close, or a channel post.
    pub(crate) fn is_open(&self, latest: Option<&MessageTs>) -> Option<bool> {
        let newer = |ts: &MessageTs| latest.is_none_or(|l| l < ts);
        if let Some(at) = &self.closed
            && (newer(at) || latest == Some(at))
        {
            return Some(false);
        }
        self.newest().is_some_and(|ts| newer(&ts)).then_some(true)
    }

    /// The newest held channel post.
    fn newest(&self) -> Option<MessageTs> {
        self.posts
            .iter()
            .filter(|p| in_channel(&p.message))
            .map(|p| p.message.id.ts.clone())
            .max()
    }

    fn push_post(&mut self, m: &Message) {
        if in_channel(m) {
            // A new message reopens a closed chat.
            self.closed = None;
        }
        self.posts.retain(|p| p.message.id != m.id);
        if self.posts.len() >= MAX_PENDING_POSTS {
            self.posts.remove(0);
        }
        self.posts.push(HeldPost {
            message: m.clone(),
            silent: false,
            counted: false,
        });
    }
}

/// A plain thread reply stays in its thread: it never changes the channel.
fn in_channel(m: &Message) -> bool {
    m.thread_root.is_none() || m.broadcast
}

/// What is kept for `c` until the first bootstrap.
fn early<'a>(state: &'a mut WorkspaceState, c: &ConversationId) -> Option<&'a mut PendingUnread> {
    if !state.conversations.contains_key(c)
        && !state.conversation_pending.contains_key(c)
        && state.conversation_pending.len() >= MAX_EARLY_UNCACHED
    {
        return None;
    }
    Some(state.conversation_pending.entry(c.clone()).or_default())
}

/// Keeps a post until the first bootstrap names the user: it is counted and
/// notified then.
pub(crate) fn hold_post(state: &mut WorkspaceState, m: &Message) {
    if let Some(p) = early(state, &m.id.conversation) {
        p.push_post(m);
    }
}

/// Before the first bootstrap, a read marker is kept for it: the bootstrap's
/// answer may be older.
pub(crate) fn hold_marker(state: &mut WorkspaceState, c: &ConversationId, ts: &MessageTs) {
    if state.self_user.is_none()
        && let Some(p) = early(state, c)
    {
        p.marker = Some(ts.clone());
    }
}

/// Before the first bootstrap, a close is kept with the newest message it
/// covers: the bootstrap's answer may be older. Reopening forgets it.
pub(crate) fn hold_open(state: &mut WorkspaceState, c: &ConversationId, open: bool) {
    if state.self_user.is_some() {
        return;
    }
    let pending = state.conversation_pending.get_mut(c);
    if open {
        if let Some(p) = pending {
            p.closed = None;
        }
        return;
    }
    let posted = pending.and_then(|p| p.newest());
    let latest = state.conversations.get(c).and_then(|x| x.latest.clone());
    if let Some(at) = posted.max(latest)
        && let Some(p) = early(state, c)
    {
        p.closed = Some(at);
    }
}

/// A lookup answered before the first bootstrap: what waits for `c` stays for
/// that bootstrap, and the new row follows it meanwhile.
pub(crate) fn looked_up(state: &mut WorkspaceState, c: &ConversationId, fx: &mut Vec<Effect>) {
    if let Some(k) = state
        .conversation_pending
        .get_mut(c)
        .and_then(|p| p.counts.take())
    {
        counts_loaded(state, vec![k], true, fx);
    }
    let (Some(p), Some(conv)) = (
        state.conversation_pending.get_mut(c),
        state.conversations.get_mut(c),
    ) else {
        return;
    };
    p.covered = conv.latest.clone().filter(|_| conv.unread);
    if let Some(open) = p.is_open(conv.latest.as_ref()) {
        conv.is_open = open;
    }
    conv.latest = conv.latest.take().max(p.newest());
}

/// The held copies of a message, so an edit reaches its notification.
pub(crate) fn held_copies<'a>(
    state: &'a mut WorkspaceState,
    id: &'a MessageId,
) -> impl Iterator<Item = &'a mut Message> {
    state
        .conversation_pending
        .get_mut(&id.conversation)
        .into_iter()
        .flat_map(|p| p.posts.iter_mut())
        .chain(state.held_news.posts.iter_mut())
        .map(|p| &mut p.message)
        .filter(move |m| m.id == *id)
}

/// The thread under `root` was read up to `ts`: its held replies are no news.
fn silence_replies(state: &mut WorkspaceState, root: &MessageId, ts: &MessageTs) {
    state
        .conversation_pending
        .get_mut(&root.conversation)
        .into_iter()
        .flat_map(|p| p.posts.iter_mut())
        .chain(state.held_news.posts.iter_mut())
        .filter(|p| {
            let m = &p.message;
            m.id.conversation == root.conversation
                && m.thread_root.as_ref() == Some(&root.ts)
                && m.id.ts <= *ts
        })
        .for_each(|p| p.silent = true);
}

/// A post delivered again while its first copy waits notifies as a live one.
pub(crate) fn delivered_again(state: &mut WorkspaceState, id: &MessageId) {
    for p in &mut state.held_news.posts {
        p.silent |= p.message.id == *id;
    }
}

/// A message deleted before the first bootstrap is not held any longer, and
/// the cached `latest` falls back from it, so the answer's own counts stand.
fn forget_early(state: &mut WorkspaceState, id: &MessageId) {
    let c = &id.conversation;
    let mut newest = None;
    if let Some(p) = state.conversation_pending.get_mut(c) {
        p.posts.retain(|p| p.message.id != *id);
        newest = p.newest();
    }
    if let Some(w) = state.windows.get(c) {
        let held = w
            .messages()
            .iter()
            .rev()
            .find(|m| m.id != *id && m.state == DeliveryState::Delivered);
        newest = newest.max(held.map(|m| m.id.ts.clone()));
    }
    if let Some(conv) = state.conversations.get_mut(c)
        && conv.latest.as_ref() == Some(&id.ts)
    {
        conv.latest = newest;
    }
}

/// A held post that is still news: someone else's, not read, and not muted
/// (unless it names the user). With `unknown` mutes every conversation is taken
/// as muted. The shell's `decide` judges the rest.
fn is_news(state: &WorkspaceState, p: &HeldPost, unknown: bool) -> bool {
    let m = &p.message;
    let (Some(me), Some(conv)) = (
        state.self_user.as_ref(),
        state.conversations.get(&m.id.conversation),
    ) else {
        return false;
    };
    !p.silent
        && m.author.as_ref() != Some(me)
        && !(in_channel(m) && conv.last_read.as_ref().is_some_and(|r| *r >= m.id.ts))
        && (!(unknown || state.is_muted(conv)) || direct_mention(m, me))
}

/// Notifies the held posts, oldest first, once nothing they are judged by is
/// still loading.
fn notify_held(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if state.held_news.prefs
        || state.held_news.keywords
        || state.held_news.groups
        || state.held_news.dnd
    {
        return;
    }
    let mut held = std::mem::take(&mut state.held_news);
    held.posts
        .sort_by(|a, b| a.message.id.ts.cmp(&b.message.id.ts));
    fx.extend(
        held.posts
            .into_iter()
            .filter(|p| is_news(state, p, held.unknown))
            .map(|p| Effect::NotifyHeld(Box::new(p.message))),
    );
}

/// The first bootstrap answered: its held posts wait for the mutes, levels,
/// keywords, user groups and do-not-disturb it asks for next, when the provider
/// keeps them.
pub(crate) fn judge_early_posts(
    state: &mut WorkspaceState,
    posts: Vec<HeldPost>,
    fx: &mut Vec<Effect>,
) {
    if posts.is_empty() {
        return;
    }
    state.held_news = HeldNews {
        posts,
        prefs: state.caps.notify_prefs,
        keywords: state.caps.notify_prefs && state.caps.notify_keywords,
        groups: state.caps.user_groups,
        dnd: state.caps.dnd,
        unknown: false,
    };
    notify_held(state, fx);
}

/// An answer the held posts may wait for, already applied. A failed one is not
/// waited for either: without the preferences only a direct mention is news,
/// without do-not-disturb the posts are judged as live ones are. A preference
/// failure also settles the keyword snapshot it would have supplied.
pub(crate) fn held_answer(
    state: &mut WorkspaceState,
    r: &Result<Loaded, (Load, ProviderError)>,
    fx: &mut Vec<Effect>,
) {
    if state.held_news.posts.is_empty() {
        return;
    }
    let held = &mut state.held_news;
    match r {
        Ok(Loaded::NotifyPrefs(_)) => {
            held.prefs = false;
            held.unknown = false;
            uncount_muted(state, fx);
        }
        Err((Load::NotifyPrefs, _)) if held.prefs => {
            held.prefs = false;
            held.keywords = false;
            held.unknown = true;
        }
        Ok(Loaded::Dnd(_)) | Err((Load::Dnd, _)) => held.dnd = false,
        _ => return,
    }
    notify_held(state, fx);
}

/// The provider's keyword snapshot arrived, after the preferences if their
/// events crossed. An identical or empty snapshot is still an answer.
pub(crate) fn held_keywords(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if state.held_news.posts.is_empty() || !state.held_news.keywords {
        return;
    }
    state.held_news.keywords = false;
    notify_held(state, fx);
}

/// The provider's user groups answered or failed, already applied when they
/// arrived. A failure judges with the cached groups, if any.
pub(crate) fn held_groups(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if state.held_news.posts.is_empty() || !state.held_news.groups {
        return;
    }
    state.held_news.groups = false;
    notify_held(state, fx);
}

/// The mutes are known: held posts of a muted conversation that do not name
/// the user leave its mention count.
fn uncount_muted(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    let Some(me) = state.self_user.clone() else {
        return;
    };
    let mut over: HashMap<ConversationId, u32> = HashMap::new();
    for p in state.held_news.posts.iter().filter(|p| p.counted) {
        let m = &p.message;
        let unread_and_muted = state
            .conversations
            .get(&m.id.conversation)
            .is_some_and(|c| {
                state.is_muted(c) && c.last_read.as_ref().is_none_or(|r| *r < m.id.ts)
            });
        if unread_and_muted && !direct_mention(m, &me) {
            *over.entry(m.id.conversation.clone()).or_default() += 1;
        }
    }
    for p in &mut state.held_news.posts {
        p.counted = false;
    }
    let mut rows = Vec::new();
    for (c, n) in over {
        if let Some(conv) = state.conversations.get_mut(&c) {
            conv.mentions = conv.mentions.saturating_sub(n);
            rows.push(conv.clone());
        }
    }
    if !rows.is_empty() {
        fx.push(Effect::Changed(Changed::Conversations));
        fx.push(Effect::Persist(PersistOp::Conversations(rows)));
    }
}

/// What arrived before the first bootstrap named the user: a marker beyond the
/// bootstrap's is applied, then the posts are counted, unless the bootstrap row
/// (`listed`: its `latest` as answered) covers them. A held post is counted
/// here or by that row, so nothing is recounted from the window, which holds it
/// too. Returns the posts, for `judge_early_posts`.
pub(crate) fn count_early_posts(
    state: &mut WorkspaceState,
    early: HashMap<ConversationId, PendingUnread>,
    listed: &HashMap<ConversationId, Option<MessageTs>>,
    fx: &mut Vec<Effect>,
) -> Vec<HeldPost> {
    let mentions =
        |s: &WorkspaceState, c: &ConversationId| s.conversations.get(c).map_or(0, |x| x.mentions);
    let mut posts = Vec::new();
    for (c, mut p) in early {
        let covered = listed.get(&c).and_then(Option::as_ref);
        let covered = covered.max(p.covered.as_ref());
        if let Some(marker) = p.marker
            && let Some(conv) = state.conversations.get_mut(&c)
            && conv.last_read.as_ref().is_none_or(|r| *r < marker)
        {
            // A marker that reaches all the row knows of reads it; past
            // that the row's own counts stand.
            if covered.is_none_or(|l| *l <= marker) {
                conv.unread = false;
                conv.mentions = 0;
            }
            conv.last_read = Some(marker);
        }
        for held in &mut p.posts {
            let m = &held.message;
            if in_channel(m) && covered.is_none_or(|l| *l < m.id.ts) {
                if let Some(conv) = state.conversations.get_mut(&c)
                    && conv.latest.as_ref().is_none_or(|l| *l < m.id.ts)
                {
                    conv.latest = Some(m.id.ts.clone());
                }
                let before = mentions(state, &c);
                live_post(state, m, fx);
                held.counted = mentions(state, &c) > before;
            }
        }
        posts.extend(p.posts);
    }
    posts
}

/// A live post by someone else: update unread/mentions. Returns nothing;
/// `live_post` follows with `maybe_mark_read`.
fn on_live_post(state: &mut WorkspaceState, m: &Message) {
    let Some(me) = state.self_user.clone() else {
        return;
    };
    if m.author.as_ref() == Some(&me) {
        return;
    }
    let Some(conv) = state.conversations.get(&m.id.conversation) else {
        return;
    };
    let muted = state.is_muted(conv);
    let Some(conv) = state.conversations.get_mut(&m.id.conversation) else {
        return;
    };
    if conv.last_read.as_ref().is_some_and(|r| *r >= m.id.ts) {
        return;
    }
    conv.unread = true;
    if counts_as_mention(m, &me, conv, muted, &state.user_groups) {
        conv.mentions += 1;
    }
}

/// A live post reached `m`'s conversation: count it, mark it read if the user
/// is looking at it, and store the row when it stays unread with a changed
/// badge. The stored row paints the sidebar after a restart, and the message
/// write alone never raises its `unread`, `mentions` or `latest`.
///
/// One row write per change of the badge, not per post: more posts in a
/// conversation already stored as unread write nothing, so the stored `latest`
/// may trail them (`store_marker` covers the marker that would trip on it).
pub(crate) fn live_post(state: &mut WorkspaceState, m: &Message, fx: &mut Vec<Effect>) {
    let c = &m.id.conversation;
    if state.self_user.is_none() {
        // Nothing can be counted before the first bootstrap says who the user
        // is: posts wait for it.
        hold_post(state, m);
        maybe_mark_read(state, c, fx);
        return;
    }
    let badge = |s: &WorkspaceState| s.conversations.get(c).map(|x| (x.unread, x.mentions));
    let before = badge(state);
    if before.is_none() && m.author != state.self_user {
        remember_unknown(state, c, |p| p.push_post(m), fx);
        return;
    }
    on_live_post(state, m);
    maybe_mark_read(state, c, fx);
    if badge(state) != before
        && let Some(conv) = state.conversations.get(c).filter(|x| x.unread)
    {
        fx.push(Effect::Persist(PersistOp::Conversations(vec![
            conv.clone(),
        ])));
    }
}

/// Stores a read marker that came from the provider. A store clears the
/// counts of a marker that reaches its stored `latest`, which trails live
/// posts (`live_post`); a conversation the marker leaves unread stores its
/// whole row instead, so the cache does not paint it as read.
pub(crate) fn store_marker(
    state: &WorkspaceState,
    conversation: ConversationId,
    ts: MessageTs,
    fx: &mut Vec<Effect>,
) {
    let op = match state.conversations.get(&conversation).filter(|c| c.unread) {
        Some(conv) => PersistOp::Conversations(vec![conv.clone()]),
        None => PersistOp::ReadMarker { conversation, ts },
    };
    fx.push(Effect::Persist(op));
}

fn is_attentive(state: &WorkspaceState, c: &ConversationId) -> bool {
    !state.lean
        && state.windows.get(c).is_none_or(|w| w.is_live())
        && state
            .focus
            .as_ref()
            .is_some_and(|f| f.conversation == *c && f.at_bottom && f.window_active)
        && !state.unread_hold.contains(c)
}

/// Emit `MarkRead` once when the focused conversation is at the bottom of an
/// active window and the newest ts is beyond `last_read`.
pub(crate) fn maybe_mark_read(
    state: &mut WorkspaceState,
    c: &ConversationId,
    fx: &mut Vec<Effect>,
) {
    if !is_attentive(state, c) {
        return;
    }
    let newest = state
        .windows
        .get(c)
        .and_then(|w| w.newest_ts().cloned())
        .into_iter()
        .chain(state.conversations.get(c).and_then(|x| x.latest.clone()))
        .max();
    let Some(ts) = newest else { return };
    let Some(conv) = state.conversations.get_mut(c) else {
        return;
    };
    if !conv.is_member {
        return;
    }
    if conv.last_read.as_ref().is_some_and(|r| *r >= ts) {
        return;
    }
    conv.last_read = Some(ts.clone());
    conv.unread = false;
    conv.mentions = 0;
    fx.push(Effect::Changed(Changed::Conversations));
    fx.push(Effect::Persist(PersistOp::ReadMarker {
        conversation: c.clone(),
        ts: ts.clone(),
    }));
    state.read_marks.insert(c.clone(), false);
    fx.push(Effect::MarkRead {
        conversation: c.clone(),
        ts,
    });
}

pub(crate) fn focus(
    state: &mut WorkspaceState,
    conversation: Option<ConversationId>,
    at_bottom: bool,
    window_active: bool,
    fx: &mut Vec<Effect>,
) {
    // Moving focus elsewhere lifts the "mark unread" hold on other
    // conversations, but not while a split pane still shows them. That includes
    // the pane just entered: the one that was left may report after the move.
    let panes = &state.pane_markers;
    let entered = state
        .main_marker
        .as_ref()
        .filter(|_| !panes.is_empty())
        .map(|(c, _)| c);
    state.unread_hold.retain(|c| {
        conversation.as_ref() == Some(c) || entered == Some(c) || panes.contains_key(c)
    });
    match conversation {
        Some(c) => {
            state.focus = Some(Focus {
                conversation: c.clone(),
                at_bottom,
                window_active,
            });
            maybe_mark_read(state, &c, fx);
            // Scrolled to the bottom of a detached window: load what follows.
            if at_bottom
                && let Some(w) = state.windows.get(&c).filter(|w| !w.is_live())
                && let Some(after) = w.newest_delivered_ts().cloned()
                && state.newer_inflight.get(&c) != Some(&after)
            {
                state.newer_inflight.insert(c.clone(), after.clone());
                fx.push(Effect::FetchNewer {
                    conversation: c,
                    after,
                });
            }
        }
        None => state.focus = None,
    }
}

/// Everything after `read` is known and is the user's own: a live window that
/// reaches back to the marker (or holds the whole conversation) and up to
/// `latest`. Own messages never make a conversation unread, so a marker that
/// trails them (the echo of an earlier mark while sending several messages)
/// leaves it read.
fn only_own_after(
    held: Option<&crate::MessageWindow>,
    read: &MessageTs,
    latest: Option<&MessageTs>,
    me: &UserId,
) -> bool {
    let Some(w) = held.filter(|w| w.is_live()) else {
        return false;
    };
    let reaches_marker =
        !w.has_more_before() || w.messages().first().is_some_and(|m| m.id.ts <= *read);
    let reaches_latest = latest.is_none_or(|l| w.newest_ts().is_some_and(|n| n >= l));
    reaches_marker
        && reaches_latest
        && w.messages()
            .iter()
            .filter(|m| m.id.ts > *read)
            .all(|m| m.author.as_ref() == Some(me))
}

/// Recompute `unread` and `mentions` from the held window after the marker moved.
/// With no window held there is nothing to count: the known mention count stays
/// while anything is unread, since the provider's count may cover messages that
/// were never loaded.
pub(crate) fn recompute(state: &mut WorkspaceState, c: &ConversationId) {
    let Some(me) = state.self_user.clone() else {
        return;
    };
    let held = state.windows.get(c);
    let groups = &state.user_groups;
    let Some(muted) = state.conversations.get(c).map(|conv| state.is_muted(conv)) else {
        return;
    };
    let Some(conv) = state.conversations.get_mut(c) else {
        return;
    };
    let Some(read) = conv.last_read.clone() else {
        return;
    };
    let latest = conv
        .latest
        .clone()
        .into_iter()
        .chain(held.and_then(|w| w.newest_ts().cloned()))
        .max();
    conv.unread = latest.as_ref().is_some_and(|l| *l > read)
        && !only_own_after(held, &read, latest.as_ref(), &me);
    conv.mentions = match held {
        _ if !conv.unread => 0,
        Some(w) => w
            .messages()
            .iter()
            .filter(|m| {
                m.id.ts > read
                    && m.author.as_ref() != Some(&me)
                    && counts_as_mention(m, &me, conv, muted, groups)
            })
            .count() as u32,
        None => conv.mentions,
    };
}

/// A message is about to be deleted: take it out of the unread state. Call
/// before it leaves the window, which is the only place that still knows
/// whether it counted as a mention. A message no window holds leaves the
/// counts alone.
pub(crate) fn on_deleted(state: &mut WorkspaceState, id: &MessageId, fx: &mut Vec<Effect>) {
    let Some(me) = state.self_user.clone() else {
        forget_early(state, id);
        return;
    };
    state.held_news.posts.retain(|p| p.message.id != *id);
    let held = state.windows.get(&id.conversation);
    let groups = &state.user_groups;
    let Some(muted) = state
        .conversations
        .get(&id.conversation)
        .map(|conv| state.is_muted(conv))
    else {
        return;
    };
    let Some(conv) = state.conversations.get_mut(&id.conversation) else {
        return;
    };
    let read = conv.last_read.clone();
    if read.as_ref().is_some_and(|r| *r >= id.ts) && conv.latest.as_ref() != Some(&id.ts) {
        return;
    }
    let before = (conv.unread, conv.mentions, conv.latest.clone());
    let unread_mention = held
        .and_then(|w| w.messages().iter().find(|m| m.id == *id))
        .is_some_and(|m| {
            read.as_ref().is_none_or(|r| m.id.ts > *r)
                && m.author.as_ref() != Some(&me)
                && counts_as_mention(m, &me, conv, muted, groups)
        });
    if unread_mention {
        conv.mentions = conv.mentions.saturating_sub(1);
    }
    // Only a live window knows what is newest once the message is gone.
    if conv.latest.as_ref() == Some(&id.ts)
        && let Some(w) = held.filter(|w| w.is_live())
    {
        conv.latest = w
            .messages()
            .iter()
            .rev()
            .find(|m| m.id != *id && m.state == DeliveryState::Delivered)
            .map(|m| m.id.ts.clone())
            .or_else(|| read.clone());
        if let Some(r) = &read
            && conv.latest.as_ref().is_none_or(|l| l <= r)
        {
            conv.unread = false;
            conv.mentions = 0;
        }
    }
    if before != (conv.unread, conv.mentions, conv.latest.clone()) {
        fx.push(Effect::Changed(Changed::Conversations));
        // The stored row paints the sidebar after a restart: a deleted mention
        // must not come back with it.
        fx.push(Effect::Persist(PersistOp::Conversations(vec![
            conv.clone(),
        ])));
    }
}

/// Marks `c` read up to `ts` whether or not it is shown.
pub(crate) fn mark_read(
    state: &mut WorkspaceState,
    c: ConversationId,
    ts: MessageTs,
    fx: &mut Vec<Effect>,
) {
    let Some(conv) = state.conversations.get_mut(&c) else {
        return;
    };
    // Reading a channel the user is not in marks nothing on the server.
    if !conv.is_member {
        return;
    }
    if conv.last_read.as_ref().is_some_and(|r| *r >= ts) {
        return;
    }
    conv.last_read = Some(ts.clone());
    conv.unread = false;
    conv.mentions = 0;
    state.unread_hold.remove(&c);
    fx.push(Effect::Persist(PersistOp::ReadMarker {
        conversation: c.clone(),
        ts: ts.clone(),
    }));
    state.read_marks.insert(c.clone(), false);
    fx.push(Effect::MarkRead {
        conversation: c,
        ts,
    });
    fx.push(Effect::Changed(Changed::Conversations));
}

/// Where `c` has been read to, when it has unreads: what a holder keeps as its
/// new-messages marker, before reading it moves that.
fn read_to(state: &WorkspaceState, c: &ConversationId) -> Option<MessageTs> {
    state
        .conversations
        .get(c)
        .and_then(|conv| conv.unread.then(|| conv.last_read.clone()).flatten())
}

/// The main view shows `c`: arriving from another conversation takes a fresh
/// marker, showing the one it holds keeps it.
pub(crate) fn capture_main_marker(state: &mut WorkspaceState, c: &ConversationId) {
    if state.main_marker.as_ref().is_none_or(|(held, _)| held != c) {
        state.main_marker = Some((c.clone(), read_to(state, c)));
    }
}

/// A pop-out shows `c`: it keeps its own marker until it closes. Opened on the
/// conversation of the main view, it starts from the main view's.
pub(crate) fn capture_popout_marker(state: &mut WorkspaceState, c: &ConversationId) {
    if !state.popout_markers.contains_key(c) {
        let marker = state.opened_marker(c).unwrap_or_else(|| read_to(state, c));
        state.popout_markers.insert(c.clone(), marker);
    }
}

/// The panes without the focus show `beside`: each keeps the marker it had,
/// or starts from the one its conversation had elsewhere. Returns the marker of
/// `entered`, whose pane has the focus now.
pub(crate) fn hold_pane_markers(
    state: &mut WorkspaceState,
    beside: Vec<ConversationId>,
    entered: Option<&ConversationId>,
) -> Option<MessageTs> {
    let mut before = std::mem::take(&mut state.pane_markers);
    let left = entered.and_then(|c| before.remove(c)).flatten();
    state.pane_markers = beside
        .into_iter()
        .map(|c| {
            let marker = before
                .remove(&c)
                .or_else(|| state.opened_marker(&c))
                .unwrap_or_else(|| read_to(state, &c));
            (c, marker)
        })
        .collect();
    left
}

/// The focus went into the pane showing `c`: what is unread there gets a fresh
/// marker, otherwise the one its pane had (`left`) stays.
pub(crate) fn capture_entered_marker(
    state: &mut WorkspaceState,
    c: &ConversationId,
    left: Option<MessageTs>,
) {
    if state.main_marker.as_ref().is_none_or(|(held, _)| held != c) {
        state.main_marker = Some((c.clone(), read_to(state, c).or(left)));
    }
}

pub(crate) fn mark_unread(state: &mut WorkspaceState, id: MessageId, fx: &mut Vec<Effect>) {
    let c = id.conversation.clone();
    // The "New" divider moves to the marked message: the row before it.
    if state.opened_marker(&c).is_some()
        && let Some(w) = state.windows.get(&c)
    {
        let before = w
            .messages()
            .iter()
            .take_while(|m| m.id != id)
            .last()
            .map(|m| m.id.ts.clone())
            .or_else(|| Some(id.ts.just_before()));
        if let Some((_, m)) = state.main_marker.as_mut().filter(|(held, _)| *held == c) {
            m.clone_from(&before);
        }
        if let Some(m) = state.pane_markers.get_mut(&c) {
            m.clone_from(&before);
        }
        if let Some(m) = state.popout_markers.get_mut(&c) {
            *m = before;
        }
    }
    let prev: MessageTs = state
        .windows
        .get(&c)
        // Only confirmed rows: unconfirmed ones sit at the bottom with a local ts.
        .and_then(|w| {
            w.messages()
                .iter()
                .rev()
                .find(|m| m.state == DeliveryState::Delivered && m.id.ts < id.ts)
        })
        .map_or_else(|| id.ts.just_before(), |m| m.id.ts.clone());
    let Some(conv) = state.conversations.get_mut(&c) else {
        return;
    };
    conv.last_read = Some(prev.clone());
    conv.unread = true;
    if conv.latest.as_ref().is_none_or(|l| *l < id.ts) {
        conv.latest = Some(id.ts);
    }
    recompute(state, &c);
    // The user's choice, even on their own message (which `recompute` would
    // count as read).
    if let Some(conv) = state.conversations.get_mut(&c) {
        conv.unread = true;
    }
    state.unread_hold.insert(c.clone());
    if let Some(p) = state.conversation_pending.get_mut(&c) {
        p.marker = None;
    }
    // The whole row, not a `ReadMarker`: a marker moves the stored `last_read`
    // but never raises the stored `unread`, `mentions` or `latest`, and the
    // stored row is what paints the sidebar after a restart.
    if let Some(conv) = state.conversations.get(&c) {
        fx.push(Effect::Persist(PersistOp::Conversations(vec![
            conv.clone(),
        ])));
    }
    state.read_marks.insert(c.clone(), false);
    fx.push(Effect::MarkRead {
        conversation: c,
        ts: prev,
    });
    fx.push(Effect::Changed(Changed::Conversations));
}

/// The last mark sent for `c` finished: a failed one leaves the provider's
/// marker where it was, so its next snapshot wins.
pub(crate) fn mark_settled(state: &mut WorkspaceState, c: ConversationId, ok: bool) {
    if ok {
        if let Some(confirmed) = state.read_marks.get_mut(&c) {
            *confirmed = true;
        }
    } else {
        state.read_marks.remove(&c);
    }
}

/// The thread under `root` was read up to `ts`: the mentions of the user in
/// its held replies, up to `ts` and not counted before, leave the
/// conversation's thread badge. Only a held thread is known; the provider's
/// next count is the truth either way.
pub(crate) fn thread_read(
    state: &mut WorkspaceState,
    root: &MessageId,
    ts: &MessageTs,
    fx: &mut Vec<Effect>,
) {
    silence_replies(state, root, ts);
    let Some(me) = state.self_user.clone() else {
        return;
    };
    let Some(conv) = state.conversations.get(&root.conversation) else {
        return;
    };
    let muted = state.is_muted(conv);
    let Some(t) = state.threads.get(root) else {
        return;
    };
    let from = t.read_to.clone();
    if from.as_ref().is_some_and(|f| f >= ts) {
        return;
    }
    let read = t
        .replies
        .messages()
        .iter()
        .filter(|m| {
            m.id.ts <= *ts
                && from.as_ref().is_none_or(|f| m.id.ts > *f)
                && m.author.is_some()
                && m.author.as_ref() != Some(&me)
                && m.state == DeliveryState::Delivered
                && counts_as_mention(m, &me, conv, muted, &state.user_groups)
        })
        .count();
    if let Some(t) = state.threads.get_mut(root) {
        t.read_to = Some(ts.clone());
    }
    let Some(conv) = state.conversations.get_mut(&root.conversation) else {
        return;
    };
    let n = u32::try_from(read).unwrap_or(u32::MAX);
    if n == 0 || conv.thread_mentions == 0 {
        return;
    }
    conv.thread_mentions = conv.thread_mentions.saturating_sub(n);
    state.thread_reads.insert(root.clone(), ts.clone());
    fx.push(Effect::Changed(Changed::Conversations));
    fx.push(Effect::Persist(PersistOp::Conversations(vec![
        conv.clone(),
    ])));
}

/// The provider's whole thread mention state: every held conversation takes
/// its count (none when missing), and the rows that changed are stored so the
/// cached sidebar paints them.
pub(crate) fn thread_mention_counts(
    state: &mut WorkspaceState,
    by: std::collections::HashMap<ConversationId, u32>,
    fx: &mut Vec<Effect>,
) {
    state.thread_reads.clear();
    let mut changed = Vec::new();
    for c in state.conversations.values_mut() {
        let n = by.get(&c.id).copied().unwrap_or(0);
        if c.thread_mentions != n {
            c.thread_mentions = n;
            changed.push(c.clone());
        }
    }
    if !changed.is_empty() {
        fx.push(Effect::Changed(Changed::Conversations));
        fx.push(Effect::Persist(PersistOp::Conversations(changed)));
    }
}
