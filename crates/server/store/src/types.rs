//! Plain types of the storage API.

use std::sync::Arc;

use serde_json::Value;

use super::clock::{Clock, SystemClock};
use protocol::{Id, Micros};

/// What a mutation returns: its result, and the events it appended to the
/// workspace log, in `seq` order, already committed. The caller publishes
/// them (spec 5.4 step 5).
#[derive(Clone, Debug)]
pub struct Committed<T> {
    pub value: T,
    pub events: Vec<EventRow>,
    /// True when an idempotent request matched an earlier one: `value` is the
    /// original result and `events` is empty.
    pub replayed: bool,
    /// A job was queued the write cannot wake the scheduler for: the commit
    /// path wakes the organisation that committed it. Discarded with a
    /// rollback, as the write itself is.
    pub job_armed: bool,
    /// People whose access the write ended because they are in no workspace
    /// any more, each with the ids of the devices and tokens it revoked: the
    /// commit path closes their sockets.
    pub ended_access: Vec<(String, Vec<String>)>,
    /// Webinars whose audience changed (attendees joined, left, raised or
    /// lowered a hand): the commit path schedules their `call_audience`.
    pub audience: Vec<String>,
    /// Action records written by the transaction: the commit path shows them
    /// to the observers.
    pub actions: Vec<parla_server_ext::ActionRecord>,
}

impl<T> Committed<T> {
    /// The same commit with another value.
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Committed<U> {
        Committed {
            value: f(self.value),
            events: self.events,
            replayed: self.replayed,
            job_armed: self.job_armed,
            ended_access: self.ended_access,
            audience: self.audience,
            actions: self.actions,
        }
    }

    /// Two commits reported as one, with the second one's value.
    pub fn and<U>(mut self, next: Committed<U>) -> Committed<U> {
        self.events.extend(next.events);
        self.ended_access.extend(next.ended_access);
        self.audience.extend(next.audience);
        self.actions.extend(next.actions);
        Committed {
            value: next.value,
            events: self.events,
            replayed: self.replayed && next.replayed,
            job_armed: self.job_armed || next.job_armed,
            ended_access: self.ended_access,
            audience: self.audience,
            actions: self.actions,
        }
    }
}

/// Who may receive an event (spec section 6, `events.audience`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    /// Current members of the event's conversation.
    Conversation,
    /// One user.
    User(Id),
    /// Every member of the workspace.
    Workspace,
}

impl Audience {
    pub(crate) fn to_db(&self) -> String {
        match self {
            Self::Conversation => "c".into(),
            Self::User(u) => format!("u:{u}"),
            Self::Workspace => "w".into(),
        }
    }
    pub(crate) fn from_db(s: &str) -> Self {
        match s {
            "w" => Self::Workspace,
            "c" => Self::Conversation,
            other => Self::User(other.strip_prefix("u:").unwrap_or(other).to_owned()),
        }
    }
}

/// One row of the `events` table. `payload` holds ids only, never content;
/// build the wire frame with [`Storage::frames`](super::Storage::frames).
#[derive(Clone, Debug, PartialEq)]
pub struct EventRow {
    pub workspace: Id,
    pub seq: u64,
    pub conversation: Option<Id>,
    pub audience: Audience,
    /// The protocol event type, for example `message_posted`.
    pub kind: String,
    pub payload: Value,
    pub created: Micros,
}

/// A page of the event log visible to one user.
#[derive(Clone, Debug)]
pub struct EventPage {
    /// Visible rows with `seq > after`, in order.
    pub events: Vec<EventRow>,
    /// The log position this page covers: the cursor for the next call. When
    /// `has_more` is false this is the head of the log at read time.
    pub last_seq: u64,
    pub has_more: bool,
}

/// Outcome of the resume check (P§10.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resume {
    Ok,
    /// Send `{"type":"reset","reason":...}`: `log_trimmed` or `epoch_changed`.
    Reset(String),
}

#[derive(Clone, Debug, Default)]
pub struct TrimPolicy {
    /// Keep at most this many of the newest events.
    pub max_events: Option<u64>,
    /// Drop events older than this many microseconds.
    pub max_age_us: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrimStats {
    pub removed: u64,
}

/// A user's read state in one conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadState {
    pub conversation: Id,
    pub ts: Micros,
    pub unread: bool,
    pub mentions: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SchemaInfo {
    pub version: u32,
    pub min_binary: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OrgInfo {
    pub id: Id,
    pub name: String,
    pub created: Micros,
    /// The log epoch (P§10.3).
    pub epoch: String,
}

#[derive(Clone, Debug, Default)]
pub struct NewUser {
    pub handle: String,
    pub email: Option<String>,
    pub display_name: String,
    pub real_name: Option<String>,
    pub is_bot: bool,
    /// `owner`, `admin`, `member` or `guest`; empty means `member`.
    pub org_role: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub id: Id,
    pub handle: String,
    pub email: Option<String>,
    pub display_name: String,
    pub real_name: Option<String>,
    pub title: Option<String>,
    pub pronouns: Option<String>,
    pub tz: Option<String>,
    pub locale: Option<String>,
    pub is_bot: bool,
    pub org_role: String,
    pub deactivated: bool,
    pub created: Micros,
}

/// Who has a live event socket right now. The store asks it to resolve
/// `@here` at commit time; the server backs it with the fan-out registry, and
/// tests with a fixed set.
pub trait LiveUsers: Send + Sync + 'static {
    fn is_live(&self, ws: &str, user: &str) -> bool;

    /// Whether `user` is live and also active: not idle and not away by
    /// hand. `@here` reaches these people. The default is [`is_live`](Self::is_live).
    fn is_active(&self, ws: &str, user: &str) -> bool {
        self.is_live(ws, user)
    }
}

/// A shared [`LiveUsers`].
#[derive(Clone)]
pub struct LiveRef(pub Arc<dyn LiveUsers>);

impl std::fmt::Debug for LiveRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveRef")
    }
}

/// What the caller allows the actor of a post, edit or delete (the policies
/// of P§7.2 already resolved for that user).
#[derive(Clone, Debug)]
pub struct Perms {
    /// `edit_window_s` in microseconds; `None` is no limit.
    pub edit_window_us: Option<u64>,
    /// Authors may delete their own messages.
    pub delete_own: bool,
    /// Authors may edit their own messages (`can.edit_own`).
    pub edit_own: bool,
    /// May edit other people's messages.
    pub can_edit_any: bool,
    /// `can.delete_any`.
    pub can_delete_any: bool,
    /// `can.use_broadcast`: may use `here`, `channel` and `everyone` mentions.
    pub can_broadcast: bool,
    /// Presence for `@here`; `None` means nobody is live.
    pub live: Option<LiveRef>,
}

impl Default for Perms {
    fn default() -> Self {
        Self {
            edit_window_us: None,
            delete_own: true,
            edit_own: true,
            can_edit_any: false,
            can_delete_any: false,
            can_broadcast: true,
            live: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct StoreLimits {
    /// Plain text of one message, bytes (`too_large` above).
    pub max_text_bytes: usize,
    pub history_default: u32,
    /// `limits.history_page`.
    pub history_max: u32,
    /// `limits.reactions_per_message`: distinct reactions on one message.
    pub reactions_per_message: u32,
    /// `actions.source_address`: whether action records keep it. The server
    /// sets it from its configuration only for the storage it opens itself;
    /// whoever opens storage for a resolver or `Server::storage` sets it here.
    pub record_source_address: bool,
    /// `actions.exports`: whether export requests, completions and links are
    /// recorded. Set like `record_source_address`.
    pub record_exports: bool,
}

impl Default for StoreLimits {
    fn default() -> Self {
        Self {
            record_source_address: true,
            record_exports: true,
            max_text_bytes: 65_536,
            history_default: 50,
            history_max: 200,
            reactions_per_message: 50,
        }
    }
}

#[derive(Clone)]
pub struct OpenOptions {
    /// Apply pending migrations at open (`serve --no-migrate` sets false).
    pub migrate: bool,
    pub clock: Arc<dyn Clock>,
    /// Size of the read pool.
    pub readers: usize,
    pub limits: StoreLimits,
    /// Count the statements the read connections run (see
    /// [`statements_on_this_thread`](super::statements_on_this_thread)); for tests.
    pub count_statements: bool,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            migrate: true,
            clock: Arc::new(SystemClock),
            readers: 4,
            limits: StoreLimits::default(),
            count_statements: false,
        }
    }
}

impl OpenOptions {
    pub fn with_statement_count(mut self) -> Self {
        self.count_statements = true;
        self
    }

    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }
}

/// Result of [`seed_demo`](super::seed_demo).
#[derive(Clone, Debug)]
pub struct Seed {
    pub org: OrgInfo,
    pub workspace: Id,
    pub users: Vec<User>,
    pub conversations: Vec<protocol::Conversation>,
}
