//! Which reaction pills are moving: a new pill pops, a count crossfades, your
//! own toggle presses and an emptied pill narrows out (`docs/design/motion.md`).
//!
//! A view hands [`ReactionMotion::observe`] its messages when they change and
//! asks [`ReactionMotion::frame`] for a row's progress while it draws it. Only
//! a live change of a message the view already showed starts anything: what a
//! load brings (history, scrollback, the store, a refetch; the view tells by
//! [`domain::MessageWindow::loads`]) is only noted. Progress comes from the
//! start time, so a redraw or a row scrolled back into view never restarts it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use domain::{EmojiRef, ImageRef, Message, MessageId, Reaction};
use themes::metrics::{self, duration_fast};
use web_time::Instant;

/// Where one pill is in its animations, eased.
#[derive(Default)]
pub(crate) struct PillFrame {
    /// Pop of a new pill: 0 to 1, overshooting.
    pub pop: Option<f32>,
    /// The count before the change and the crossfade progress.
    pub count: Option<(u32, f32)>,
    /// Progress of your own toggle.
    pub toggle: Option<f32>,
}

/// A pill that reached 0 and is leaving.
pub(crate) struct GhostFrame {
    /// The place it had in the row.
    pub index: usize,
    pub reaction: Reaction,
    /// Image of a custom emoji; the view fills it in.
    pub image: Option<ImageRef>,
    /// 0 (whole) to 1 (gone).
    pub out: f32,
}

#[derive(Default)]
pub(crate) struct RowFrame {
    pub pills: Vec<(EmojiRef, PillFrame)>,
    pub ghosts: Vec<GhostFrame>,
}

impl RowFrame {
    /// Looks up the image of each leaving custom emoji by shortcode.
    pub fn resolve_images(&mut self, image: impl Fn(&str) -> Option<ImageRef>) {
        for g in &mut self.ghosts {
            if g.reaction.emoji.unicode.is_none() {
                g.image = image(&g.reaction.emoji.shortcode);
            }
        }
    }
}

struct Moving {
    emoji: EmojiRef,
    pop: Option<Instant>,
    count: Option<(u32, Instant)>,
    toggle: Option<Instant>,
    gone: Option<(usize, Reaction, Instant)>,
}

/// Linear progress since `start`, `None` once `duration` has passed.
fn running(start: Instant, now: Instant, duration: Duration) -> Option<f32> {
    let elapsed = now.saturating_duration_since(start);
    (elapsed < duration).then_some(elapsed.as_secs_f32() / duration.as_secs_f32())
}

fn pop_duration() -> Duration {
    crate::motion::pop().duration
}

impl Moving {
    fn new(emoji: EmojiRef) -> Self {
        Self {
            emoji,
            pop: None,
            count: None,
            toggle: None,
            gone: None,
        }
    }

    fn active(&self, now: Instant) -> bool {
        let live = |s: Instant, d| running(s, now, d).is_some();
        self.pop.is_some_and(|s| live(s, pop_duration()))
            || self.count.is_some_and(|(_, s)| live(s, duration_fast()))
            || self.toggle.is_some_and(|s| live(s, duration_fast()))
            || self
                .gone
                .as_ref()
                .is_some_and(|(_, _, s)| live(*s, duration_fast()))
    }
}

#[derive(Default)]
pub(crate) struct ReactionMotion {
    /// Last reactions seen of each shown message that had any.
    seen: HashMap<MessageId, Arc<[Reaction]>>,
    rows: HashMap<MessageId, Vec<Moving>>,
}

impl ReactionMotion {
    /// Notes the reactions of `messages`. `was_shown` says whether a message
    /// was already on the view before this change; `moved_ids` whether the
    /// set of messages changed, so the ones gone are dropped. With `still`
    /// (reduced or frozen motion, or a load) nothing starts.
    pub fn observe<'a>(
        &mut self,
        messages: impl Iterator<Item = &'a Message> + Clone,
        was_shown: impl Fn(&MessageId) -> bool,
        moved_ids: bool,
        now: Instant,
        still: bool,
    ) {
        self.rows.retain(|_, row| {
            row.retain(|m| m.active(now));
            !row.is_empty()
        });
        if moved_ids && (!self.seen.is_empty() || !self.rows.is_empty()) {
            let shown: HashSet<&MessageId> = messages.clone().map(|m| &m.id).collect();
            self.seen.retain(|id, _| shown.contains(id));
            self.rows.retain(|id, _| shown.contains(id));
        }
        for m in messages {
            let old = self.seen.get(&m.id);
            if old.is_some_and(|o| Arc::ptr_eq(o, &m.reactions))
                || (old.is_none() && m.reactions.is_empty())
            {
                continue;
            }
            let old = old.cloned();
            if !still && (old.is_some() || was_shown(&m.id)) {
                self.diff(&m.id, old.as_deref().unwrap_or_default(), &m.reactions, now);
            }
            if m.reactions.is_empty() {
                self.seen.remove(&m.id);
            } else {
                self.seen.insert(m.id.clone(), m.reactions.clone());
            }
        }
    }

    fn diff(&mut self, id: &MessageId, old: &[Reaction], new: &[Reaction], now: Instant) {
        for r in new {
            match old.iter().find(|o| o.emoji == r.emoji) {
                None => {
                    let m = self.moving(id, &r.emoji);
                    *m = Moving::new(r.emoji.clone());
                    m.pop = Some(now);
                }
                Some(o) => {
                    if o.count != r.count {
                        self.moving(id, &r.emoji).count = Some((o.count, now));
                    }
                    if o.me != r.me {
                        self.moving(id, &r.emoji).toggle = Some(now);
                    }
                }
            }
        }
        for (index, o) in old.iter().enumerate() {
            if !new.iter().any(|r| r.emoji == o.emoji) {
                let m = self.moving(id, &o.emoji);
                *m = Moving::new(o.emoji.clone());
                m.gone = Some((index, o.clone(), now));
            }
        }
    }

    fn moving(&mut self, id: &MessageId, emoji: &EmojiRef) -> &mut Moving {
        let row = self.rows.entry(id.clone()).or_default();
        let ix = match row.iter().position(|m| m.emoji == *emoji) {
            Some(ix) => ix,
            None => {
                row.push(Moving::new(emoji.clone()));
                row.len() - 1
            }
        };
        &mut row[ix]
    }

    /// The pills moving at `now`, as `(message, shortcode)`.
    pub fn animating(&self, now: Instant) -> Vec<(MessageId, String)> {
        self.rows
            .iter()
            .flat_map(|(id, row)| {
                row.iter()
                    .filter(|m| m.active(now))
                    .map(|m| (id.clone(), m.emoji.shortcode.to_string()))
            })
            .collect()
    }

    /// Where the pills of `id` are at `now`; `None` when none moves (or
    /// `still`), so the row draws as usual and asks for no frame.
    pub fn frame(&self, id: &MessageId, now: Instant, still: bool) -> Option<RowFrame> {
        let row = self.rows.get(id)?;
        if still || !row.iter().any(|m| m.active(now)) {
            return None;
        }
        let standard = |t| metrics::cubic_bezier(metrics::easing_standard(), t);
        let (pop, exit) = (crate::motion::pop(), crate::motion::exit());
        let mut frame = RowFrame::default();
        for m in row {
            if let Some((index, reaction, start)) = &m.gone {
                if let Some(t) = running(*start, now, exit.duration) {
                    frame.ghosts.push(GhostFrame {
                        index: *index,
                        reaction: reaction.clone(),
                        image: None,
                        out: (exit.easing)(t),
                    });
                }
                continue;
            }
            let pill = PillFrame {
                pop: m
                    .pop
                    .and_then(|s| running(s, now, pop.duration))
                    .map(|t| (pop.easing)(t)),
                count: m.count.and_then(|(from, s)| {
                    running(s, now, duration_fast()).map(|t| (from, standard(t)))
                }),
                toggle: m
                    .toggle
                    .and_then(|s| running(s, now, duration_fast()))
                    .map(standard),
            };
            frame.pills.push((m.emoji.clone(), pill));
        }
        frame.ghosts.sort_by_key(|g| g.index);
        Some(frame)
    }
}
