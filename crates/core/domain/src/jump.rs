//! Jump to any message: a window detached from the live end holds the
//! neighbourhood of the target until the user scrolls back down.

use crate::ids::{ConversationId, MessageId, MessageTs};
use crate::model::{HistoryPage, Message, PersistOp};
use crate::reduce::{Changed, Effect, window};
use crate::search::AroundPage;
use crate::state::WorkspaceState;
use crate::sync_types::{Above, Gap};
use crate::threads;

/// A held message: in a channel window or in any open thread's replies.
fn held(state: &WorkspaceState, id: &MessageId) -> Option<(Message, bool)> {
    if let Some(m) = state
        .windows
        .get(&id.conversation)
        .and_then(|w| w.messages().iter().find(|m| m.id == *id))
    {
        return Some((m.clone(), true));
    }
    state
        .threads
        .values()
        .find_map(|t| t.replies.messages().iter().find(|m| m.id == *id))
        .map(|m| (m.clone(), false))
}

fn mark(state: &mut WorkspaceState, id: MessageId, fx: &mut Vec<Effect>) {
    let c = id.conversation.clone();
    state.jump = Some(id);
    fx.push(Effect::Changed(Changed::Jump(c)));
}

/// Opens the thread of `reply` with the reply as its jump target, then
/// brings the root into view in the channel.
fn open_reply(
    state: &mut WorkspaceState,
    reply: Message,
    root: crate::ids::MessageTs,
    fx: &mut Vec<Effect>,
) {
    let root = threads::root_id(&reply.id.conversation, &root);
    let replies = &mut threads::entry(state, &root).replies;
    replies.insert(reply.clone());
    replies.note_load();
    threads::open_as(state, root.clone(), false, false, fx);
    if let Some(t) = state.threads.get_mut(&root) {
        t.jump = Some(reply.id);
    }
    let in_window = state
        .windows
        .get(&root.conversation)
        .is_some_and(|w| w.messages().iter().any(|m| m.id == root));
    if in_window {
        mark(state, root, fx);
    } else {
        fx.push(Effect::FetchAround { target: root });
    }
}

pub(crate) fn jump_to_date(
    state: &mut WorkspaceState,
    c: ConversationId,
    at: MessageTs,
    fx: &mut Vec<Effect>,
) {
    let target = state.windows.get(&c).and_then(|w| {
        let msgs = w.messages();
        match msgs.iter().position(|m| m.id.ts >= at) {
            // The first message of the day is only known when nothing older
            // can hide before it.
            Some(i) if i > 0 || !w.has_more_before() => Some(msgs[i].id.clone()),
            Some(_) => None,
            // Every held message is older and nothing newer exists: the day
            // has no messages yet, land on the newest.
            None if w.is_live() => msgs.last().map(|m| m.id.clone()),
            None => None,
        }
    });
    match target {
        Some(id) => {
            state.date_jump = None;
            mark(state, id, fx);
        }
        None => {
            let id = MessageId {
                conversation: c,
                ts: at,
            };
            state.date_jump = Some(id.clone());
            fx.push(Effect::FetchAround { target: id });
        }
    }
}

pub(crate) fn jump_to(state: &mut WorkspaceState, id: MessageId, fx: &mut Vec<Effect>) {
    state.date_jump = None;
    match held(state, &id) {
        Some((m, in_channel)) => match m.thread_root.clone() {
            Some(r) if !(in_channel && m.broadcast) => open_reply(state, m, r, fx),
            _ if in_channel => mark(state, id, fx),
            _ => fx.push(Effect::FetchAround { target: id }),
        },
        None => fx.push(Effect::FetchAround { target: id }),
    }
}

fn above(has_more_after: bool) -> Above {
    if has_more_after {
        Above::Unknown
    } else {
        Above::Live
    }
}

/// A page is stored away from the live end of `c` (a jump's page, or one a
/// host stored directly). With newer messages past the page, the rows stored
/// on top lead up to the newest messages only if the window followed them
/// until now; a window detached before keeps what was known when it left.
pub(crate) fn note_top(state: &mut WorkspaceState, c: &ConversationId, has_more_after: bool) {
    if !has_more_after {
        state.open_tops.remove(c);
        return;
    }
    let known = state.windows.get(c).is_some_and(|w| {
        !w.is_painted() && (!w.is_live() || (w.is_loaded() && !w.may_have_hole()))
    });
    if !known {
        state.top_marks += 1;
        state.open_tops.insert(c.clone(), state.top_marks);
    }
}

/// Stores a message that has just been posted. The first one over rows that
/// may end short of it (`open_tops`) is stored as a page of one, which records
/// the hole down to the nearest stored row; any other is one plain write.
pub(crate) fn persist_posted(state: &mut WorkspaceState, m: Message, fx: &mut Vec<Effect>) {
    let conversation = m.id.conversation.clone();
    let in_channel = m.broadcast || m.thread_root.as_ref().is_none_or(|r| *r == m.id.ts);
    let op = if in_channel && state.open_tops.remove(&conversation).is_some() {
        PersistOp::Page {
            conversation,
            messages: vec![m],
            more_before: true,
            above: Above::Live,
        }
    } else {
        PersistOp::Messages {
            conversation,
            messages: vec![m],
        }
    };
    fx.push(Effect::Persist(op));
}

pub(crate) fn around_loaded(
    state: &mut WorkspaceState,
    target: MessageId,
    page: AroundPage,
    fx: &mut Vec<Effect>,
) {
    let c = target.conversation.clone();
    state.newer_inflight.remove(&c);
    if state.date_jump.as_ref() == Some(&target) && page.messages.is_empty() {
        // A date with no messages around it: the window stays as it is.
        state.date_jump = None;
        return;
    }
    if state.date_jump.as_ref() == Some(&target) {
        state.date_jump = None;
        note_top(state, &c, page.has_more_after);
        let chosen = page
            .messages
            .iter()
            .find(|m| m.id.ts >= target.ts)
            .or(page.messages.last())
            .map(|m| m.id.clone());
        let w = window(state, &c);
        w.replace(
            page.messages.clone(),
            chosen.as_ref(),
            page.has_more_before,
            page.has_more_after,
        );
        w.note_load();
        fx.push(Effect::Persist(PersistOp::Page {
            conversation: c.clone(),
            messages: page.messages,
            more_before: page.has_more_before,
            above: above(page.has_more_after),
        }));
        fx.push(Effect::Changed(Changed::Timeline(c)));
        if let Some(id) = chosen {
            mark(state, id, fx);
        }
        return;
    }
    let found = page.messages.iter().find(|m| m.id == target).cloned();
    if let Some(m) = &found
        && let Some(r) = m.thread_root.clone()
        && !m.broadcast
    {
        fx.push(Effect::Persist(PersistOp::Messages {
            conversation: c,
            messages: vec![m.clone()],
        }));
        open_reply(state, m.clone(), r, fx);
        return;
    }
    note_top(state, &c, page.has_more_after);
    let w = window(state, &c);
    w.replace(
        page.messages.clone(),
        Some(&target),
        page.has_more_before,
        page.has_more_after,
    );
    w.note_load();
    fx.push(Effect::Persist(PersistOp::Page {
        conversation: c.clone(),
        messages: page.messages,
        more_before: page.has_more_before,
        above: above(page.has_more_after),
    }));
    fx.push(Effect::Changed(Changed::Timeline(c)));
    if found.is_some() {
        mark(state, target, fx);
    }
}

pub(crate) fn newer_loaded(
    state: &mut WorkspaceState,
    c: ConversationId,
    after: MessageTs,
    page: HistoryPage,
    fx: &mut Vec<Effect>,
) {
    // The page follows `after`. A window that no longer ends there (another
    // jump, or an earlier answer of the same fetch) has no use for it: the
    // page would not touch its messages, nor say anything about a gap.
    if state.newer_inflight.get(&c) == Some(&after) {
        state.newer_inflight.remove(&c);
    }
    let Some(w) = state
        .windows
        .get_mut(&c)
        .filter(|w| !w.is_live() && w.newest_delivered_ts() == Some(&after))
    else {
        return;
    };
    let more = page.has_more && !page.messages.is_empty();
    // Nothing is missing between `after` and the page's newest.
    let joined = page
        .messages
        .iter()
        .map(|m| &m.id.ts)
        .max()
        .cloned()
        .map(|newest| (after, newest));
    for m in page.messages.iter().cloned() {
        w.insert(m);
    }
    w.set_has_more_after(more);
    w.note_load();
    fx.push(Effect::Persist(PersistOp::Page {
        conversation: c.clone(),
        messages: page.messages,
        more_before: false,
        above: above(more),
    }));
    if let Some((after, before)) = joined.filter(|(a, b)| a < b) {
        fx.push(Effect::Persist(PersistOp::CloseGap(Gap {
            conversation: c.clone(),
            after,
            before,
        })));
    }
    fx.push(Effect::Changed(Changed::Timeline(c.clone())));
    if !more {
        state.open_tops.remove(&c);
        crate::unread::maybe_mark_read(state, &c, fx);
    }
}

pub(crate) fn to_latest(state: &mut WorkspaceState, c: ConversationId, fx: &mut Vec<Effect>) {
    state.windows.remove(&c);
    state.newer_inflight.remove(&c);
    if state
        .date_jump
        .as_ref()
        .is_some_and(|d| d.conversation == c)
    {
        state.date_jump = None;
    }
    if state.jump.as_ref().is_some_and(|j| j.conversation == c) {
        state.jump = None;
    }
    fx.push(Effect::Reload(c.clone()));
    fx.push(Effect::Changed(Changed::Timeline(c)));
}

pub(crate) fn newer_failed(state: &mut WorkspaceState, c: &ConversationId, after: &MessageTs) {
    if state.newer_inflight.get(c) == Some(after) {
        state.newer_inflight.remove(c);
    }
}
