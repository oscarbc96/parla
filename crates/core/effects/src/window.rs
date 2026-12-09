//! Window loads that read the store before the provider: a jump to a message
//! and the page after a detached window.

use domain::WorkspaceState;
use domain::sync;
use domain::{
    AroundPage, ChatProvider, ConversationId, HistoryPage, Message, MessageId, MessageTs,
    ProviderError,
};
use settings::WorkspaceKey;
use store::Store;

/// The page around `target`. The store first: when it holds half a page on
/// both sides of the target the provider is not asked. A partial page still
/// serves when the provider cannot answer (offline).
pub async fn around(
    p: &dyn ChatProvider,
    st: &dyn Store,
    ws: &WorkspaceKey,
    target: &MessageId,
    page: u32,
) -> Result<AroundPage, ProviderError> {
    let t = target;
    let half = (page / 2) as usize;
    let at = st.message(ws, &t.conversation, &t.ts).await.ok().flatten();
    let mut held = None;
    if let Some(at) = at {
        let mut before = st
            .messages_before(ws, &t.conversation, Some(t.ts.clone()), half)
            .await
            .unwrap_or_default();
        let mut after = st
            .messages_after(ws, &t.conversation, &t.ts, half)
            .await
            .unwrap_or_default();
        // Stored rows past a recorded hole are not the target's neighbours:
        // the page stops there.
        let gaps = st.gaps(ws, &t.conversation).await.unwrap_or_default();
        let hole_before = sync::clip_older(&mut before, &t.ts, &gaps);
        let hole_after = sync::clip_newer(&mut after, &t.ts, &gaps);
        let full = (before.len() == half, after.len() == half);
        before.reverse();
        before.push(at);
        before.extend(after);
        let held_page = AroundPage {
            messages: before,
            has_more_before: full.0 || hole_before,
            has_more_after: full.1 || hole_after,
        };
        if full == (true, true) {
            return Ok(held_page);
        }
        held = Some(held_page);
    }
    match p.history_around(&t.conversation, &t.ts, page).await {
        Ok(found) if held.is_none() || found.messages.iter().any(|m| m.id.ts == t.ts) => Ok(found),
        // The provider's page lacks the target: the held page (`held` is set,
        // the first arm took every other `Ok`) serves.
        Ok(found) => Ok(held.unwrap_or(found)),
        Err(e) => held.ok_or(e),
    }
}

/// The page of messages after `after`. `Ok(None)`: out of reach, the provider
/// has no page that touches `after`.
pub async fn newer(
    p: &dyn ChatProvider,
    st: &dyn Store,
    ws: &WorkspaceKey,
    c: &ConversationId,
    after: &MessageTs,
    page: u32,
) -> Result<Option<HistoryPage>, ProviderError> {
    // The store first: a full page after `after` needs no request.
    let n = page as usize;
    let mut stored = st
        .messages_after(ws, c, after, n + 1)
        .await
        .unwrap_or_default();
    // Stored rows past a recorded hole do not follow `after`: what is under
    // the hole serves, the rest is fetched.
    let gaps = st.gaps(ws, c).await.unwrap_or_default();
    let hole = sync::clip_newer(&mut stored, after, &gaps);
    if stored.len() > n || (hole && !stored.is_empty()) {
        stored.truncate(n);
        return Ok(Some(HistoryPage {
            messages: stored,
            has_more: true,
            thread_read: None,
        }));
    }
    // Under a recorded hole paging stays inside it, however far the live end
    // is. The provider's page touches `after`, or there is none.
    let until = sync::hole_end(after, &gaps);
    let found = sync::newer(p, c, after, until.as_ref(), page).await?;
    let (mut found, until) = match (found, until) {
        (Some(found), Some(until)) if !found.has_more => (found, until),
        (found, _) => return Ok(found),
    };
    // The hole is used up: the stored rows from its upper end follow, up to
    // the next hole.
    let from = found.messages.last().map_or(after, |m| &m.id.ts);
    let mut rest = st
        .messages_after(ws, c, from, n + 1)
        .await
        .unwrap_or_default();
    sync::clip_newer(&mut rest, &until, &gaps);
    found.messages.extend(rest);
    if found.messages.is_empty() {
        // Nothing in the hole and nothing stored over it.
        return sync::newer(p, c, after, None, page).await;
    }
    found.messages.truncate(n);
    found.has_more = true;
    Ok(Some(found))
}

/// Whether the window of `c` is detached from the live end and ends at
/// `after`: a `FetchNewer { after }` that found nothing leaves it with a
/// bottom that never loads, so the host jumps to the latest messages. False
/// when the window moved on while the fetch was out.
pub fn newer_stuck(state: &WorkspaceState, c: &ConversationId, after: &MessageTs) -> bool {
    state
        .windows
        .get(c)
        .is_some_and(|w| !w.is_live() && w.newest_delivered_ts() == Some(after))
}

/// Where the page of messages older than the oldest held one comes from.
#[derive(Debug)]
pub enum Older {
    /// The store holds it, oldest first (never spanning a recorded hole).
    Store(Vec<Message>),
    /// The provider: the page before `before` (`after` is `None`), or the
    /// range of a recorded hole.
    Remote {
        after: Option<MessageTs>,
        before: MessageTs,
    },
}

/// The older page of `c` below `oldest`, store first: the rows it keeps up to
/// the nearest recorded hole, and the provider for a hole or for history the
/// store never had (`domain::sync::next_older`).
pub async fn older(
    st: &dyn Store,
    ws: &WorkspaceKey,
    c: &ConversationId,
    oldest: &MessageTs,
    page: usize,
) -> Older {
    let gaps = st.gaps(ws, c).await.unwrap_or_default();
    let has_older = st
        .messages_before(ws, c, Some(oldest.clone()), 1)
        .await
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    match sync::next_older(oldest, has_older, &gaps) {
        sync::Older::Store => {
            let mut v = st
                .messages_before(ws, c, Some(oldest.clone()), page)
                .await
                .unwrap_or_default();
            // A store page never spans a recorded hole.
            match sync::clip_at_gap(&mut v, oldest, &gaps) {
                Some(sync::Older::Remote { after, before }) => Older::Remote { after, before },
                _ => {
                    v.reverse();
                    Older::Store(v)
                }
            }
        }
        sync::Older::Remote { after, before } => Older::Remote { after, before },
    }
}
