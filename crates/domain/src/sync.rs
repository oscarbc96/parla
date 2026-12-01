//! Provider-neutral catch-up planning and history gaps.
//!
//! Cold start (from the store) and reconnect share this path: [`plan`] picks
//! the conversations that moved, [`run`] pages `history_between` within a
//! bound, and a [`Gap`] records whatever the bound left unfetched so scrolling
//! up can fill it later ([`next_older`]).

use std::collections::HashMap;

use crate::ids::{ConversationId, MessageTs};
use crate::model::{HistoryPage, Message, ProviderError};
use crate::provider::AROUND_MAX_PAGES;
use crate::provider::ChatProvider;
use crate::sync_types::{Above, ConversationCounts, Gap};

/// Pages fetched per conversation before the rest becomes a gap.
pub const CATCH_UP_MAX_PAGES: u32 = 5;
/// Messages per page (the web client's page size).
pub const CATCH_UP_PAGE: u32 = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatchUp {
    pub conversation: ConversationId,
    pub after: MessageTs,
}

#[derive(Clone, Debug)]
pub struct CatchUpResult {
    pub conversation: ConversationId,
    /// Ascending by ts.
    pub messages: Vec<Message>,
    pub gap: Option<Gap>,
}

/// Jobs for member conversations with a stored ts and a newer remote `latest`.
/// Conversations with nothing stored load their newest page on open.
pub fn plan(
    stored: &HashMap<ConversationId, MessageTs>,
    remote: &[ConversationCounts],
    member_of: impl Fn(&ConversationId) -> bool,
) -> Vec<CatchUp> {
    remote
        .iter()
        .filter(|c| member_of(&c.conversation))
        .filter_map(|c| {
            let after = stored.get(&c.conversation)?;
            let latest = c.latest.as_ref()?;
            (latest > after).then(|| CatchUp {
                conversation: c.conversation.clone(),
                after: after.clone(),
            })
        })
        .collect()
}

/// Pages newest first until the provider has no more or the bound is hit;
/// what remains below the oldest received message becomes the gap.
pub async fn run(
    provider: &dyn ChatProvider,
    job: CatchUp,
) -> Result<CatchUpResult, ProviderError> {
    let mut messages: Vec<Message> = Vec::new();
    let mut before: Option<MessageTs> = None;
    let mut gap = None;
    for _ in 0..CATCH_UP_MAX_PAGES {
        let page = provider
            .history_between(
                &job.conversation,
                job.after.clone(),
                before.clone(),
                CATCH_UP_PAGE,
            )
            .await?;
        let oldest = page.messages.iter().map(|m| m.id.ts.clone()).min();
        messages.extend(page.messages);
        match oldest {
            Some(o) if page.has_more => {
                gap = Some(Gap {
                    conversation: job.conversation.clone(),
                    after: job.after.clone(),
                    before: o.clone(),
                });
                before = Some(o);
            }
            _ => {
                gap = None;
                break;
            }
        }
    }
    messages.sort_by(|a, b| a.id.ts.cmp(&b.id.ts));
    messages.dedup_by(|a, b| a.id.ts == b.id.ts);
    Ok(CatchUpResult {
        conversation: job.conversation,
        messages,
        gap,
    })
}

/// Where the next page of older messages comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Older {
    Store,
    Remote {
        after: Option<MessageTs>,
        before: MessageTs,
    },
}

/// A gap that ends at the oldest held message is crossed remotely; with
/// nothing older stored the remote is asked for everything older (`after:
/// None`); otherwise the store has it.
pub fn next_older(oldest_held: &MessageTs, store_has_older: bool, gaps: &[Gap]) -> Older {
    if let Some(g) = gaps.iter().find(|g| g.before == *oldest_held) {
        return Older::Remote {
            after: Some(g.after.clone()),
            before: oldest_held.clone(),
        };
    }
    if store_has_older {
        Older::Store
    } else {
        Older::Remote {
            after: None,
            before: oldest_held.clone(),
        }
    }
}

/// Cuts a store page of older messages at the nearest hole under the oldest
/// held message, so one page never spans a hole; a hole the oldest held
/// message lies inside cuts right under it. With nothing left above the hole
/// the remote is asked for the range instead.
pub fn clip_at_gap(
    page: &mut Vec<Message>,
    oldest_held: &MessageTs,
    gaps: &[Gap],
) -> Option<Older> {
    let (floor, g) = gaps
        .iter()
        .filter(|g| g.after < *oldest_held)
        .map(|g| ((&g.before).min(oldest_held), g))
        .max_by(|a, b| a.0.cmp(b.0))?;
    page.retain(|m| m.id.ts >= *floor);
    page.is_empty().then(|| Older::Remote {
        after: Some(g.after.clone()),
        before: oldest_held.clone(),
    })
}

/// Cuts stored rows older than `ts` at the nearest hole under it: rows past
/// a gap are not known to lead up to `ts`. `true` when a hole is there, so
/// older messages exist whatever was kept.
pub fn clip_older(page: &mut Vec<Message>, ts: &MessageTs, gaps: &[Gap]) -> bool {
    let floor = gaps
        .iter()
        .filter(|g| g.after < *ts)
        .map(|g| (&g.before).min(ts))
        .max();
    if let Some(f) = floor {
        page.retain(|m| m.id.ts >= *f);
    }
    floor.is_some()
}

/// Cuts stored rows newer than `ts` at the nearest hole over it: rows past
/// a gap are not known to follow `ts`. `true` when a hole is there, so
/// newer messages exist whatever was kept.
pub fn clip_newer(page: &mut Vec<Message>, ts: &MessageTs, gaps: &[Gap]) -> bool {
    let ceiling = gaps
        .iter()
        .filter(|g| g.before > *ts)
        .map(|g| (&g.after).max(ts))
        .min();
    if let Some(c) = ceiling {
        page.retain(|m| m.id.ts <= *c);
    }
    ceiling.is_some()
}

/// The upper end of the nearest recorded hole over `ts`: what follows `ts`
/// up to there is fetched without paging down from the newest message.
pub fn hole_end(ts: &MessageTs, gaps: &[Gap]) -> Option<MessageTs> {
    gaps.iter()
        .map(|g| &g.before)
        .filter(|b| *b > ts)
        .min()
        .cloned()
}

/// The `limit` messages right after `after`, ascending. `history_between`
/// answers newest first, so they are reached by paging down from `until`
/// (the known upper end of the hole over `after`, see [`hole_end`]) or from
/// the newest message, at most [`AROUND_MAX_PAGES`] pages. `None` when that
/// does not reach them: a page that does not touch `after` is never
/// returned. With `until`, `has_more` only speaks for the messages under it.
pub async fn newer(
    provider: &dyn ChatProvider,
    conversation: &ConversationId,
    after: &MessageTs,
    until: Option<&MessageTs>,
    limit: u32,
) -> Result<Option<HistoryPage>, ProviderError> {
    let mut all: Vec<Message> = Vec::new();
    let mut bound: Option<MessageTs> = until.cloned();
    let mut reached = false;
    for _ in 0..AROUND_MAX_PAGES {
        let page = provider
            .history_between(conversation, after.clone(), bound.clone(), limit)
            .await?;
        let oldest = page.messages.iter().map(|m| m.id.ts.clone()).min();
        reached = !(page.has_more && oldest.is_some());
        bound = oldest.or(bound);
        all.extend(page.messages);
        if reached {
            break;
        }
    }
    if !reached {
        return Ok(None);
    }
    all.sort_by(|x, y| x.id.ts.cmp(&y.id.ts));
    let has_more = all.len() > limit as usize;
    all.truncate(limit as usize);
    Ok(Some(HistoryPage {
        messages: all,
        has_more,
    }))
}

/// The oldest and newest channel-level messages of a page (thread replies
/// that are not broadcast do not count).
pub fn page_span(messages: &[Message]) -> Option<(MessageTs, MessageTs)> {
    let mut ts = messages
        .iter()
        .filter(|m| m.broadcast || m.thread_root.as_ref().is_none_or(|r| *r == m.id.ts))
        .map(|m| &m.id.ts);
    let first = ts.next()?;
    let (lo, hi) = ts.fold((first, first), |(lo, hi), t| (lo.min(t), hi.max(t)));
    Some((lo.clone(), hi.clone()))
}

/// What a store held around a page before storing it: the nearest
/// channel-level messages under its oldest and over its newest message, and
/// whether those two ends were stored already.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Neighbours {
    pub below: Option<MessageTs>,
    pub above: Option<MessageTs>,
    pub oldest_stored: bool,
    pub newest_stored: bool,
}

/// The gap changes for a stored [`PersistOp::Page`](crate::PersistOp::Page).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageGaps {
    /// The range the page filled, to close first.
    pub close: Option<Gap>,
    pub add: Vec<Gap>,
}

/// A page is whole inside, so its range closes. An end that was stored
/// already keeps what the store knew about it; a new end with a stored
/// neighbour past it leaves a hole unless the page says nothing is there
/// (no more before, the live end, or `Above::Until` that neighbour).
/// Only for pages a provider answered: stored rows say nothing new.
pub fn page_gaps(
    conversation: &ConversationId,
    oldest: &MessageTs,
    newest: &MessageTs,
    more_before: bool,
    above: &Above,
    near: &Neighbours,
) -> PageGaps {
    let gap = |after: &MessageTs, before: &MessageTs| Gap {
        conversation: conversation.clone(),
        after: after.clone(),
        before: before.clone(),
    };
    // `Until(t)` fills up to `t` unless a stored row sits past `t`: then the
    // hole starts at the page's newest message, so `t` itself is fetched.
    let past = |t: &MessageTs| near.above.as_ref().is_some_and(|a| a > t);
    let top = match above {
        Above::Until(t) if t > newest && !past(t) => t,
        _ => newest,
    };
    let mut out = PageGaps {
        close: (oldest < top).then(|| gap(oldest, top)),
        add: Vec::new(),
    };
    if let Some(b) = near
        .below
        .as_ref()
        .filter(|_| more_before && !near.oldest_stored)
    {
        out.add.push(gap(b, oldest));
    }
    let open = match above {
        Above::Live => false,
        Above::Unknown => true,
        Above::Until(t) => past(t),
    };
    if let Some(a) = near.above.as_ref().filter(|_| open && !near.newest_stored) {
        out.add.push(gap(newest, a));
    }
    out
}

/// The range a gap-fill page covered, to hand to `PersistOp::CloseGap`.
/// A page that exhausted the range covers all of it; a full page covers down
/// to its oldest message. `None` when nothing was covered or no lower bound.
pub(crate) fn covered(
    conversation: &ConversationId,
    after: Option<&MessageTs>,
    before: &MessageTs,
    page_oldest: Option<&MessageTs>,
    has_more: bool,
) -> Option<Gap> {
    let lower = if has_more { page_oldest? } else { after? };
    (lower < before).then(|| Gap {
        conversation: conversation.clone(),
        after: lower.clone(),
        before: before.clone(),
    })
}
