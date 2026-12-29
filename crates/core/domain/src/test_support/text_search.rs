//! A real search over the messages the fake provider holds, for a demo a person
//! types into ([`FakeProvider::with_text_search`](super::FakeProvider::with_text_search)).

use std::sync::Arc;

use super::Inner;
use crate::{
    Conversation, ConversationKind, Has, HitSource, Message, MessageHit, SearchQuery, SearchSort,
    fold_diacritics, query_tokens,
};

/// The words (no case, no accents) and quoted phrases a hit has, and those it has not.
fn terms(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut wanted, mut unwanted) = (Vec::new(), Vec::new());
    for token in query_tokens(text) {
        let (list, word) = match token.strip_prefix('-') {
            Some(rest) if !rest.is_empty() => (&mut unwanted, rest),
            _ => (&mut wanted, token),
        };
        let word = word.trim_matches('"');
        let word = fold_diacritics(word).to_lowercase();
        if !word.is_empty() {
            list.push(word);
        }
    }
    (wanted, unwanted)
}

/// Whether the filters of `q` let messages of `c` through. `to:` leaves out
/// what those people wrote themselves, see [`passes`].
fn reads(q: &SearchQuery, c: &Conversation) -> bool {
    let direct_with = |people: &[crate::UserId]| {
        people.is_empty()
            || c.kind == ConversationKind::Direct
                && c.peer.as_ref().is_some_and(|p| people.contains(p))
    };
    (q.conversations.is_empty() || q.conversations.contains(&c.id))
        && direct_with(&q.with)
        && direct_with(&q.to)
}

/// Whether the filters of `q` let `m` through.
fn passes(q: &SearchQuery, m: &Message) -> bool {
    let by = |people: &[crate::UserId]| m.author.as_ref().is_some_and(|a| people.contains(a));
    // The day the message was written, in UTC.
    let day =
        m.id.ts
            .0
            .split('.')
            .next()
            .and_then(|s| s.parse().ok())
            .and_then(|s| jiff::Timestamp::from_second(s).ok())
            .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::UTC).date());
    (q.authors.is_empty() || by(&q.authors))
        && !by(&q.exclude_authors)
        && !by(&q.to)
        && (!q.is_thread || m.thread_root.is_some() || m.reply_count > 0)
        && q.before.is_none_or(|b| day.is_some_and(|d| d < b))
        && q.after.is_none_or(|a| day.is_some_and(|d| d > a))
        && q.has.iter().all(|h| match h {
            Has::File => !m.files.is_empty(),
            Has::Link => m.text.contains("://"),
            Has::Reaction => !m.reactions.is_empty(),
            Has::Pin => m.pinned,
        })
}

/// Every message `q` finds, the newest first unless `q` asks for the oldest.
pub(super) fn hits(g: &Inner, q: &SearchQuery, readable: fn(&str) -> String) -> Vec<MessageHit> {
    let (wanted, unwanted) = terms(&q.text);
    let mut found = Vec::new();
    for c in g.conversations.iter().filter(|c| reads(q, c)) {
        let Some(messages) = g.messages.get(&c.id) else {
            continue;
        };
        for m in messages.iter().filter(|m| passes(q, m)) {
            let snippet = readable(&m.text);
            let text = fold_diacritics(&snippet).to_lowercase();
            if wanted.iter().all(|w| text.contains(w.as_str()))
                && !unwanted.iter().any(|w| text.contains(w.as_str()))
            {
                found.push(MessageHit {
                    message: m.clone(),
                    snippet: Arc::from(snippet),
                    source: HitSource::Remote,
                });
            }
        }
    }
    found.sort_by(|a, b| b.message.id.ts.cmp(&a.message.id.ts));
    if q.sort == SearchSort::Oldest {
        found.reverse();
    }
    found
}
