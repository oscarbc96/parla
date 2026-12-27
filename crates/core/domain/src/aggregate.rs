//! Cross-workspace views: "All unreads", "All mentions" and the badge total.

use std::sync::Arc;

use settings::WorkspaceKey;

use crate::ids::{ConversationId, MessageId, MessageTs};
use crate::model::{ConversationKind, DeliveryState, Message};
use crate::schedule::{LocalScheduleState, ScheduleId};
use crate::state::WorkspaceState;
use crate::unread::counts_as_mention;

#[derive(Clone, Copy)]
pub struct WorkspaceRef<'a> {
    pub key: &'a WorkspaceKey,
    pub state: &'a WorkspaceState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AggregateRow {
    pub workspace: WorkspaceKey,
    pub conversation: ConversationId,
    pub name: Arc<str>,
    pub kind: ConversationKind,
    /// The user muted the conversation (its badge is drawn grey).
    pub muted: bool,
    pub unread: bool,
    pub mentions: u32,
    pub latest: Option<MessageTs>,
    pub last_read: Option<MessageTs>,
}

fn rows<'a>(
    ws: impl IntoIterator<Item = WorkspaceRef<'a>>,
    keep: impl Fn(&WorkspaceState, &crate::model::Conversation) -> bool,
) -> Vec<(AggregateRow, &'a WorkspaceState)> {
    let mut out = Vec::new();
    for w in ws {
        for c in w.state.conversations.values().filter(|c| keep(w.state, c)) {
            out.push((
                AggregateRow {
                    workspace: w.key.clone(),
                    conversation: c.id.clone(),
                    name: c.name.clone(),
                    kind: c.kind,
                    muted: w.state.is_muted(c),
                    unread: c.unread,
                    mentions: c.mentions,
                    latest: c.latest.clone(),
                    last_read: c.last_read.clone(),
                },
                w.state,
            ));
        }
    }
    // Mentions first, then newest first.
    out.sort_by(|(a, _), (b, _)| {
        (b.mentions > 0)
            .cmp(&(a.mentions > 0))
            .then_with(|| b.latest.cmp(&a.latest))
    });
    out
}

/// Unread conversations (muted ones only with mentions): mentions first,
/// then newest first.
pub fn all_unreads<'a>(ws: impl IntoIterator<Item = WorkspaceRef<'a>>) -> Vec<AggregateRow> {
    rows(ws, |st, c| c.unread && (!st.is_muted(c) || c.mentions > 0))
        .into_iter()
        .map(|(r, _)| r)
        .collect()
}

/// Conversations with mentions, each with the held messages after
/// `last_read` that mention the user, newest first.
pub fn all_mentions<'a>(
    ws: impl IntoIterator<Item = WorkspaceRef<'a>>,
) -> Vec<(AggregateRow, Vec<MessageId>)> {
    rows(ws, |_, c| c.mentions > 0)
        .into_iter()
        .map(|(r, st)| {
            let mut ids = Vec::new();
            if let (Some(me), Some(w), Some(conv)) = (
                &st.self_user,
                st.windows.get(&r.conversation),
                st.conversations.get(&r.conversation),
            ) {
                let read = conv.last_read.as_ref();
                for m in w.messages().iter().rev() {
                    if read.is_none_or(|t| m.id.ts > *t)
                        && m.author.as_ref() != Some(me)
                        && counts_as_mention(m, me, conv, st.is_muted(conv), &st.user_groups)
                    {
                        ids.push(m.id.clone());
                    }
                }
            }
            (r, ids)
        })
        .collect()
}

/// The newest `max` held messages of `conversation` after its `last_read`
/// (delivered, not mine; only mentions when muted), oldest first: the previews of an "All unreads" row. Empty when the
/// conversation has no held window.
pub fn unread_previews<'a>(
    state: &'a WorkspaceState,
    conversation: &ConversationId,
    max: usize,
) -> Vec<&'a Message> {
    let mut out: Vec<&Message> = unread_newest_first(state, conversation).take(max).collect();
    out.reverse();
    out
}

/// The held messages that make a conversation unread, newest first.
fn unread_newest_first<'a>(
    state: &'a WorkspaceState,
    conversation: &ConversationId,
) -> impl Iterator<Item = &'a Message> {
    let held = state
        .windows
        .get(conversation)
        .zip(state.conversations.get(conversation));
    held.into_iter().flat_map(move |(w, conv)| {
        let muted = state.is_muted(conv);
        let read = conv.last_read.as_ref();
        w.messages()
            .iter()
            .rev()
            .filter(move |m| read.is_none_or(|t| m.id.ts > *t))
            // Never my own or unsent messages; a muted (mention-only) row shows
            // the mentions that put it there.
            .filter(|m| m.state == DeliveryState::Delivered)
            .filter(move |m| match &state.self_user {
                Some(me) => {
                    m.author.as_ref() != Some(me)
                        && (!muted || counts_as_mention(m, me, conv, muted, &state.user_groups))
                }
                None => !muted,
            })
    })
}

/// Unread messages of a conversation that are held in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldUnread {
    pub count: u32,
    /// More may exist outside the held window.
    pub partial: bool,
}

/// How many unread messages of `conversation` are held; `None` when there are
/// none to count. Providers give no unread message count, so it counts what is
/// in memory. The count is exact only when all of this is proven, and partial
/// (more may exist) otherwise:
///
/// - nothing unread is older than the held rows: older history is known to
///   exist and the oldest held row is at or before the read marker, or a
///   history page was loaded and nothing older exists;
/// - the window is attached to the newest messages;
/// - it is not painted from the store awaiting its newest page;
/// - it carries no "maybe missed" mark (a reconnect, or rows from the store,
///   that no answer has confirmed since);
/// - the latest message of the conversation is known and held.
pub fn held_unread(state: &WorkspaceState, conversation: &ConversationId) -> Option<HeldUnread> {
    let count = unread_newest_first(state, conversation).count();
    if count == 0 {
        return None;
    }
    let w = state.windows.get(conversation)?;
    let conv = state.conversations.get(conversation)?;
    let read = conv.last_read.as_ref();
    let older_covered = if w.has_more_before() {
        w.messages()
            .first()
            .is_some_and(|m| read.is_some_and(|t| m.id.ts <= *t))
    } else {
        w.is_loaded()
    };
    let holds_latest = conv
        .latest
        .as_ref()
        .is_some_and(|l| w.newest_delivered_ts().is_some_and(|n| n >= l));
    let exact =
        older_covered && w.is_live() && !w.is_painted() && !w.may_have_hole() && holds_latest;
    Some(HeldUnread {
        count: u32::try_from(count).unwrap_or(u32::MAX),
        partial: !exact,
    })
}

/// One scheduled message of any workspace, provider-side or local.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AggregateScheduled {
    pub workspace: WorkspaceKey,
    pub id: ScheduleId,
    pub conversation: ConversationId,
    pub text: Arc<str>,
    /// Unix seconds.
    pub post_at: i64,
    /// Kept and sent by Parla itself.
    pub local: bool,
    pub state: Option<LocalScheduleState>,
}

/// Every scheduled message of every workspace, soonest first.
pub fn all_scheduled<'a>(
    ws: impl IntoIterator<Item = WorkspaceRef<'a>>,
) -> Vec<AggregateScheduled> {
    let mut out = Vec::new();
    for w in ws {
        out.extend(w.state.scheduled.iter().map(|m| AggregateScheduled {
            workspace: w.key.clone(),
            id: m.id.clone(),
            conversation: m.conversation.clone(),
            text: m.text.clone(),
            post_at: m.post_at,
            local: false,
            state: None,
        }));
        out.extend(w.state.local_schedules.iter().map(|m| AggregateScheduled {
            workspace: w.key.clone(),
            id: m.id.clone(),
            conversation: m.conversation.clone(),
            text: m.text.clone(),
            post_at: m.post_at,
            local: true,
            state: Some(m.state.clone()),
        }));
    }
    out.sort_by_key(|r| r.post_at);
    out
}
