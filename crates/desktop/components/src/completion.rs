//! Composer pickers: `@` people and groups, `#` conversations and `:` emoji.

use domain::{
    Broadcast, ComposedSpan, ConversationId, ConversationKind, CustomEmoji, EmojiRef, Inline,
    WorkspaceState,
};
use gpui::SharedString;

use crate::emoji_picker::fuzzy_score;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    Person,
    Conversation,
    Emoji,
}

/// One row of a picker. `label` is what accepting inserts.
#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub label: SharedString,
    pub detail: Option<SharedString>,
    /// Members of a user group row (shown as "Group · N people"); `None` otherwise.
    pub members: Option<u32>,
    /// "Group · N people" for a group row, localised once when the picker opens.
    pub members_label: Option<SharedString>,
    /// A custom emoji's image, drawn before the label; `None` for other rows.
    pub image: Option<domain::ImageRef>,
    pub inline: domain::Inline,
}

/// A trigger word at the caret: `@`, `#` or `:` at the start of a word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    pub kind: CompletionKind,
    /// Byte offset of the trigger character.
    pub start: usize,
    /// What was typed after it.
    pub query: String,
}

/// The picker the caret is in, if any. `@` and `#` open at once, `:` after two characters;
/// the trigger must start a word (so `a@b` and `mail#x` stay text), and a picked span
/// never reopens one.
pub fn detect(text: &str, caret: usize, spans: &[ComposedSpan]) -> Option<Trigger> {
    let prefix = text.get(..caret)?;
    let start = prefix
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    if spans
        .iter()
        .any(|s| s.range.start < caret && start < s.range.end)
    {
        return None;
    }
    let word = &prefix[start..];
    let mut chars = word.chars();
    let kind = match chars.next()? {
        '@' => CompletionKind::Person,
        '#' => CompletionKind::Conversation,
        ':' => CompletionKind::Emoji,
        _ => return None,
    };
    let query = chars.as_str();
    if kind == CompletionKind::Emoji
        && (query.chars().count() < 2
            || !query
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '+' | '-')))
    {
        return None;
    }
    Some(Trigger {
        kind,
        start,
        query: query.to_string(),
    })
}

/// People and user groups (and `@here`, `@channel`, `@everyone` outside direct messages)
/// matching `query`. Broadcasts lead, then names that start with the query (alphabetically),
/// then the other fuzzy matches by score. A group matches on its handle and name.
pub fn people(
    state: &WorkspaceState,
    conversation: Option<&ConversationId>,
    query: &str,
) -> Vec<Completion> {
    use std::cmp::Ordering;
    use std::collections::BinaryHeap;

    /// What a surviving row turns into.
    enum Source<'a> {
        Broadcast(&'static str, Broadcast),
        Member(&'a domain::Member, &'a str),
        Group(&'a domain::UserGroup),
    }
    /// A candidate row. `Ord` is the picker's order (best first is least), made total
    /// by `seq`, the order the rows were met in, so ties keep a stable sort's result.
    struct Cand<'a> {
        bucket: u8,
        /// Lower is better; 0 where the score does not rank (prefix matches, empty query).
        rank: i64,
        name: &'a str,
        seq: usize,
        source: Source<'a>,
    }
    impl Ord for Cand<'_> {
        fn cmp(&self, o: &Self) -> Ordering {
            (self.bucket, self.rank)
                .cmp(&(o.bucket, o.rank))
                .then_with(|| lower_cmp(self.name, o.name))
                .then_with(|| self.seq.cmp(&o.seq))
        }
    }
    impl PartialOrd for Cand<'_> {
        fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
            Some(self.cmp(o))
        }
    }
    impl PartialEq for Cand<'_> {
        fn eq(&self, o: &Self) -> bool {
            self.cmp(o) == Ordering::Equal
        }
    }
    impl Eq for Cand<'_> {}

    let q = query.to_lowercase();
    // The worst of the best SOURCE_LIMIT rows so far is the heap's top.
    let mut best: BinaryHeap<Cand> = BinaryHeap::with_capacity(SOURCE_LIMIT + 1);
    let mut seq = 0usize;
    fn offer<'a>(cand: Cand<'a>, best: &mut BinaryHeap<Cand<'a>>) {
        if best.len() == SOURCE_LIMIT {
            if best.peek().is_some_and(|w| cand >= *w) {
                return;
            }
            best.pop();
        }
        best.push(cand);
    }
    // The score ranks fuzzy matches, unless the query is empty.
    let rank = |bucket: u8, score: i32| match bucket {
        1 => 0,
        2 if q.is_empty() => 0,
        _ => -i64::from(score),
    };
    let direct = conversation
        .and_then(|c| state.conversations.get(c))
        .is_some_and(|c| c.kind == ConversationKind::Direct);
    if !direct {
        for (name, b) in [
            ("here", Broadcast::Here),
            ("channel", Broadcast::Channel),
            ("everyone", Broadcast::Everyone),
        ] {
            if name.starts_with(&q) {
                // The three keep their order: `here` < `channel` < `everyone` is by index.
                offer(
                    Cand {
                        bucket: 0,
                        rank: seq as i64,
                        name: "",
                        seq,
                        source: Source::Broadcast(name, b),
                    },
                    &mut best,
                );
                seq += 1;
            }
        }
    }
    for m in state.members.values().filter(|m| !m.deleted) {
        let Some(name) = [&m.display_name, &m.real_name, &m.handle]
            .into_iter()
            .find(|n| !n.is_empty())
            .map(|n| &**n)
        else {
            continue;
        };
        // The names are often the same string; scoring it once gives the same maximum.
        let (d, r, h) = (&*m.display_name, &*m.real_name, &*m.handle);
        let score = [
            Some(d),
            (r != d).then_some(r),
            (h != d && h != r).then_some(h),
        ]
        .into_iter()
        .flatten()
        .filter_map(|n| fuzzy_score(query, n))
        .max();
        let Some(score) = score else { continue };
        let bucket = if !q.is_empty() && lower_starts_with(name, &q) {
            1
        } else {
            2
        };
        offer(
            Cand {
                bucket,
                rank: rank(bucket, score),
                name,
                seq,
                source: Source::Member(m, name),
            },
            &mut best,
        );
        seq += 1;
    }
    for g in state.user_groups.values() {
        let score = [&*g.handle, &*g.name]
            .into_iter()
            .filter_map(|n| fuzzy_score(query, n))
            .max();
        let Some(score) = score else { continue };
        let bucket = if !q.is_empty()
            && (lower_starts_with(&g.handle, &q) || lower_starts_with(&g.name, &q))
        {
            1
        } else {
            2
        };
        offer(
            Cand {
                bucket,
                rank: rank(bucket, score),
                name: &g.handle,
                seq,
                source: Source::Group(g),
            },
            &mut best,
        );
        seq += 1;
    }
    best.into_sorted_vec()
        .into_iter()
        .map(|c| match c.source {
            Source::Broadcast(name, b) => Completion {
                label: format!("@{name}").into(),
                detail: None,
                members: None,
                members_label: None,
                image: None,
                inline: Inline::Broadcast(b),
            },
            Source::Member(m, name) => {
                let detail =
                    (!m.handle.is_empty() && *m.handle != *name).then(|| format!("@{}", m.handle));
                Completion {
                    label: format!("@{name}").into(),
                    detail: detail.map(Into::into),
                    members: None,
                    members_label: None,
                    image: None,
                    inline: Inline::User {
                        id: m.id.clone(),
                        label: None,
                    },
                }
            }
            Source::Group(g) => {
                let detail = (!g.name.is_empty() && *g.name != *g.handle).then(|| g.name.clone());
                Completion {
                    label: format!("@{}", g.handle).into(),
                    detail: detail.map(|d| d.to_string().into()),
                    members: Some(g.member_count),
                    members_label: None,
                    image: None,
                    inline: Inline::Group {
                        id: g.id.clone(),
                        label: None,
                    },
                }
            }
        })
        .collect()
}

/// `str::to_lowercase` differs from the per-char mapping only for a capital sigma (its
/// final form depends on context), so those rare strings take the allocating path.
fn has_sigma(s: &str) -> bool {
    s.contains('\u{3a3}')
}

/// `a.to_lowercase().cmp(&b.to_lowercase())` without the two copies.
fn lower_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    if has_sigma(a) || has_sigma(b) {
        return a.to_lowercase().cmp(&b.to_lowercase());
    }
    if a.is_ascii() && b.is_ascii() {
        return a
            .bytes()
            .map(|c| c.to_ascii_lowercase())
            .cmp(b.bytes().map(|c| c.to_ascii_lowercase()));
    }
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

/// `s.to_lowercase().starts_with(q)` (`q` already lowercase) without the copy.
fn lower_starts_with(s: &str, q: &str) -> bool {
    if has_sigma(s) {
        return s.to_lowercase().starts_with(q);
    }
    if s.is_ascii() && q.is_ascii() {
        return s.len() >= q.len() && s.as_bytes()[..q.len()].eq_ignore_ascii_case(q.as_bytes());
    }
    let mut lower = s.chars().flat_map(char::to_lowercase);
    q.chars().all(|c| lower.next() == Some(c))
}

/// Channels and private channels matching `query`.
pub fn conversations(state: &WorkspaceState, query: &str) -> Vec<Completion> {
    let mut rows: Vec<(i32, &str, Completion)> = state
        .conversations
        .values()
        .filter(|c| {
            matches!(
                c.kind,
                ConversationKind::Channel | ConversationKind::PrivateChannel
            ) && !c.is_archived
                && !c.name.is_empty()
        })
        .filter_map(|c| {
            fuzzy_score(query, &c.name).map(|s| {
                (
                    s,
                    &*c.name,
                    Completion {
                        label: format!("#{}", c.name).into(),
                        detail: None,
                        members: None,
                        members_label: None,
                        image: None,
                        inline: Inline::Conversation {
                            id: c.id.clone(),
                            label: None,
                        },
                    },
                )
            })
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    rows.into_iter().take(SOURCE_LIMIT).map(|r| r.2).collect()
}

/// Standard and custom emoji whose shortcode matches `query`, best first.
pub fn emoji<'a>(
    custom: impl IntoIterator<Item = &'a CustomEmoji>,
    query: &str,
) -> Vec<Completion> {
    let mut rows: Vec<(i32, String, Completion)> = Vec::new();
    for c in custom {
        if let Some(s) = fuzzy_score(query, &c.shortcode) {
            rows.push((
                s,
                c.shortcode.to_string(),
                Completion {
                    label: format!(":{}:", c.shortcode).into(),
                    detail: None,
                    members: None,
                    members_label: None,
                    image: Some(c.image.clone()),
                    inline: Inline::Emoji(EmojiRef {
                        shortcode: c.shortcode.clone(),
                        unicode: None,
                        skin_tone: None,
                    }),
                },
            ));
        }
    }
    for e in emojis::iter().filter(|e| e.skin_tone().is_none_or(|t| t == emojis::SkinTone::Default))
    {
        let best = e
            .shortcodes()
            .filter_map(|c| fuzzy_score(query, c).map(|s| (s, c)))
            .max_by_key(|(s, _)| *s);
        if let Some((s, code)) = best {
            rows.push((
                s,
                code.to_string(),
                Completion {
                    label: e.as_str().to_string().into(),
                    detail: Some(format!(":{code}:").into()),
                    members: None,
                    members_label: None,
                    image: None,
                    inline: Inline::Emoji(EmojiRef {
                        shortcode: code.into(),
                        unicode: Some(e.as_str().into()),
                        skin_tone: None,
                    }),
                },
            ));
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    rows.into_iter().take(SOURCE_LIMIT).map(|r| r.2).collect()
}

/// A provider's decoded markup with each mention shown by its current name, as the
/// completion inserts it: people by name, channels by `#name`, groups by `@handle`
/// (each falling back to the token's own label).
pub fn relabel_decoded(state: &WorkspaceState, t: &domain::ComposedText) -> domain::ComposedText {
    t.relabel(|i| match i {
        Inline::User { id, label } => state
            .members
            .get(id)
            .and_then(crate::sidebar::best_name)
            .map(|n| format!("@{n}"))
            .or_else(|| label.as_ref().map(|l| format!("@{l}"))),
        Inline::Conversation { id, label } => state
            .conversations
            .get(id)
            .filter(|c| !c.name.is_empty())
            .map(|c| format!("#{}", c.name))
            .or_else(|| label.as_ref().map(|l| format!("#{l}"))),
        Inline::Group { id, label } => state
            .user_groups
            .get(id)
            .filter(|g| !g.handle.is_empty())
            .map(|g| format!("@{}", g.handle))
            .or_else(|| {
                label
                    .as_ref()
                    .map(|l| format!("@{}", l.trim_start_matches('@')))
            }),
        _ => None,
    })
}

/// Rows kept per query before the composer applies its own limit.
pub const SOURCE_LIMIT: usize = 40;

#[cfg(test)]
mod tests {
    use super::*;

    fn kq(t: &str) -> Option<(CompletionKind, usize, String)> {
        detect(t, t.len(), &[]).map(|t| (t.kind, t.start, t.query))
    }

    #[test]
    fn triggers_start_a_word() {
        assert_eq!(kq("@"), Some((CompletionKind::Person, 0, "".into())));
        assert_eq!(
            kq("hi #ge"),
            Some((CompletionKind::Conversation, 3, "ge".into()))
        );
        assert_eq!(kq("x\n:ta"), Some((CompletionKind::Emoji, 2, "ta".into())));
        assert_eq!(kq("a@b"), None);
        assert_eq!(kq("mail#x"), None);
        assert_eq!(kq(":t"), None);
        assert_eq!(kq(":+1"), Some((CompletionKind::Emoji, 0, "+1".into())));
        assert_eq!(kq(":tada:"), None);
        assert_eq!(kq("@ana "), None);
        assert_eq!(kq("日本 @a"), Some((CompletionKind::Person, 7, "a".into())));
    }
    fn people_reference(
        state: &WorkspaceState,
        conversation: Option<&ConversationId>,
        query: &str,
    ) -> Vec<Completion> {
        let q = query.to_lowercase();
        // (bucket: 0 broadcast, 1 prefix, 2 fuzzy; score; sort name; row)
        let mut rows: Vec<(u8, i32, String, Completion)> = Vec::new();
        let direct = conversation
            .and_then(|c| state.conversations.get(c))
            .is_some_and(|c| c.kind == ConversationKind::Direct);
        if !direct {
            for (name, b) in [
                ("here", Broadcast::Here),
                ("channel", Broadcast::Channel),
                ("everyone", Broadcast::Everyone),
            ] {
                if name.starts_with(&q) {
                    // The three keep their order: `here` < `channel` < `everyone` is by index.
                    rows.push((
                        0,
                        -(rows.len() as i32),
                        String::new(),
                        Completion {
                            label: format!("@{name}").into(),
                            detail: None,
                            members: None,
                            members_label: None,
                            image: None,
                            inline: Inline::Broadcast(b),
                        },
                    ));
                }
            }
        }
        for m in state.members.values().filter(|m| !m.deleted) {
            let Some(name) = crate::sidebar::best_name(m) else {
                continue;
            };
            let name: &str = &name;
            let score = [&*m.display_name, &*m.real_name, &*m.handle]
                .into_iter()
                .filter_map(|n| fuzzy_score(query, n))
                .max();
            let Some(score) = score else { continue };
            let prefix = !q.is_empty() && name.to_lowercase().starts_with(&q);
            let detail =
                (!m.handle.is_empty() && *m.handle != *name).then(|| format!("@{}", m.handle));
            rows.push((
                if prefix { 1 } else { 2 },
                score,
                name.to_lowercase(),
                Completion {
                    label: format!("@{name}").into(),
                    detail: detail.map(Into::into),
                    members: None,
                    members_label: None,
                    image: None,
                    inline: Inline::User {
                        id: m.id.clone(),
                        label: None,
                    },
                },
            ));
        }
        for g in state.user_groups.values() {
            let score = [&*g.handle, &*g.name]
                .into_iter()
                .filter_map(|n| fuzzy_score(query, n))
                .max();
            let Some(score) = score else { continue };
            let prefix = !q.is_empty()
                && (g.handle.to_lowercase().starts_with(&q)
                    || g.name.to_lowercase().starts_with(&q));
            let detail = (!g.name.is_empty() && *g.name != *g.handle).then(|| g.name.clone());
            rows.push((
                if prefix { 1 } else { 2 },
                score,
                g.handle.to_lowercase(),
                Completion {
                    label: format!("@{}", g.handle).into(),
                    detail: detail.map(|d| d.to_string().into()),
                    members: Some(g.member_count),
                    members_label: None,
                    image: None,
                    inline: Inline::Group {
                        id: g.id.clone(),
                        label: None,
                    },
                },
            ));
        }
        rows.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| match a.0 {
                    // Prefix matches and the empty query sort by name alone.
                    1 => std::cmp::Ordering::Equal,
                    0 => b.1.cmp(&a.1),
                    _ if q.is_empty() => std::cmp::Ordering::Equal,
                    _ => b.1.cmp(&a.1),
                })
                .then_with(|| a.2.cmp(&b.2))
        });
        rows.into_iter().take(SOURCE_LIMIT).map(|r| r.3).collect()
    }

    /// A workspace of `n` members with ties (repeated names), mixed case, accents,
    /// empty display names, deleted members and a few groups.
    fn workspace(n: usize) -> WorkspaceState {
        use domain::test_support::member;
        let mut st = WorkspaceState::new(settings::WorkspaceKey::new("fake", "w1"), 10);
        let names = [
            "Ana Lopez",
            "ana lopez",
            "ANA LOPEZ",
            "Álvaro Ruiz",
            "alvaro ruiz",
            "Bob",
            "bob",
            "Carla Diaz",
            "Dan",
            "Zoë Ångström",
            "ΟΔΥΣΣΕΥΣ",
            "Maria José",
            "maría josé",
            "Ünal",
        ];
        for i in 0..n {
            let mut m = member(&format!("U{i:05}"), names[i % names.len()]);
            if i % 7 == 0 {
                m.display_name = "".into();
            }
            if i % 5 == 0 {
                m.handle = format!("h{}", i % 40).into();
            }
            if i % 11 == 0 {
                m.real_name = format!("Real {}", i % 90).into();
            }
            m.deleted = i % 13 == 0;
            st.members.insert(m.id.clone(), m);
        }
        for (i, (h, nm)) in [("eng", "Engineering"), ("anas", "Ana Team"), ("ops", "")]
            .into_iter()
            .enumerate()
        {
            st.user_groups.insert(
                format!("G{i}").into(),
                domain::UserGroup {
                    id: format!("G{i}").into(),
                    handle: h.into(),
                    name: nm.into(),
                    member_count: 3,
                    is_member: false,
                    description: "".into(),
                },
            );
        }
        st
    }

    #[test]
    fn people_matches_the_reference_order() {
        let st = workspace(3_000);
        for q in [
            "", "a", "A", "an", "ana l", "al", "á", "bob", "zo", "ο", "ς", "h1", "real", "e",
            "xyz", "@", "ü",
        ] {
            assert_eq!(
                people(&st, None, q),
                people_reference(&st, None, q),
                "query {q:?}"
            );
        }
    }
}
