//! Pins, bookmarks, saved items and the thread inbox.

use std::sync::Arc;

use crate::ids::{ConversationId, MessageId, MessageTs};
use crate::rich::EmojiRef;

#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    pub message: MessageId,
    pub by: Option<crate::ids::UserId>,
    /// Unix seconds.
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BookmarkId(pub Arc<str>);

#[derive(Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub id: BookmarkId,
    pub conversation: ConversationId,
    pub title: Arc<str>,
    pub link: Arc<str>,
    pub emoji: Option<EmojiRef>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SavedItem {
    pub message: MessageId,
    /// Unix seconds.
    pub saved_at: i64,
    pub due: Option<i64>,
    pub done: bool,
    /// Moved out of the list into the archive.
    pub archived: bool,
}

/// Which tab of the Later view is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SavedFilter {
    /// Open and done, not archived: what the aggregate views count.
    #[default]
    Active,
    /// Not done and not archived.
    InProgress,
    /// Done and not archived.
    Completed,
    Archived,
}

impl SavedFilter {
    /// Whether `item` belongs under this tab.
    pub fn admits(&self, item: &SavedItem) -> bool {
        match self {
            Self::Active => !item.archived,
            Self::InProgress => !item.done && !item.archived,
            Self::Completed => item.done && !item.archived,
            Self::Archived => item.archived,
        }
    }
}

/// An edit to a saved item; `None` leaves a field as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedChange {
    pub done: Option<bool>,
    pub archived: Option<bool>,
    /// Unix seconds; `Some(None)` clears the due date.
    pub due: Option<Option<i64>>,
}

impl SavedChange {
    pub fn apply(&self, item: &mut SavedItem) {
        if let Some(d) = self.done {
            item.done = d;
        }
        if let Some(a) = self.archived {
            item.archived = a;
        }
        if let Some(due) = self.due {
            item.due = due;
        }
    }
}

/// One thread in the aggregate Threads view.
#[derive(Clone, Debug, PartialEq)]
pub struct InboxThread {
    pub root: MessageId,
    pub unread_replies: u32,
    pub mentions: u32,
    pub latest: MessageTs,
}
