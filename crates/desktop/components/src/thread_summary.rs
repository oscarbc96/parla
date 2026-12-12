//! The "N replies" row shown under a thread root.

use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::Arc;

use domain::{ImageRef, Member, Message, MessageId, MessageTs, UserId};
use gpui::SharedString;
use i18n::{LanguageIdentifier, Localizer};
use jiff::Timestamp;
use lru::LruCache;

/// At most this many reply authors are listed.
pub const MAX_AUTHORS: usize = 3;

/// One reply author in a thread summary's avatar stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SummaryAuthor {
    /// Display name, also the initials' source when there is no picture.
    pub name: SharedString,
    /// The name's initials, kept so a redraw does not derive them again.
    pub initials: SharedString,
    pub image: Option<ImageRef>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSummary {
    /// `"1 reply"` or `"N replies"`.
    pub label: SharedString,
    pub authors: Vec<SummaryAuthor>,
    /// Relative time of the latest reply, e.g. `"5 minutes ago"`; empty when
    /// unknown.
    pub latest: SharedString,
}

fn secs(ts: &MessageTs) -> Option<i64> {
    ts.0.split('.').next()?.parse().ok()
}

/// "just now", "5 minutes ago", ... for `then` as seen at `now` (Unix seconds).
pub fn relative_time(then: i64, now: i64, l: &Localizer) -> String {
    match (Timestamp::from_second(then), Timestamp::from_second(now)) {
        (Ok(then), Ok(now)) => l.relative(then, now),
        _ => String::new(),
    }
}

/// Which relative time the latest reply of `m` reads as at `now`: its text
/// changes only when this does. `None` without a readable latest reply.
pub fn latest_step(m: &Message, now: i64) -> Option<(&'static str, i64)> {
    let then = m.latest_reply.as_ref().and_then(secs)?;
    match (Timestamp::from_second(then), Timestamp::from_second(now)) {
        (Ok(then), Ok(now)) => Some(Localizer::relative_step(then, now)),
        _ => None,
    }
}

/// The Unix second at which the relative time of the latest reply of `m`
/// next reads differently (the next minute, hour or day step after `now`).
/// `None` without a readable latest reply.
pub fn next_latest_change(m: &Message, now: i64) -> Option<i64> {
    let then = m.latest_reply.as_ref().and_then(secs)?;
    let elapsed = now.saturating_sub(then).max(0);
    let step = match elapsed {
        ..60 => 60,
        60..3600 => 3600.min((elapsed / 60 + 1) * 60),
        3600..86400 => 86400.min((elapsed / 3600 + 1) * 3600),
        _ => (elapsed / 86400 + 1) * 86400,
    };
    Some(then.saturating_add(step))
}

/// Whether `m` shows a summary row: a thread root with replies.
pub fn has_summary(m: &Message) -> bool {
    m.thread_root.is_none() && m.reply_count > 0
}

/// Summary of the thread rooted at `m`, if it has replies. `authors` are the
/// reply authors of `m.reply_users` in order.
pub fn summary_for(
    m: &Message,
    authors: Vec<SummaryAuthor>,
    now: i64,
    l: &Localizer,
) -> Option<ThreadSummary> {
    if !has_summary(m) {
        return None;
    }
    let label = t!(l, "thread-replies", count = m.reply_count)
        .into_owned()
        .into();
    let latest = m
        .latest_reply
        .as_ref()
        .and_then(secs)
        .map(|t| relative_time(t, now, l))
        .unwrap_or_default()
        .into();
    Some(ThreadSummary {
        label,
        authors: authors.into_iter().take(MAX_AUTHORS).collect(),
        latest,
    })
}

/// The reply authors [`summary_for`] lists for `m`, each with its name (the
/// member's, shared, or the placeholder) and its picture at the stack's size.
pub fn authors_of<'a>(
    m: &Message,
    member: impl Fn(&UserId) -> Option<&'a Member>,
    l: &Localizer,
) -> Vec<SummaryAuthor> {
    m.reply_users
        .iter()
        .take(MAX_AUTHORS)
        .map(|u| {
            let member = member(u);
            let name = crate::message_row::author_name(member, l);
            SummaryAuthor {
                initials: crate::badge::initials_shared(&name),
                name,
                image: stack_image(member).cloned(),
            }
        })
        .collect()
}

fn stack_image(member: Option<&Member>) -> Option<&ImageRef> {
    member.and_then(|m| m.avatar_for(themes::metrics::LAYOUT_AVATAR_THREAD.as_f32()))
}

/// What a thread root's summary row draws.
#[derive(Debug)]
pub struct SummaryRow {
    pub summary: ThreadSummary,
    /// `"Last reply 5 minutes ago"`; empty when the latest reply is unknown.
    pub last_reply: SharedString,
}

/// A kept row and what it was built from.
struct Kept {
    reply_count: u32,
    latest_reply: Option<MessageTs>,
    reply_users: Arc<[UserId]>,
    /// [`latest_step`] the relative time was worded for.
    step: Option<(&'static str, i64)>,
    /// The best name of each listed author's member (`None`: unresolved).
    names: Vec<Option<Arc<str>>>,
    row: Rc<SummaryRow>,
}

impl Kept {
    fn is_of<'a>(
        &self,
        m: &Message,
        member: &impl Fn(&UserId) -> Option<&'a Member>,
        now: i64,
    ) -> bool {
        let authors = &self.row.summary.authors;
        self.reply_count == m.reply_count
            && self.latest_reply == m.latest_reply
            && (Arc::ptr_eq(&self.reply_users, &m.reply_users) || self.reply_users == m.reply_users)
            && self.step == latest_step(m, now)
            && m.reply_users
                .iter()
                .take(MAX_AUTHORS)
                .zip(self.names.iter().zip(authors))
                .all(|(u, (name, author))| {
                    let member = member(u);
                    *name == member.and_then(crate::sidebar::best_name)
                        && author.image.as_ref() == stack_image(member)
                })
    }
}

/// Summary rows of the thread roots that were drawn, kept so a redraw builds
/// no strings: a row is built again when its replies, its authors' names or
/// pictures, the locale or the wording of its relative time change. Bounded:
/// the least recently drawn row is dropped at [`SummaryCache::CAPACITY`].
pub struct SummaryCache {
    locale: Option<LanguageIdentifier>,
    rows: LruCache<MessageId, Kept>,
}

impl Default for SummaryCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SummaryCache {
    pub const CAPACITY: usize = 256;

    pub fn new() -> Self {
        Self {
            locale: None,
            rows: LruCache::new(NonZeroUsize::new(Self::CAPACITY).expect("non-zero")),
        }
    }

    /// The summary row of `m` as seen at `now` (Unix seconds), kept or built.
    pub fn get_or_build<'a>(
        &mut self,
        m: &Message,
        member: impl Fn(&UserId) -> Option<&'a Member>,
        now: i64,
        l: &Localizer,
    ) -> Option<Rc<SummaryRow>> {
        if !has_summary(m) {
            return None;
        }
        if self.locale.as_ref() != Some(l.locale()) {
            self.rows.clear();
            self.locale = Some(l.locale().clone());
        }
        if let Some(kept) = self.rows.get(&m.id)
            && kept.is_of(m, &member, now)
        {
            return Some(kept.row.clone());
        }
        let names = m
            .reply_users
            .iter()
            .take(MAX_AUTHORS)
            .map(|u| member(u).and_then(crate::sidebar::best_name))
            .collect();
        let summary = summary_for(m, authors_of(m, &member, l), now, l)?;
        let last_reply = if summary.latest.is_empty() {
            SharedString::default()
        } else {
            t!(
                l,
                "thread-summary-last-reply",
                time = summary.latest.as_ref()
            )
            .into_owned()
            .into()
        };
        let row = Rc::new(SummaryRow {
            summary,
            last_reply,
        });
        self.rows.put(
            m.id.clone(),
            Kept {
                reply_count: m.reply_count,
                latest_reply: m.latest_reply.clone(),
                reply_users: m.reply_users.clone(),
                step: latest_step(m, now),
                names,
                row: row.clone(),
            },
        );
        Some(row)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use domain::test_support::{member, mid, msg, uid};

    use super::*;

    fn en() -> Localizer {
        let pref = i18n::LocalePref::Code("en".parse().unwrap());
        Localizer::new(
            i18n::chain(&pref, &[], i18n::LocaleSet::embedded()),
            &[crate::catalog()],
        )
        .unwrap()
    }

    const T0: i64 = 1_700_000_000;

    fn root() -> Message {
        let mut m = msg("C1", &format!("{T0}.000001"), "root");
        m.reply_count = 2;
        m.latest_reply = Some(MessageTs(Arc::from(format!("{}.000001", T0 + 60))));
        m.reply_users = Arc::from([uid("u2"), uid("u3")]);
        m
    }

    fn people() -> Vec<Member> {
        vec![member("u2", "Bob Stone"), member("u3", "Cy")]
    }

    fn row(
        cache: &mut SummaryCache,
        m: &Message,
        people: &[Member],
        now: i64,
        l: &Localizer,
    ) -> Rc<SummaryRow> {
        cache
            .get_or_build(m, |u| people.iter().find(|p| &p.id == u), now, l)
            .expect("summary")
    }

    #[test]
    fn a_redraw_reuses_the_row_and_matches_the_uncached_summary() {
        let (l, m, people) = (en(), root(), people());
        let mut cache = SummaryCache::new();
        let first = row(&mut cache, &m, &people, T0 + 90, &l);
        let again = row(&mut cache, &m, &people, T0 + 100, &l);
        assert!(Rc::ptr_eq(&first, &again), "nothing changed: the same row");
        let authors = authors_of(&m, |u| people.iter().find(|p| &p.id == u), &l);
        assert_eq!(
            Some(&first.summary),
            summary_for(&m, authors, T0 + 90, &l).as_ref()
        );
        assert_eq!(first.summary.authors[0].initials, "BS");
        assert_eq!(first.last_reply, "Last reply just now");
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn the_next_change_is_the_next_step_of_the_latest_reply() {
        let m = root();
        let then = T0 + 60;
        for (now, step) in [
            (then, 60),
            (then + 59, 60),
            (then + 60, 120),
            (then + 3599, 3600),
            (then + 3600, 7200),
            (then + 86399, 86400),
            (then + 86400, 2 * 86400),
        ] {
            let at = next_latest_change(&m, now).expect("readable");
            assert_eq!(at - then, step, "now = then + {}", now - then);
            let l = en();
            assert_ne!(
                relative_time(then, at - 1, &l),
                relative_time(then, at, &l),
                "the words change at the deadline"
            );
        }
    }

    #[test]
    fn the_relative_time_follows_the_clock() {
        let (l, m, people) = (en(), root(), people());
        let mut cache = SummaryCache::new();
        let now = |after: i64| T0 + 60 + after;
        assert_eq!(
            row(&mut cache, &m, &people, now(59), &l).last_reply,
            "Last reply just now"
        );
        let texts: Vec<_> = [60, 119, 120, 3599, 3600, 2 * 86400]
            .map(|after| {
                row(&mut cache, &m, &people, now(after), &l)
                    .summary
                    .latest
                    .to_string()
            })
            .into_iter()
            .collect();
        let fresh: Vec<_> = [60, 119, 120, 3599, 3600, 2 * 86400]
            .map(|after| relative_time(T0 + 60, now(after), &l))
            .into_iter()
            .collect();
        assert_eq!(texts, fresh);
        assert_ne!(texts[1], texts[2], "a minute passed: the text moved on");
    }

    #[test]
    fn a_row_is_built_again_when_its_thread_or_its_authors_change() {
        let (l, mut m, mut people) = (en(), root(), people());
        let mut cache = SummaryCache::new();
        let first = row(&mut cache, &m, &people, T0 + 90, &l);
        m.reply_count = 3;
        let more = row(&mut cache, &m, &people, T0 + 90, &l);
        assert_eq!(more.summary.label, "3 replies");
        people[0] = member("u2", "Robert Stone");
        let renamed = row(&mut cache, &m, &people, T0 + 90, &l);
        assert_eq!(renamed.summary.authors[0].name, "Robert Stone");
        assert_eq!(renamed.summary.authors[0].initials, "RS");
        people.remove(1);
        let gone = row(&mut cache, &m, &people, T0 + 90, &l);
        assert_ne!(gone.summary.authors[1].name, first.summary.authors[1].name);
        m.reply_users = Arc::from([uid("u3")]);
        people.push(member("u3", "Cy"));
        let fewer = row(&mut cache, &m, &people, T0 + 90, &l);
        assert_eq!(fewer.summary.authors.len(), 1);
        assert_eq!(cache.len(), 1, "one row per message");
    }

    #[test]
    fn the_cache_is_bounded_and_skips_messages_without_a_summary() {
        let (l, people) = (en(), people());
        let mut cache = SummaryCache::new();
        let plain = msg("C1", "1.000001", "no replies");
        assert!(cache.get_or_build(&plain, |_| None, T0, &l).is_none());
        assert!(cache.is_empty());
        for i in 0..SummaryCache::CAPACITY + 50 {
            let mut m = root();
            m.id = mid("C1", &format!("{}.000001", T0 + i as i64));
            row(&mut cache, &m, &people, T0 + 90, &l);
        }
        assert_eq!(cache.len(), SummaryCache::CAPACITY);
    }
}
