//! The context line above a thread reply that was also sent to the channel
//! ("Replied to a thread: <root snippet>"), kept between frames so a redraw
//! scans no window, parses no root and builds no string.

use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::Arc;

use domain::{ConversationId, Message, MessageId, MessageTs};
use gpui::SharedString;
use i18n::{LanguageIdentifier, Localizer};
use lru::LruCache;

/// The root of the thread a broadcast reply belongs to.
pub(crate) fn broadcast_root(conversation: &ConversationId, m: &Message) -> Option<MessageId> {
    if !m.broadcast {
        return None;
    }
    Some(MessageId {
        conversation: conversation.clone(),
        ts: m.thread_root.clone()?,
    })
}

/// The root a broadcast reply answers and the line that names it.
pub(crate) struct ContextLine {
    pub root: MessageId,
    pub label: SharedString,
}

/// What the line was built from: the root's text and edit stamp (compared by
/// identity, as the render cache does) or its absence from the loaded window.
struct Kept {
    /// The window revision the line was last checked against.
    rev: u64,
    root_text: Option<(Arc<str>, Option<MessageTs>)>,
    line: Rc<ContextLine>,
}

/// Context lines of the broadcast replies that were drawn. Bounded: the least
/// recently drawn line is dropped at [`BroadcastCache::CAPACITY`].
pub(crate) struct BroadcastCache {
    locale: Option<LanguageIdentifier>,
    rows: LruCache<MessageId, Kept>,
}

impl Default for BroadcastCache {
    fn default() -> Self {
        Self::new()
    }
}

impl BroadcastCache {
    pub const CAPACITY: usize = 128;

    pub fn new() -> Self {
        Self {
            locale: None,
            rows: LruCache::new(NonZeroUsize::new(Self::CAPACITY).expect("non-zero")),
        }
    }

    /// The context line of `m`, or `None` when it is no broadcast reply.
    /// `rev` is the window's revision: while it is unchanged nothing is
    /// looked up. After it moves, `window` is scanned once for the root and
    /// the snippet is parsed again only when the root's text or edit stamp
    /// changed (`snippet` builds it from the root).
    pub fn get_or_build<'a>(
        &mut self,
        conversation: &ConversationId,
        m: &Message,
        rev: u64,
        l: &Localizer,
        window: impl FnOnce() -> &'a [Message],
        snippet: impl FnOnce(&Message) -> String,
    ) -> Option<Rc<ContextLine>> {
        let root = broadcast_root(conversation, m)?;
        if self.locale.as_ref() != Some(l.locale()) {
            self.rows.clear();
            self.locale = Some(l.locale().clone());
        }
        if let Some(kept) = self.rows.get(&m.id)
            && kept.rev == rev
        {
            return Some(kept.line.clone());
        }
        let loaded = window().iter().find(|r| r.id == root);
        let root_text = loaded.map(|r| (r.text.clone(), r.edited.clone()));
        if let Some(kept) = self.rows.get_mut(&m.id)
            && kept.root_text.as_ref().map(|(t, e)| (Arc::as_ptr(t), e))
                == root_text.as_ref().map(|(t, e)| (Arc::as_ptr(t), e))
        {
            kept.rev = rev;
            return Some(kept.line.clone());
        }
        let label = match loaded.map(snippet).filter(|t| !t.is_empty()) {
            Some(snippet) => t!(l, "timeline-broadcast-context", snippet = snippet).into_owned(),
            None => t!(l, "timeline-broadcast-context-bare").into_owned(),
        };
        let line = Rc::new(ContextLine {
            root,
            label: label.into(),
        });
        self.rows.put(
            m.id.clone(),
            Kept {
                rev,
                root_text,
                line: line.clone(),
            },
        );
        Some(line)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use domain::test_support::{cid, msg, ts};

    use super::*;

    fn en() -> Localizer {
        let pref = i18n::LocalePref::Code("en".parse().unwrap());
        Localizer::new(
            i18n::chain(&pref, &[], i18n::LocaleSet::embedded()),
            &[crate::catalog()],
        )
        .unwrap()
    }

    fn reply() -> Message {
        let mut m = msg("C1", "1100.000001", "reply");
        m.thread_root = Some(ts("1000.000001"));
        m.broadcast = true;
        m
    }

    struct Probe {
        scans: Cell<u32>,
        parses: Cell<u32>,
    }

    impl Probe {
        fn new() -> Self {
            Self {
                scans: Cell::new(0),
                parses: Cell::new(0),
            }
        }

        fn get(
            &self,
            cache: &mut BroadcastCache,
            window: &[Message],
            rev: u64,
            l: &Localizer,
        ) -> Rc<ContextLine> {
            cache
                .get_or_build(
                    &cid("C1"),
                    &reply(),
                    rev,
                    l,
                    || {
                        self.scans.set(self.scans.get() + 1);
                        window
                    },
                    |r| {
                        self.parses.set(self.parses.get() + 1);
                        r.text.to_string()
                    },
                )
                .expect("broadcast")
        }
    }

    #[test]
    fn a_plain_message_has_no_line() {
        let mut cache = BroadcastCache::new();
        let m = msg("C1", "1100.000001", "plain");
        let line = cache.get_or_build(&cid("C1"), &m, 1, &en(), || &[], |_| String::new());
        assert!(line.is_none() && cache.is_empty());
    }

    #[test]
    fn a_redraw_scans_and_parses_nothing() {
        let (l, mut cache, p) = (en(), BroadcastCache::new(), Probe::new());
        let window = [msg("C1", "1000.000001", "the root")];
        let first = p.get(&mut cache, &window, 1, &l);
        assert_eq!(&*first.label, "Replied to a thread: the root");
        let again = p.get(&mut cache, &window, 1, &l);
        assert!(Rc::ptr_eq(&first, &again));
        assert_eq!((p.scans.get(), p.parses.get()), (1, 1));
    }

    #[test]
    fn a_new_revision_with_the_same_root_text_parses_nothing() {
        let (l, mut cache, p) = (en(), BroadcastCache::new(), Probe::new());
        let window = [msg("C1", "1000.000001", "the root")];
        let first = p.get(&mut cache, &window, 1, &l);
        let again = p.get(&mut cache, &window, 2, &l);
        assert!(Rc::ptr_eq(&first, &again));
        assert_eq!((p.scans.get(), p.parses.get()), (2, 1));
        p.get(&mut cache, &window, 2, &l);
        assert_eq!(p.scans.get(), 2, "the revision is kept");
    }

    #[test]
    fn an_edited_or_replaced_root_builds_the_line_again() {
        let (l, mut cache, p) = (en(), BroadcastCache::new(), Probe::new());
        let mut window = [msg("C1", "1000.000001", "the root")];
        p.get(&mut cache, &window, 1, &l);
        window[0].text = Arc::from("new text");
        let line = p.get(&mut cache, &window, 2, &l);
        assert_eq!(&*line.label, "Replied to a thread: new text");
        window[0].edited = Some(ts("1300.000001"));
        p.get(&mut cache, &window, 3, &l);
        assert_eq!(p.parses.get(), 3);
    }

    #[test]
    fn a_root_that_leaves_or_joins_the_window_changes_the_line() {
        let (l, mut cache, p) = (en(), BroadcastCache::new(), Probe::new());
        let bare = p.get(&mut cache, &[], 1, &l);
        assert_eq!(&*bare.label, "Replied to a thread");
        let window = [msg("C1", "1000.000001", "the root")];
        let line = p.get(&mut cache, &window, 2, &l);
        assert_eq!(&*line.label, "Replied to a thread: the root");
        assert_eq!(line.root.ts, ts("1000.000001"));
        let bare = p.get(&mut cache, &[], 3, &l);
        assert_eq!(&*bare.label, "Replied to a thread");
    }

    #[test]
    fn the_cache_is_bounded() {
        let (l, mut cache) = (en(), BroadcastCache::new());
        for i in 0..BroadcastCache::CAPACITY + 20 {
            let mut m = reply();
            m.id = domain::test_support::mid("C1", &format!("{}.000001", 2000 + i));
            cache.get_or_build(&cid("C1"), &m, 1, &l, || &[], |_| String::new());
        }
        assert_eq!(cache.len(), BroadcastCache::CAPACITY);
    }
}
