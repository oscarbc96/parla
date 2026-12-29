//! Back and forward through the conversations the user opened, across
//! workspaces, and what was opened lately (conversations, threads, files) for
//! the quick switcher's Recent group. Both live in memory for the session.

use std::collections::VecDeque;
use std::sync::Arc;

use components::SwitchTarget;
use components::media_viewer::Gallery;
use domain::{ConversationId, MessageId};
use settings::WorkspaceKey;

/// Most entries kept.
pub const CAPACITY: usize = 100;
/// Most things opened lately kept for the quick switcher (conversations,
/// threads and files together, across workspaces).
pub const RECENT: usize = 20;

/// Something opened lately, with what reopening it needs.
#[derive(Clone, Debug)]
pub enum Opened {
    Conversation(ConversationId),
    /// A thread shown in the thread panel, with the root's plain text when it
    /// was known.
    Thread {
        root: MessageId,
        snippet: Option<Arc<str>>,
    },
    /// A file shown in the media viewer, or the code viewer (`code`), as a
    /// gallery of that one file.
    File {
        gallery: Gallery,
        code: bool,
    },
    /// A screen, Settings page or other destination the switcher opened.
    Destination(SwitchTarget),
}

impl Opened {
    /// What the switcher calls it.
    pub fn target(&self) -> Option<SwitchTarget> {
        Some(match self {
            Opened::Conversation(c) => SwitchTarget::Conversation(c.clone()),
            Opened::Thread { root, .. } => SwitchTarget::Thread(root.clone()),
            Opened::File { gallery, .. } => SwitchTarget::File(gallery.current()?.file.id.clone()),
            Opened::Destination(target) => target.clone(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavEntry {
    pub workspace: WorkspaceKey,
    pub conversation: ConversationId,
    pub message: Option<MessageId>,
}

#[derive(Default)]
pub struct NavHistory {
    entries: Vec<NavEntry>,
    cursor: usize,
    recent: VecDeque<(WorkspaceKey, Opened)>,
}

impl NavHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records that `e` is now shown. Showing the current entry again only
    /// refreshes its jump target; anything else drops the forward entries.
    pub fn visit(&mut self, e: NavEntry) {
        self.note(&e);
        self.step_to(e);
    }

    /// Only the recent list of [`visit`](Self::visit): the window keeps what
    /// was opened lately, each pane its own back and forward.
    pub fn note(&mut self, e: &NavEntry) {
        self.push_recent(
            e.workspace.clone(),
            Opened::Conversation(e.conversation.clone()),
        );
    }

    /// Only the back and forward entries of [`visit`](Self::visit).
    pub fn step_to(&mut self, e: NavEntry) {
        if let Some(cur) = self.entries.get_mut(self.cursor)
            && cur.workspace == e.workspace
            && cur.conversation == e.conversation
        {
            if e.message.is_some() {
                cur.message = e.message;
            }
            return;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.cursor + 1);
        }
        self.entries.push(e);
        if self.entries.len() > CAPACITY {
            self.entries.remove(0);
        }
        self.cursor = self.entries.len() - 1;
    }

    pub fn current(&self) -> Option<&NavEntry> {
        self.entries.get(self.cursor)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether an earlier entry exists (the titlebar's back button state).
    pub fn can_back(&self) -> bool {
        self.cursor > 0
    }

    /// Whether back would land on an entry `valid` accepts: the same rule
    /// [`back`](Self::back) applies, so an enabled button always does something.
    pub fn can_back_to(&self, valid: impl Fn(&NavEntry) -> bool) -> bool {
        self.entries[..self.cursor.min(self.entries.len())]
            .iter()
            .any(valid)
    }

    /// Whether forward would land on an entry `valid` accepts.
    pub fn can_forward_to(&self, valid: impl Fn(&NavEntry) -> bool) -> bool {
        self.entries
            .get(self.cursor + 1..)
            .is_some_and(|e| e.iter().any(valid))
    }

    /// Whether a later entry exists.
    pub fn can_forward(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    /// Steps back to the nearest earlier entry `valid` accepts; the position
    /// stays when there is none.
    pub fn back(&mut self, valid: impl Fn(&NavEntry) -> bool) -> Option<NavEntry> {
        let at = (0..self.cursor).rev().find(|i| valid(&self.entries[*i]))?;
        self.cursor = at;
        Some(self.entries[at].clone())
    }

    /// Steps forward to the nearest later entry `valid` accepts.
    pub fn forward(&mut self, valid: impl Fn(&NavEntry) -> bool) -> Option<NavEntry> {
        let at = (self.cursor + 1..self.entries.len()).find(|i| valid(&self.entries[*i]))?;
        self.cursor = at;
        Some(self.entries[at].clone())
    }

    /// Notes that the thread under `root` was shown in the thread panel. A
    /// snippet the new open lacks keeps the one held.
    pub fn opened_thread(&mut self, ws: WorkspaceKey, root: MessageId, snippet: Option<Arc<str>>) {
        let held = self.recent.iter().find_map(|(w, o)| match o {
            Opened::Thread { root: r, snippet } if *w == ws && *r == root => snippet.clone(),
            _ => None,
        });
        let snippet = snippet.or(held);
        self.push_recent(ws, Opened::Thread { root, snippet });
    }

    /// Notes that the current file of `gallery` was shown in a viewer (the
    /// code viewer when `code`). Only that file is kept.
    pub fn opened_file(&mut self, ws: WorkspaceKey, gallery: Gallery, code: bool) {
        let Some(item) = gallery.current().cloned() else {
            return;
        };
        let mut one = Gallery::new(vec![item], 0)
            .with_place(gallery.place.clone())
            .with_time(gallery.clock, gallery.tz.clone());
        one.first_line = gallery.first_line;
        one.excerpt = gallery.excerpt;
        self.push_recent(ws, Opened::File { gallery: one, code });
    }

    /// Notes that the switcher opened a destination (not a search).
    pub fn opened_destination(&mut self, ws: WorkspaceKey, target: SwitchTarget) {
        self.push_recent(ws, Opened::Destination(target));
    }

    fn push_recent(&mut self, ws: WorkspaceKey, opened: Opened) {
        let Some(target) = opened.target() else {
            return;
        };
        self.recent
            .retain(|(w, o)| !(*w == ws && o.target().as_ref() == Some(&target)));
        self.recent.push_front((ws, opened));
        self.recent.truncate(RECENT);
    }

    /// What was opened lately, newest first (at most [`RECENT`]).
    pub fn recent(&self) -> Vec<(WorkspaceKey, SwitchTarget)> {
        self.recent
            .iter()
            .filter_map(|(w, o)| Some((w.clone(), o.target()?)))
            .collect()
    }

    /// What was opened lately, newest first, with what reopening it needs.
    pub fn opened(&self) -> impl Iterator<Item = &(WorkspaceKey, Opened)> {
        self.recent.iter()
    }

    /// The thread or file `target` of `ws` opened lately.
    pub fn find(&self, ws: &WorkspaceKey, target: &SwitchTarget) -> Option<&Opened> {
        self.recent
            .iter()
            .find(|(w, o)| w == ws && o.target().as_ref() == Some(target))
            .map(|(_, o)| o)
    }
}
