//! Pins, bookmarks, saved items and the Threads inbox.
//!
//! Pin and save toggles are optimistic on every held copy of the message
//! and on the loaded list. Like the DND writes they keep no prior value:
//! writes in flight are counted per message, and when the last answer is in
//! and any failed, the truth is refetched (only lists that are loaded: a
//! failure never opens a list). Everything held is bounded.
//!
//! Each list has one loader: at most one request in flight plus one
//! pending refresh. A snapshot that lands while writes touching its list
//! are in flight is dropped and re-read once they settle.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use crate::activity::{ACTIVITY_KEEP, ActivityItem};
use crate::calls::{CallOutput, Load, Loaded, ProviderCall};
use crate::flight::{Flight, settle};
use crate::ids::{ConversationId, MessageId};
use crate::model::{Message, ProviderError};
use crate::reduce::{Changed, Effect, Input};
use crate::saved::{Bookmark, BookmarkId, Pin, SavedChange, SavedFilter, SavedItem};
use crate::search::Page;
use crate::state::WorkspaceState;
use crate::threads::{self, Touched};

/// Messages kept for the pin, saved and inbox views, oldest dropped first.
pub const MAX_REFERENCED: usize = 500;
/// Messages fetched per list answer.
const MAX_FETCH: usize = 50;
/// Items held in the saved list and in the inbox.
const MAX_LIST: usize = 1000;
/// Most pages one provider event reads of the Active and Archived lists.
const MAX_MARK_PAGES: u8 = 5;
const MAX_PINS: usize = 200;
const MAX_BOOKMARKS: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fetch {
    First,
    More,
    /// A further page read only to look for saved marks.
    Follow,
}

/// One list's loader: at most one request in flight; a refresh asked for
/// meanwhile (or while writes block it) is one pending first-page read.
#[derive(Clone, Copy, Debug, Default)]
struct ListSync {
    inflight: Option<Fetch>,
    stale: bool,
}

impl ListSync {
    fn idle(&self) -> bool {
        self.inflight.is_none() && !self.stale
    }

    /// Start the pending first-page read unless one is out or `blocked`.
    fn pump(&mut self, blocked: bool) -> bool {
        if self.stale && self.inflight.is_none() && !blocked {
            self.stale = false;
            self.inflight = Some(Fetch::First);
            return true;
        }
        false
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CollectionsBook {
    pin: HashMap<MessageId, Flight>,
    save: HashMap<MessageId, Flight>,
    bookmark: HashMap<ConversationId, Flight>,
    /// The latest value written per message while a write is in flight.
    want_pin: HashMap<MessageId, bool>,
    want_save: HashMap<MessageId, bool>,
    /// How to undo a refused saved write, per message with one in flight.
    undo_save: HashMap<MessageId, SavedUndo>,
    pins_sync: HashMap<ConversationId, ListSync>,
    bookmarks_sync: HashMap<ConversationId, ListSync>,
    saved: ListSync,
    /// Bumped on every Later tab change; a saved answer is current only when
    /// it was asked for in the current epoch.
    saved_epoch: u64,
    /// The epoch of the saved read in flight.
    saved_load_epoch: u64,
    /// A provider event asked for the list: follow its pages if need be.
    saved_check: bool,
    /// Nobody opened Later, so the read only sets marks and holds no list.
    saved_marks_only: bool,
    /// A save was written here while the read was out: its answer is older.
    saved_outdated: bool,
    /// An event arrived while the list was being read: a failure of that
    /// read still leaves this one to make.
    saved_event_waiting: bool,
    /// Held messages marked saved that the pages read so far (Active, then
    /// Archived) do not list, and how many pages those are.
    saved_missing: Option<(HashSet<MessageId>, u8)>,
    inbox: ListSync,
    /// The activity feed read.
    activity: ListSync,
    /// Feed items whose mark-read write is in flight, so a page read meanwhile
    /// keeps them read (at most `ACTIVITY_KEEP`: only held items are marked).
    activity_marking: HashSet<Arc<str>>,
    /// Messages asked for and not yet answered.
    fetching: HashSet<MessageId>,
    /// Messages whose fetch failed, not asked for again until a reconnect
    /// (bounded by `MAX_REFERENCED`).
    failed: HashSet<MessageId>,
    /// Insertion order of `referenced`, oldest first.
    order: VecDeque<MessageId>,
}

impl CollectionsBook {
    /// Drop what lean mode releases.
    pub(crate) fn release(&mut self) {
        self.order.clear();
        self.fetching.clear();
        self.failed.clear();
    }

    /// A reconnect gives failed fetches another chance.
    pub(crate) fn forget_failed(&mut self) {
        self.failed.clear();
    }
}

#[derive(Clone, Copy)]
enum Flag {
    Pinned,
    Saved,
}

fn apply(m: &mut Message, flag: Flag, v: bool) -> bool {
    let slot = match flag {
        Flag::Pinned => &mut m.pinned,
        Flag::Saved => &mut m.saved,
    };
    let changed = *slot != v;
    *slot = v;
    changed
}

/// Set `flag` on every held copy of `id`.
fn set_flag(state: &mut WorkspaceState, id: &MessageId, flag: Flag, v: bool) -> Touched {
    threads::for_each_copy(state, id, |m| apply(m, flag, v))
}

/// A copy of `id` is held in a window or an open thread.
fn held_in_view(state: &WorkspaceState, id: &MessageId) -> bool {
    state
        .windows
        .get(&id.conversation)
        .is_some_and(|w| w.messages().iter().any(|m| m.id == *id))
        || state.threads.iter().any(|(k, t)| {
            k == id
                || t.root.as_ref().is_some_and(|m| m.id == *id)
                || t.replies.messages().iter().any(|m| m.id == *id)
        })
}

fn held(state: &WorkspaceState, id: &MessageId) -> bool {
    state.referenced.contains_key(id) || held_in_view(state, id)
}

fn in_pins(state: &WorkspaceState, id: &MessageId) -> bool {
    state
        .pins
        .get(&id.conversation)
        .is_some_and(|l| l.iter().any(|p| p.message == *id))
}

fn in_saved(state: &WorkspaceState, id: &MessageId) -> bool {
    state
        .saved
        .as_ref()
        .is_some_and(|p| p.items.iter().any(|i| i.message == *id))
}

fn in_inbox(state: &WorkspaceState, id: &MessageId) -> bool {
    state
        .thread_inbox
        .as_ref()
        .is_some_and(|p| p.items.iter().any(|i| i.root == *id))
}

fn in_reminders(state: &WorkspaceState, id: &MessageId) -> bool {
    state.caps.reminders
        && state
            .reminders
            .iter()
            .flatten()
            .any(|r| r.link.as_ref().is_some_and(|l| l.message == *id))
}

/// Some loaded list shows this message.
fn wanted(state: &WorkspaceState, id: &MessageId) -> bool {
    in_pins(state, id) || in_saved(state, id) || in_inbox(state, id) || in_reminders(state, id)
}

/// One `Load(Message)` per message that is neither held nor already asked
/// for, at most `MAX_FETCH`. Lean mode holds no messages, so none is asked
/// for; `wake` asks again when it ends.
pub(crate) fn fetch_missing<'a>(
    state: &mut WorkspaceState,
    ids: impl Iterator<Item = &'a MessageId>,
    fx: &mut Vec<Effect>,
) {
    if state.lean {
        return;
    }
    let mut n = 0;
    for id in ids {
        if n >= MAX_FETCH {
            break;
        }
        if held(state, id)
            || state.collections.fetching.contains(id)
            || state.collections.failed.contains(id)
        {
            continue;
        }
        state.collections.fetching.insert(id.clone());
        fx.push(Effect::Load(Load::Message(id.clone())));
        n += 1;
    }
}

/// Leaving lean mode: the loaded lists lost their messages, fetch the
/// missing ones again (at most `MAX_FETCH`).
pub(crate) fn wake(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    let mut ids: Vec<MessageId> = Vec::new();
    let mut cs: Vec<&ConversationId> = state.pins.keys().collect();
    cs.sort();
    for c in cs {
        ids.extend(state.pins[c].iter().map(|p| p.message.clone()));
    }
    if let Some(p) = &state.saved {
        ids.extend(p.items.iter().map(|i| i.message.clone()));
    }
    if let Some(p) = &state.thread_inbox {
        ids.extend(p.items.iter().map(|i| i.root.clone()));
    }
    if state.caps.reminders {
        ids.extend(
            state
                .reminders
                .iter()
                .flatten()
                .filter_map(|r| r.link.as_ref())
                .filter(|l| l.excerpt.is_empty())
                .map(|l| l.message.clone()),
        );
    }
    fetch_missing(state, ids.iter(), fx);
}

fn refetch_message(state: &mut WorkspaceState, id: &MessageId, fx: &mut Vec<Effect>) {
    if !state.lean && state.collections.fetching.insert(id.clone()) {
        fx.push(Effect::Load(Load::Message(id.clone())));
    }
}

fn pin_flight_for(state: &WorkspaceState, c: &ConversationId) -> bool {
    state.collections.pin.keys().any(|k| k.conversation == *c)
}

fn settle_key<K: std::hash::Hash + Eq + Clone>(
    map: &mut HashMap<K, Flight>,
    k: &K,
    err: bool,
) -> crate::flight::Settled {
    let mut slot = map.remove(k);
    let st = settle(&mut slot, err);
    if let Some(f) = slot {
        map.insert(k.clone(), f);
    }
    st
}

// ---- list loaders ---------------------------------------------------------

fn pump_pins(state: &mut WorkspaceState, c: &ConversationId, fx: &mut Vec<Effect>) {
    let blocked = pin_flight_for(state, c);
    let Some(s) = state.collections.pins_sync.get_mut(c) else {
        return;
    };
    if s.pump(blocked) {
        fx.push(Effect::Load(Load::Pins(c.clone())));
    }
    if s.idle() {
        state.collections.pins_sync.remove(c);
    }
}

fn request_pins(state: &mut WorkspaceState, c: &ConversationId, fx: &mut Vec<Effect>) {
    state
        .collections
        .pins_sync
        .entry(c.clone())
        .or_default()
        .stale = true;
    pump_pins(state, c, fx);
}

fn pump_bookmarks(state: &mut WorkspaceState, c: &ConversationId, fx: &mut Vec<Effect>) {
    let blocked = state.collections.bookmark.contains_key(c);
    let Some(s) = state.collections.bookmarks_sync.get_mut(c) else {
        return;
    };
    if s.pump(blocked) {
        fx.push(Effect::Load(Load::Bookmarks(c.clone())));
    }
    if s.idle() {
        state.collections.bookmarks_sync.remove(c);
    }
}

fn request_bookmarks(state: &mut WorkspaceState, c: &ConversationId, fx: &mut Vec<Effect>) {
    state
        .collections
        .bookmarks_sync
        .entry(c.clone())
        .or_default()
        .stale = true;
    pump_bookmarks(state, c, fx);
}

fn pump_saved(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    let blocked = !state.collections.save.is_empty();
    if state.collections.saved.pump(blocked) {
        state.collections.saved_outdated = false;
        state.collections.saved_event_waiting = false;
        state.collections.saved_load_epoch = state.collections.saved_epoch;
        fx.push(Effect::Load(Load::Saved {
            filter: state.saved_filter,
            cursor: None,
        }));
    }
}

fn request_saved(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    state.collections.saved.stale = true;
    pump_saved(state, fx);
}

fn pump_inbox(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if state.collections.inbox.pump(false) {
        fx.push(Effect::Load(Load::ThreadInbox { cursor: None }));
    }
}

fn request_inbox(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    state.collections.inbox.stale = true;
    pump_inbox(state, fx);
}

// ---- inputs -------------------------------------------------------------

pub(crate) fn open_pins(state: &mut WorkspaceState, c: ConversationId, fx: &mut Vec<Effect>) {
    if !state.pins.contains_key(&c) && !state.collections.pins_sync.contains_key(&c) {
        request_pins(state, &c, fx);
    }
}

pub(crate) fn open_bookmarks(state: &mut WorkspaceState, c: ConversationId, fx: &mut Vec<Effect>) {
    if !state.bookmarks.contains_key(&c) && !state.collections.bookmarks_sync.contains_key(&c) {
        request_bookmarks(state, &c, fx);
    }
}

/// Opening a conversation also loads its bookmarks (the bar above the
/// timeline), when the provider has them.
pub(crate) fn on_open(state: &mut WorkspaceState, c: &ConversationId, fx: &mut Vec<Effect>) {
    if state.caps.bookmarks {
        open_bookmarks(state, c.clone(), fx);
    }
}

pub(crate) fn open_saved(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    let marks_only = std::mem::take(&mut state.collections.saved_marks_only);
    if state.saved.is_none() && (state.collections.saved.idle() || marks_only) {
        request_saved(state, fx);
    }
}

/// Show another Later tab: drop the old page and read the first page of the
/// new one (after any answer still out for the old one, which is ignored).
pub(crate) fn saved_filter(state: &mut WorkspaceState, f: SavedFilter, fx: &mut Vec<Effect>) {
    if state.saved_filter == f {
        return;
    }
    state.saved_filter = f;
    state.collections.saved_epoch += 1;
    state.collections.saved_marks_only = false;
    state.collections.saved_missing = None;
    state.saved = None;
    fx.push(Effect::Changed(Changed::Saved));
    request_saved(state, fx);
}

pub(crate) fn open_inbox(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if state.thread_inbox.is_none() && state.collections.inbox.idle() {
        request_inbox(state, fx);
    }
}

pub(crate) fn more_saved(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    let Some(p) = state.saved.as_ref() else {
        return;
    };
    let Some(cursor) = p.next.clone() else { return };
    // Writes in flight or a pending refresh: the pages would be stale.
    if p.items.len() >= MAX_LIST || !state.collections.saved.idle() {
        return;
    }
    state.collections.saved.inflight = Some(Fetch::More);
    // A save still in flight may not be in this page.
    state.collections.saved_outdated = !state.collections.save.is_empty();
    state.collections.saved_load_epoch = state.collections.saved_epoch;
    fx.push(Effect::Load(Load::Saved {
        filter: state.saved_filter,
        cursor: Some(cursor),
    }));
}

pub(crate) fn more_inbox(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    let Some(p) = state.thread_inbox.as_ref() else {
        return;
    };
    let Some(cursor) = p.next.clone() else { return };
    if p.items.len() >= MAX_LIST || !state.collections.inbox.idle() {
        return;
    }
    state.collections.inbox.inflight = Some(Fetch::More);
    fx.push(Effect::Load(Load::ThreadInbox {
        cursor: Some(cursor),
    }));
}

/// Add or remove `id` in the loaded pin list; true when it changed.
fn pins_set(state: &mut WorkspaceState, id: &MessageId, pinned: bool, by: bool) -> bool {
    let by = if by { state.self_user.clone() } else { None };
    let at = state.now_unix;
    let Some(list) = state.pins.get_mut(&id.conversation) else {
        return false;
    };
    let pos = list.iter().position(|p| p.message == *id);
    match (pinned, pos) {
        (true, None) => {
            list.insert(
                0,
                Pin {
                    message: id.clone(),
                    by,
                    at,
                },
            );
            list.truncate(MAX_PINS);
            true
        }
        (false, Some(i)) => {
            list.remove(i);
            true
        }
        _ => false,
    }
}

/// One saved write that has not been answered yet.
#[derive(Clone, Debug, PartialEq)]
enum SavedWrite {
    Set(bool),
    Update(SavedChange),
}

/// The state of one message's saved item without the unanswered writes, and
/// those writes in order. Held only while one is in flight.
#[derive(Clone, Debug)]
struct SavedUndo {
    /// The item as the provider has it; `None` when the list does not hold it.
    base: Option<SavedItem>,
    /// Where it sat in the list.
    at: usize,
    /// The saved mark as the provider has it; `None` until a save or a removal
    /// is written, as an edit leaves the mark alone.
    mark: Option<bool>,
    pending: Vec<SavedWrite>,
}

impl SavedUndo {
    /// Apply one write to `item`; `now` is when a new save is made.
    fn apply(write: &SavedWrite, id: &MessageId, item: &mut Option<SavedItem>, now: i64) {
        match write {
            SavedWrite::Set(true) => {
                item.get_or_insert_with(|| new_saved(id, now));
            }
            SavedWrite::Set(false) => *item = None,
            SavedWrite::Update(change) => {
                if let Some(item) = item {
                    change.apply(item);
                }
            }
        }
    }
}

fn new_saved(id: &MessageId, at: i64) -> SavedItem {
    SavedItem {
        message: id.clone(),
        saved_at: at,
        due: None,
        done: false,
        archived: false,
    }
}

/// Remember `write` before it is applied to the list.
fn remember_saved(state: &mut WorkspaceState, id: &MessageId, write: SavedWrite) {
    let undo = state
        .collections
        .undo_save
        .entry(id.clone())
        .or_insert_with(|| {
            let held = state.saved.as_ref().and_then(|p| {
                let at = p.items.iter().position(|i| i.message == *id)?;
                Some((at, p.items[at].clone()))
            });
            SavedUndo {
                at: held.as_ref().map_or(0, |(at, _)| *at),
                base: held.map(|(_, item)| item),
                mark: None,
                pending: Vec::new(),
            }
        });
    if let SavedWrite::Set(saved) = write {
        // A removal is only offered for a saved message, a save for one that
        // is not, unless the list says otherwise.
        undo.mark.get_or_insert(undo.base.is_some() || !saved);
    }
    undo.pending.push(write);
}

/// Settle one write. A refused one is taken out, and the list and the mark
/// show the provider's state plus what is still in flight.
fn settle_saved(
    state: &mut WorkspaceState,
    id: &MessageId,
    write: SavedWrite,
    err: bool,
    fx: &mut Vec<Effect>,
) {
    let now = state.now_unix;
    let Some(undo) = state.collections.undo_save.get_mut(id) else {
        return;
    };
    let Some(i) = undo.pending.iter().position(|w| *w == write) else {
        return;
    };
    let write = undo.pending.remove(i);
    if !err {
        SavedUndo::apply(&write, id, &mut undo.base, now);
        if let (SavedWrite::Set(saved), Some(mark)) = (&write, undo.mark.as_mut()) {
            *mark = *saved;
        }
    }
    let mut item = undo.base.clone();
    let mut mark = undo.mark;
    for w in &undo.pending {
        SavedUndo::apply(w, id, &mut item, now);
        if let SavedWrite::Set(saved) = w {
            mark = Some(*saved);
        }
    }
    // An item the list never held, with no save written, is left alone.
    let known = undo.base.is_some() || undo.mark.is_some();
    let at = undo.at;
    let idle = undo.pending.is_empty();
    if idle {
        state.collections.undo_save.remove(id);
    }
    if !err {
        return;
    }
    let filter = state.saved_filter;
    let mut list = false;
    if known && let Some(page) = state.saved.as_mut() {
        let pos = page.items.iter().position(|x| x.message == *id);
        match (item.filter(|x| filter.admits(x)), pos) {
            (Some(item), Some(i)) if page.items[i] != item => {
                page.items[i] = item;
                list = true;
            }
            (Some(item), None) => {
                page.items.insert(at.min(page.items.len()), item);
                page.items.truncate(MAX_LIST);
                list = true;
            }
            (None, Some(i)) => {
                page.items.remove(i);
                list = true;
            }
            _ => {}
        }
    }
    let mut touched = Touched::default();
    if let Some(mark) = mark {
        if !idle {
            state.collections.want_save.insert(id.clone(), mark);
        }
        touched = set_flag(state, id, Flag::Saved, mark);
        touched.emit(id, fx);
    }
    if saved_changed(state, id, list, &touched) {
        fx.push(Effect::Changed(Changed::Saved));
    }
}

fn saved_set(state: &mut WorkspaceState, id: &MessageId, saved: bool) -> bool {
    let at = state.now_unix;
    let filter = state.saved_filter;
    let Some(page) = state.saved.as_mut() else {
        return false;
    };
    let pos = page.items.iter().position(|i| i.message == *id);
    match (saved, pos) {
        (true, None) if matches!(filter, SavedFilter::InProgress | SavedFilter::Active) => {
            page.items.insert(0, new_saved(id, at));
            page.items.truncate(MAX_LIST);
            true
        }
        (false, Some(i)) => {
            page.items.remove(i);
            true
        }
        _ => false,
    }
}

fn pins_changed(state: &WorkspaceState, id: &MessageId, list: bool, t: &Touched) -> bool {
    list || (t.referenced && in_pins(state, id))
}

fn saved_changed(state: &WorkspaceState, id: &MessageId, list: bool, t: &Touched) -> bool {
    list || (t.referenced && in_saved(state, id))
}

pub(crate) fn set_pinned(
    state: &mut WorkspaceState,
    id: MessageId,
    pinned: bool,
    fx: &mut Vec<Effect>,
) {
    state.collections.pin.entry(id.clone()).or_default().begin();
    state.collections.want_pin.insert(id.clone(), pinned);
    let t = set_flag(state, &id, Flag::Pinned, pinned);
    let list = pins_set(state, &id, pinned, true);
    t.emit(&id, fx);
    if pins_changed(state, &id, list, &t) {
        fx.push(Effect::Changed(Changed::Pins(id.conversation.clone())));
    }
    fx.push(Effect::Call(ProviderCall::SetPinned { id, pinned }));
}

pub(crate) fn set_saved(
    state: &mut WorkspaceState,
    id: MessageId,
    saved: bool,
    fx: &mut Vec<Effect>,
) {
    state
        .collections
        .save
        .entry(id.clone())
        .or_default()
        .begin();
    state.collections.saved_outdated |= state.collections.saved.inflight.is_some();
    state.collections.want_save.insert(id.clone(), saved);
    remember_saved(state, &id, SavedWrite::Set(saved));
    let t = set_flag(state, &id, Flag::Saved, saved);
    let list = saved_set(state, &id, saved);
    t.emit(&id, fx);
    if saved_changed(state, &id, list, &t) {
        fx.push(Effect::Changed(Changed::Saved));
    }
    fx.push(Effect::Call(ProviderCall::SetSaved { id, saved }));
}

pub(crate) fn update_saved(
    state: &mut WorkspaceState,
    id: MessageId,
    change: SavedChange,
    fx: &mut Vec<Effect>,
) {
    // The UI hides what the provider cannot do; refuse it here too.
    if !state.caps.saved_manage || (change.archived.is_some() && !state.caps.saved_archive) {
        return;
    }
    state
        .collections
        .save
        .entry(id.clone())
        .or_default()
        .begin();
    state.collections.saved_outdated |= state.collections.saved.inflight.is_some();
    remember_saved(state, &id, SavedWrite::Update(change.clone()));
    let filter = state.saved_filter;
    let mut list = false;
    if let Some(page) = state.saved.as_mut()
        && let Some(i) = page.items.iter().position(|x| x.message == id)
    {
        change.apply(&mut page.items[i]);
        if !filter.admits(&page.items[i]) {
            page.items.remove(i);
        }
        list = true;
    }
    if list {
        fx.push(Effect::Changed(Changed::Saved));
    }
    fx.push(Effect::Call(ProviderCall::UpdateSaved { id, change }));
}

pub(crate) fn add_bookmark(
    conversation: ConversationId,
    title: std::sync::Arc<str>,
    link: std::sync::Arc<str>,
    fx: &mut Vec<Effect>,
) {
    fx.push(Effect::Call(ProviderCall::AddBookmark {
        conversation,
        title,
        link,
    }));
}

pub(crate) fn edit_bookmark(
    state: &mut WorkspaceState,
    conversation: ConversationId,
    id: BookmarkId,
    title: std::sync::Arc<str>,
    link: std::sync::Arc<str>,
    fx: &mut Vec<Effect>,
) {
    state
        .collections
        .bookmark
        .entry(conversation.clone())
        .or_default()
        .begin();
    if let Some(b) = state
        .bookmarks
        .get_mut(&conversation)
        .and_then(|list| list.iter_mut().find(|b| b.id == id))
        && (b.title != title || b.link != link)
    {
        b.title = title.clone();
        b.link = link.clone();
        fx.push(Effect::Changed(Changed::Bookmarks(conversation.clone())));
    }
    fx.push(Effect::Call(ProviderCall::EditBookmark {
        conversation,
        id,
        title,
        link,
    }));
}

pub(crate) fn remove_bookmark(
    state: &mut WorkspaceState,
    conversation: ConversationId,
    id: BookmarkId,
    fx: &mut Vec<Effect>,
) {
    state
        .collections
        .bookmark
        .entry(conversation.clone())
        .or_default()
        .begin();
    if let Some(list) = state.bookmarks.get_mut(&conversation)
        && let Some(i) = list.iter().position(|b| b.id == id)
    {
        list.remove(i);
        fx.push(Effect::Changed(Changed::Bookmarks(conversation.clone())));
    }
    fx.push(Effect::Call(ProviderCall::RemoveBookmark {
        conversation,
        id,
    }));
}

// ---- provider answers ---------------------------------------------------

pub(crate) fn call_finished(
    state: &mut WorkspaceState,
    call: &ProviderCall,
    result: &Result<CallOutput, ProviderError>,
    fx: &mut Vec<Effect>,
) {
    let err = result.is_err();
    match call {
        ProviderCall::SetPinned { id, .. } => {
            let st = settle_key(&mut state.collections.pin, id, err);
            let c = &id.conversation;
            if !state.collections.pin.contains_key(id) {
                state.collections.want_pin.remove(id);
            }
            if st.refetch {
                // Only a loaded list is read again; a failure opens nothing.
                if state.pins.contains_key(c) {
                    state
                        .collections
                        .pins_sync
                        .entry(c.clone())
                        .or_default()
                        .stale = true;
                }
                refetch_message(state, id, fx);
            }
            pump_pins(state, c, fx);
        }
        ProviderCall::SetSaved { id, .. } | ProviderCall::UpdateSaved { id, .. } => {
            let write = if let ProviderCall::UpdateSaved { change, .. } = call {
                SavedWrite::Update(change.clone())
            } else {
                SavedWrite::Set(matches!(call, ProviderCall::SetSaved { saved: true, .. }))
            };
            settle_saved(state, id, write, err, fx);
            let st = settle_key(&mut state.collections.save, id, err);
            if !state.collections.save.contains_key(id) {
                state.collections.want_save.remove(id);
            }
            if st.refetch {
                if state.saved.is_some() {
                    state.collections.saved.stale = true;
                }
                refetch_message(state, id, fx);
            }
            pump_saved(state, fx);
        }
        ProviderCall::MarkActivityRead(item) => activity_mark_finished(state, item, err, fx),
        ProviderCall::AddBookmark { conversation, .. } => match result {
            Ok(CallOutput::Bookmark(b)) => insert_bookmark(state, b.clone(), fx),
            Ok(_) => {
                // No bookmark came back: read this conversation's list, if held.
                if state.bookmarks.contains_key(conversation) {
                    request_bookmarks(state, conversation, fx);
                }
            }
            Err(_) => {}
        },
        ProviderCall::EditBookmark { conversation, .. } => {
            let st = settle_key(&mut state.collections.bookmark, conversation, err);
            let mut stale = st.refetch;
            if let Ok(CallOutput::Bookmark(b)) = result {
                if state.collections.bookmark.contains_key(conversation) {
                    // Newer writes are in flight: this answer may predate
                    // them, so read the list again once they settle.
                    stale = true;
                } else {
                    replace_bookmark(state, b.clone(), fx);
                }
            }
            if stale && state.bookmarks.contains_key(conversation) {
                state
                    .collections
                    .bookmarks_sync
                    .entry(conversation.clone())
                    .or_default()
                    .stale = true;
            }
            pump_bookmarks(state, conversation, fx);
        }
        ProviderCall::RemoveBookmark { conversation, .. } => {
            let st = settle_key(&mut state.collections.bookmark, conversation, err);
            if st.refetch && state.bookmarks.contains_key(conversation) {
                state
                    .collections
                    .bookmarks_sync
                    .entry(conversation.clone())
                    .or_default()
                    .stale = true;
            }
            pump_bookmarks(state, conversation, fx);
        }
        _ => {}
    }
}

/// Replace a held bookmark with the provider's copy; never adds one.
fn replace_bookmark(state: &mut WorkspaceState, b: Bookmark, fx: &mut Vec<Effect>) {
    let c = b.conversation.clone();
    if let Some(x) = state
        .bookmarks
        .get_mut(&c)
        .and_then(|list| list.iter_mut().find(|x| x.id == b.id))
        && *x != b
    {
        *x = b;
        fx.push(Effect::Changed(Changed::Bookmarks(c)));
    }
}

fn insert_bookmark(state: &mut WorkspaceState, b: Bookmark, fx: &mut Vec<Effect>) {
    let c = b.conversation.clone();
    // A list that was never loaded stays unloaded: it is read on open.
    let Some(list) = state.bookmarks.get_mut(&c) else {
        return;
    };
    match list.iter_mut().find(|x| x.id == b.id) {
        Some(x) if *x == b => return,
        Some(x) => *x = b,
        None => {
            list.push(b);
            list.truncate(MAX_BOOKMARKS);
        }
    }
    fx.push(Effect::Changed(Changed::Bookmarks(c)));
}

/// `Loaded(Pins | Bookmarks | Saved | ThreadInbox | Message)` and the load
/// failures that need bookkeeping.
pub(crate) fn handle_loaded(
    state: &mut WorkspaceState,
    r: &Result<Loaded, (Load, ProviderError)>,
    fx: &mut Vec<Effect>,
) {
    match r {
        Ok(Loaded::Pins(c, list)) => pins_loaded(state, c, list, fx),
        Ok(Loaded::Bookmarks(c, list)) => bookmarks_loaded(state, c, list, fx),
        Ok(Loaded::Saved(f, page)) => saved_loaded(state, *f, page.clone(), fx),
        Ok(Loaded::ThreadInbox(page)) => inbox_loaded(state, page.clone(), fx),
        Ok(Loaded::Activity(page)) => activity_loaded(state, page.clone(), fx),
        Ok(Loaded::Message(m)) => message_loaded(state, m, fx),
        Err((Load::Message(id), e)) => {
            // Only a refusal is remembered: a network error or rate limit is
            // asked again on the next list load.
            if state.collections.fetching.remove(id) && matches!(e, ProviderError::NotAllowed(_)) {
                if state.collections.failed.len() >= MAX_REFERENCED {
                    state.collections.failed.clear();
                }
                state.collections.failed.insert(id.clone());
            }
        }
        Err((Load::Pins(c), _)) => {
            if let Some(s) = state.collections.pins_sync.get_mut(c) {
                s.inflight = None;
                s.stale = false;
            }
            pump_pins(state, c, fx);
        }
        Err((Load::Bookmarks(c), _)) => {
            if let Some(s) = state.collections.bookmarks_sync.get_mut(c) {
                s.inflight = None;
                s.stale = false;
            }
            pump_bookmarks(state, c, fx);
        }
        Err((Load::Saved { filter, .. }, _)) => {
            let follow = state.collections.saved.inflight.take() == Some(Fetch::Follow);
            // A list not read to its end unmarks nothing.
            state.collections.saved_missing = None;
            // A failed read for a tab left meanwhile keeps the new tab's
            // pending first page. Otherwise it is not tried again, unless an
            // event arrived while it was out.
            if (follow || *filter == state.saved_filter)
                && state.collections.saved_load_epoch == state.collections.saved_epoch
            {
                state.collections.saved.stale = state.collections.saved_event_waiting;
            }
            state.collections.saved_check &= state.collections.saved.stale;
            pump_saved(state, fx);
        }
        Err((Load::Activity { .. }, _)) => {
            state.collections.activity.inflight = None;
            state.collections.activity.stale = false;
        }
        Err((Load::ThreadInbox { .. }, _)) => {
            state.collections.inbox.inflight = None;
            state.collections.inbox.stale = false;
        }
        _ => {}
    }
}

fn pins_loaded(state: &mut WorkspaceState, c: &ConversationId, list: &[Pin], fx: &mut Vec<Effect>) {
    let s = state.collections.pins_sync.entry(c.clone()).or_default();
    s.inflight = None;
    // A write in flight keeps its optimistic value: the snapshot may
    // predate it, so it is dropped and read again once the writes settle.
    if pin_flight_for(state, c) {
        state
            .collections
            .pins_sync
            .entry(c.clone())
            .or_default()
            .stale = true;
        return;
    }
    let mut next = list.to_vec();
    next.truncate(MAX_PINS);
    fetch_missing(state, next.iter().map(|p| &p.message), fx);
    if state.pins.get(c) != Some(&next) {
        state.pins.insert(c.clone(), next);
        fx.push(Effect::Changed(Changed::Pins(c.clone())));
    }
    pump_pins(state, c, fx);
}

fn bookmarks_loaded(
    state: &mut WorkspaceState,
    c: &ConversationId,
    list: &[Bookmark],
    fx: &mut Vec<Effect>,
) {
    state
        .collections
        .bookmarks_sync
        .entry(c.clone())
        .or_default()
        .inflight = None;
    if state.collections.bookmark.contains_key(c) {
        state
            .collections
            .bookmarks_sync
            .entry(c.clone())
            .or_default()
            .stale = true;
        return;
    }
    let mut next = list.to_vec();
    next.truncate(MAX_BOOKMARKS);
    if state.bookmarks.get(c) != Some(&next) {
        state.bookmarks.insert(c.clone(), next);
        fx.push(Effect::Changed(Changed::Bookmarks(c.clone())));
    }
    pump_bookmarks(state, c, fx);
}

/// Replace (first page) or append (next page) `page` into `slot`, bounded
/// by `MAX_LIST`. True when `slot` changed.
fn merge_page<T: Clone + PartialEq>(
    slot: &mut Option<Page<T>>,
    page: Page<T>,
    more: bool,
    id: impl Fn(&T) -> &MessageId,
) -> bool {
    let mut page = match (more, slot.as_ref()) {
        (true, Some(cur)) => {
            let mut items = cur.items.clone();
            for it in page.items {
                if !items.iter().any(|x| id(x) == id(&it)) {
                    items.push(it);
                }
            }
            Page {
                items,
                next: page.next,
            }
        }
        _ => page,
    };
    if page.items.len() >= MAX_LIST {
        page.items.truncate(MAX_LIST);
        page.next = None;
    }
    if slot.as_ref() == Some(&page) {
        return false;
    }
    *slot = Some(page);
    true
}

fn saved_loaded(
    state: &mut WorkspaceState,
    filter: SavedFilter,
    page: Page<SavedItem>,
    fx: &mut Vec<Effect>,
) {
    let kind = state.collections.saved.inflight.take();
    // A page read for the marks may be of the Archived list, whatever the
    // view shows.
    if (kind != Some(Fetch::Follow) && filter != state.saved_filter)
        || state.collections.saved_load_epoch != state.collections.saved_epoch
    {
        // The tab changed while this was out: its first page is pending.
        pump_saved(state, fx);
        return;
    }
    if !state.collections.save.is_empty() || state.collections.saved_outdated {
        // This page may predate a save made here. Read again after.
        state.collections.saved_missing = None;
        state.collections.saved.stale = true;
        pump_saved(state, fx);
        return;
    }
    sync_marks(state, filter, &page, kind, fx);
    if kind == Some(Fetch::Follow) || state.collections.saved_marks_only {
        pump_saved(state, fx);
        return;
    }
    fetch_missing(state, page.items.iter().map(|i| &i.message), fx);
    if merge_page(&mut state.saved, page, kind == Some(Fetch::More), |i| {
        &i.message
    }) {
        fx.push(Effect::Changed(Changed::Saved));
    }
    pump_saved(state, fx);
}

/// Held messages that show the saved mark.
fn marked_saved(state: &WorkspaceState) -> HashSet<MessageId> {
    let windows = state.windows.values().flat_map(|w| w.messages().iter());
    let threads = state
        .threads
        .values()
        .flat_map(|t| t.root.iter().chain(t.replies.messages().iter()));
    windows
        .chain(threads)
        .chain(state.referenced.values())
        .filter(|m| m.saved)
        .map(|m| m.id.clone())
        .collect()
}

/// Bring the saved marks of held messages up to date with one page of a
/// list. A message in the Active list gets the mark. It loses it only when it
/// is in neither that list nor the Archived one, both read to their end. An
/// archived item keeps a mark and never adds one. After a provider event,
/// further pages are read while a marked message is still not found.
fn sync_marks(
    state: &mut WorkspaceState,
    filter: SavedFilter,
    page: &Page<SavedItem>,
    kind: Option<Fetch>,
    fx: &mut Vec<Effect>,
) {
    let chase = match kind {
        Some(Fetch::Follow) => state.collections.saved_missing.take(),
        _ => None,
    };
    let archive = chase.is_some() && filter == SavedFilter::Archived;
    if !archive {
        // What an archived item's message shows is the provider's own say.
        if filter == SavedFilter::Archived {
            return;
        }
        for item in &page.items {
            set_flag(state, &item.message, Flag::Saved, true).emit(&item.message, fx);
        }
        if filter != SavedFilter::Active || kind == Some(Fetch::More) {
            return;
        }
    }
    let (mut missing, mut pages) = chase.unwrap_or_else(|| (marked_saved(state), 0));
    pages += 1;
    for item in &page.items {
        missing.remove(&item.message);
    }
    // A newer change waiting to be read is left to that read.
    let next = match &page.next {
        _ if missing.is_empty() => None,
        Some(cursor) if state.collections.saved_check => Some((filter, Some(cursor.clone()))),
        None if !state.collections.saved.stale => {
            if archive {
                for id in &missing {
                    set_flag(state, id, Flag::Saved, false).emit(id, fx);
                }
                None
            } else {
                Some((SavedFilter::Archived, None))
            }
        }
        _ => None,
    };
    if let Some((filter, cursor)) = next.filter(|_| pages < MAX_MARK_PAGES) {
        state.collections.saved_missing = Some((missing, pages));
        state.collections.saved.inflight = Some(Fetch::Follow);
        fx.push(Effect::Load(Load::Saved { filter, cursor }));
        return;
    }
    state.collections.saved_check = state.collections.saved.stale;
}

fn inbox_loaded(
    state: &mut WorkspaceState,
    page: Page<crate::saved::InboxThread>,
    fx: &mut Vec<Effect>,
) {
    let kind = state.collections.inbox.inflight.take();
    fetch_missing(state, page.items.iter().map(|i| &i.root), fx);
    if merge_page(
        &mut state.thread_inbox,
        page,
        kind == Some(Fetch::More),
        |i| &i.root,
    ) {
        fx.push(Effect::Changed(Changed::ThreadInbox));
    }
    pump_inbox(state, fx);
}

/// The fields a view shows; a refetch that changes none repaints nothing.
fn same_view(a: &Message, b: &Message) -> bool {
    a.text == b.text
        && a.edited == b.edited
        && a.reply_count == b.reply_count
        && a.pinned == b.pinned
        && a.saved == b.saved
        && a.reactions.len() == b.reactions.len()
}

fn message_loaded(state: &mut WorkspaceState, m: &Message, fx: &mut Vec<Effect>) {
    let id = m.id.clone();
    if !state.collections.fetching.remove(&id) || state.lean {
        return;
    }
    // A flag with a write in flight keeps its optimistic value.
    let mut copy = m.clone();
    if let Some(&v) = state.collections.want_pin.get(&id) {
        copy.pinned = v;
    }
    if let Some(&v) = state.collections.want_save.get(&id) {
        copy.saved = v;
    }
    let mut touched = Touched::default();
    touched.merge(set_flag(state, &id, Flag::Pinned, copy.pinned));
    touched.merge(set_flag(state, &id, Flag::Saved, copy.saved));
    touched.emit(&id, fx);
    let mut changed = touched.in_view();
    if held_in_view(state, &id) {
        forget(state, &id);
    } else if wanted(state, &id) {
        let old = state.referenced.get(&id);
        changed |= old.is_none_or(|o| !same_view(o, &copy));
        if state.referenced.insert(id.clone(), copy).is_none() {
            state.collections.order.push_back(id.clone());
            while state.referenced.len() > MAX_REFERENCED {
                match state.collections.order.pop_front() {
                    Some(old) => {
                        state.referenced.remove(&old);
                    }
                    None => break,
                }
            }
        }
    }
    if !changed {
        return;
    }
    // The views that list this message repaint.
    if in_pins(state, &id) {
        fx.push(Effect::Changed(Changed::Pins(id.conversation.clone())));
    }
    if in_saved(state, &id) {
        fx.push(Effect::Changed(Changed::Saved));
    }
    if in_reminders(state, &id) {
        fx.push(Effect::Changed(Changed::Reminders));
    }
    if in_inbox(state, &id) {
        fx.push(Effect::Changed(Changed::ThreadInbox));
    }
}

/// Drop one message from `referenced`.
pub(crate) fn forget(state: &mut WorkspaceState, id: &MessageId) {
    if state.referenced.remove(id).is_some() {
        state.collections.order.retain(|x| x != id);
    }
}

/// Messages that just entered a window or a thread are held there now:
/// drop their `referenced` copies (called before the input is applied).
pub(crate) fn note_input(state: &mut WorkspaceState, input: &Input) {
    if state.referenced.is_empty() {
        return;
    }
    let msgs: &[Message] = match input {
        Input::HistoryLoaded { page, .. }
        | Input::NewerLoaded { page, .. }
        | Input::RepliesLoaded { page, .. } => &page.messages,
        Input::AroundLoaded { page, .. } => &page.messages,
        _ => return,
    };
    for m in msgs {
        forget(state, &m.id);
    }
}

// ---- live events --------------------------------------------------------

pub(crate) fn pin_event(
    state: &mut WorkspaceState,
    id: MessageId,
    pinned: bool,
    fx: &mut Vec<Effect>,
) {
    // Our own write is in flight: the optimistic state stands.
    if state.collections.pin.contains_key(&id) {
        return;
    }
    let t = set_flag(state, &id, Flag::Pinned, pinned);
    let list = pins_set(state, &id, pinned, false);
    t.emit(&id, fx);
    if pins_changed(state, &id, list, &t) {
        fx.push(Effect::Changed(Changed::Pins(id.conversation.clone())));
    }
}

pub(crate) fn bookmarks_event(state: &mut WorkspaceState, c: ConversationId, fx: &mut Vec<Effect>) {
    if state.bookmarks.contains_key(&c) {
        request_bookmarks(state, &c, fx);
    }
}

/// The list changed somewhere. It names no message, so read it: once, plus
/// one more if it changes again meanwhile.
pub(crate) fn saved_event(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if state.saved.is_none() {
        if !state.caps.saved || state.lean {
            return;
        }
        // A view that already asked for the list keeps wanting it.
        if state.collections.saved.idle() {
            state.collections.saved_marks_only = true;
        }
    }
    state.collections.saved_check = true;
    state.collections.saved_event_waiting |= state.collections.saved.inflight.is_some();
    request_saved(state, fx);
}

/// `ThreadInboxChanged` and `ThreadReadMarker`.
pub(crate) fn inbox_event(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if state.thread_inbox.is_some() {
        request_inbox(state, fx);
    }
}

// ---- activity feed ------------------------------------------------------

fn pump_activity(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if state.collections.activity.pump(false) {
        fx.push(Effect::Load(Load::Activity { cursor: None }));
    }
}

/// Show the activity feed: read the first page, again when already held.
pub(crate) fn open_activity(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if !state.caps.activity {
        return;
    }
    state.collections.activity.stale = true;
    pump_activity(state, fx);
}

/// Keep the newest `ACTIVITY_KEEP`, newest first.
fn sort_activity(list: &mut Vec<ActivityItem>) {
    list.sort_by(|a, b| b.at.cmp(&a.at));
    list.truncate(ACTIVITY_KEEP);
}

fn activity_loaded(state: &mut WorkspaceState, page: Page<ActivityItem>, fx: &mut Vec<Effect>) {
    state.collections.activity.inflight = None;
    // Only the first page is read; `page.next` is not followed yet.
    let mut items = page.items;
    // A page read while a mark is out may predate it: keep those read.
    for i in items.iter_mut() {
        if state.collections.activity_marking.contains(&i.key) {
            i.unread = false;
        }
    }
    sort_activity(&mut items);
    state.activity = Some(items);
    fx.push(Effect::Changed(Changed::Activity));
    pump_activity(state, fx);
}

/// Mark one held, unread item read now and in the provider.
pub(crate) fn mark_activity_read(state: &mut WorkspaceState, key: &Arc<str>, fx: &mut Vec<Effect>) {
    let Some(item) = state
        .activity
        .as_mut()
        .and_then(|l| l.iter_mut().find(|i| i.key == *key))
    else {
        return;
    };
    if !item.unread {
        return;
    }
    item.unread = false;
    let sent = item.clone();
    state.collections.activity_marking.insert(key.clone());
    fx.push(Effect::Changed(Changed::Activity));
    fx.push(Effect::Call(ProviderCall::MarkActivityRead(sent)));
}

fn activity_mark_finished(
    state: &mut WorkspaceState,
    item: &ActivityItem,
    err: bool,
    fx: &mut Vec<Effect>,
) {
    // A live echo of the item read already ended the protection: the mark
    // is not undone by a later failure.
    let pending = state.collections.activity_marking.remove(&item.key);
    if !err {
        // A page read out now may predate the mark: read again after it.
        if state.collections.activity.inflight.is_some() {
            state.collections.activity.stale = true;
        }
        return;
    }
    if !pending {
        return;
    }
    if let Some(i) = state
        .activity
        .as_mut()
        .and_then(|l| l.iter_mut().find(|i| i.key == item.key))
        && !i.unread
    {
        i.unread = true;
        fx.push(Effect::Changed(Changed::Activity));
    }
}

/// `ActivityChanged`: replace or insert one item of a feed already held.
pub(crate) fn activity_event(
    state: &mut WorkspaceState,
    mut item: ActivityItem,
    fx: &mut Vec<Effect>,
) {
    // A page read out now may predate this change: read again after it.
    if state.collections.activity.inflight.is_some() {
        state.collections.activity.stale = true;
    }
    if state.collections.activity_marking.contains(&item.key) {
        if item.unread {
            // The mark write is out: the item stays read.
            item.unread = false;
        } else {
            // The service echoes the mark: a later failure must not undo it.
            state.collections.activity_marking.remove(&item.key);
        }
    }
    let Some(list) = state.activity.as_mut() else {
        return;
    };
    match list.iter().position(|i| i.key == item.key) {
        Some(p) => list[p] = item,
        None => list.push(item),
    }
    sort_activity(list);
    fx.push(Effect::Changed(Changed::Activity));
}

/// `ActivityRemoved`: drop one held item.
pub(crate) fn activity_removed(state: &mut WorkspaceState, key: &Arc<str>, fx: &mut Vec<Effect>) {
    state.collections.activity_marking.remove(key);
    let Some(list) = state.activity.as_mut() else {
        return;
    };
    let before = list.len();
    list.retain(|i| i.key != *key);
    if list.len() != before {
        fx.push(Effect::Changed(Changed::Activity));
    }
}
