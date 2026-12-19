//! Search types shared by every provider.

use std::sync::Arc;

use crate::files::{FileKind, FileRef};
use crate::ids::{ConversationId, MessageTs, UserId};
use crate::model::Message;

/// One page of a cursor-paginated provider answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// Opaque cursor for the next page; `None` when this was the last.
    pub next: Option<Arc<str>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Has {
    File,
    Link,
    Reaction,
    Pin,
}

/// The order of message hits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SearchSort {
    /// Best match first (the device's rank; the provider's own order).
    #[default]
    Relevant,
    Newest,
    Oldest,
}

impl SearchSort {
    pub const ALL: [SearchSort; 3] = [SearchSort::Relevant, SearchSort::Newest, SearchSort::Oldest];
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchQuery {
    /// Free text. A word starting with `-` (`-deploy`, `-"rolled back"`)
    /// excludes messages containing it; it stays inside `text` for the
    /// provider and the local index to read.
    pub text: Arc<str>,
    pub conversations: Vec<ConversationId>,
    pub authors: Vec<UserId>,
    /// Direct conversations with these people (`with:`).
    pub with: Vec<UserId>,
    /// Messages in a direct conversation with these people that they did
    /// not write (`to:`).
    pub to: Vec<UserId>,
    /// Thread roots with replies, and replies (`is:thread`).
    pub is_thread: bool,
    /// Local-only: messages by these authors are left out. Set by
    /// [`crate::local_query`] when lowering `to`; providers ignore it and
    /// [`crate::resolve_query`] never sets it.
    pub exclude_authors: Vec<UserId>,
    pub before: Option<jiff::civil::Date>,
    pub after: Option<jiff::civil::Date>,
    pub has: Vec<Has>,
    /// The order asked for. A provider applies it only when
    /// [`crate::Capabilities::search_sorts`] lists it; else the app sorts
    /// what it has loaded.
    pub sort: SearchSort,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitSource {
    Local,
    Remote,
}

#[derive(Clone, Debug)]
pub struct MessageHit {
    pub message: Message,
    pub snippet: Arc<str>,
    pub source: HitSource,
}

#[derive(Clone, Debug)]
pub struct FileHit {
    pub file: FileRef,
    pub conversation: Option<ConversationId>,
    pub author: Option<UserId>,
    pub ts: Option<MessageTs>,
    /// When the file was uploaded, when the provider says. The Files page
    /// shows it when there is no message `ts`.
    pub created: Option<jiff::Timestamp>,
}

/// What the workspace Files page asks for ([`crate::ChatProvider::list_files`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileListQuery {
    /// Only files of this kind; `None` is every type.
    pub kind: Option<FileKind>,
    /// Only files this person uploaded or created; `None` is anyone.
    pub author: Option<UserId>,
}

/// Messages around a target, ascending.
#[derive(Clone, Debug)]
pub struct AroundPage {
    pub messages: Vec<Message>,
    pub has_more_before: bool,
    pub has_more_after: bool,
}
