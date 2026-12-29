//! Storage layer: the [`Storage`] trait, the SQLite implementation and the
//! write path of spec section 5.4.
//!
//! # Using it from async code
//!
//! Every method is blocking (SQLite). Call them through [`blocking`], which
//! runs the closure on Tokio's blocking pool:
//!
//! ```ignore
//! let m = store::blocking(&storage, move |s| s.post_message(&ws, &user, &conv, post)).await?;
//! publish(m.events);          // committed events, in seq order
//! ```
//!
//! # Write path
//!
//! Each mutation is one SQLite transaction on the single writer connection
//! (the lock that makes `seq`, commit and delivery order agree). It assigns
//! `ts = max(now, conversation.last_ts + 1)`, writes rows, appends event rows
//! with the next per-workspace `seq` and commits. It returns [`Committed`]
//! with those events so the caller can publish them to the bus. Build the wire
//! frames at delivery time with [`Storage::frames`]; the event rows hold ids
//! only.
//!
//! # Reading and resuming
//!
//! * `bootstrap` reads rows and `seq` from one snapshot.
//! * For a socket: `resume_decision` (epoch and trimmed log), then loop
//!   `events_after` + `frames` until `has_more` is false, advancing the
//!   cursor with `EventPage::last_seq`, then switch to live events with
//!   `seq > last_seq`.
//! * Live fan-out: for each committed [`EventRow`] and each connected user the
//!   server decides visibility from its registry (audience), then `frames`.
//!
//! Errors are [`StoreError`]; `code()` gives the protocol error code and
//! `body()` the error body.

// Pieces that live below the store, reachable under the paths the store used
// before they moved.
use server_base::{archive, auth, blob, lang};
use server_extract as extract;

pub mod crypt;
pub mod policy;
pub mod workflows;

mod access_logs;
mod account_controls;
mod account_records;
mod actions;
mod activity;
mod admin;
mod analytics;
pub mod app_blocks;
mod app_events;
pub mod app_grants;
mod auth_state;
mod automation;
mod blob_gc;
mod bookmark_folders;
mod call_guests;
mod call_notes;
mod calls;
mod checkpoint;
mod clips;
mod clock;
mod content;
mod convs;
mod creds;
mod cursor;
pub mod db;
mod dnd;
mod doc_notify;
mod document_merge;
pub mod documents;
mod drafts;
pub mod email_posting;
mod error;
mod export_schedules;
mod extras;
mod file_text;
mod files;
mod flows;
mod frames;
mod fts;
mod identity;
mod integration_requests;
mod integrations;
mod invite_requests;
mod jobs;
mod kept;
mod languages;
pub mod lists;
mod mentions;
mod migrate;
mod notify;
mod notify_settings;
mod ops;
mod passkeys;
mod people;
pub(crate) mod pg;
mod polls;
mod previews;
mod public_links;
mod push;
mod reactions;
mod refused;
mod retention_records;
mod sealed;
mod search;
mod seed;
mod share;
mod sidebar;
mod sign_in_records;
mod sqlite;
mod templates;
mod threads;
mod types;
mod user_prefs;
mod webinars;
mod ws_delete;

use std::sync::Arc;

use parla_server_ext::{ActionCursor, ActionPage, ActionRecord, NewAction};

use protocol::{
    AroundPage, Bootstrap, Conversation, ConversationPrefs, CountsEntry, CreateConversation,
    DurableEvent, EditMessage, Group, HistoryPage, HistoryQuery, Id, Member, Message, Micros, Page,
    PostMessage, ThreadInboxItem, ThreadQuery, WorkspaceInfo,
};

pub use account_controls::AccessState;
pub use account_records::AccountCaller;
pub use actions::{RecordSource, action_error, export_action, only_ids, with_source};
pub use activity::KIND_SAVED_DUE;
pub use admin::{
    EmailChange, LEVELS, MemberChange, MemberFilter, PERMISSIONS, ROLES, compute_policies,
    narrow_token_policies,
};
pub use app_events::{AppCard, MAX_APP_LINKS, event_scope, valid_domain};
pub use automation::{
    Attempt, BUILTINS, BotRow, CommandRow, DISABLE_AFTER, Invocation, KIND_SUB_DELIVERY, MAX_QUEUE,
    Narrowed, PendingDelivery, PostGate, Responded, ResponseTarget, SUB_EVENTS, SubRow,
};
pub use blob_gc::KIND_BLOB_GC;
pub use clock::{Clock, ManualClock, SystemClock, new_id, prefix};
pub use content::normalize as normalize_content;
pub use content::plain_text;
pub use convs::is_admin;
pub use convs::{AdminChannelQuery, BrowseOptions};
pub use creds::{
    NewPat, PAT_LAST_USED_GRAIN, PatInfo, PatRow, WebhookOpts, WebhookRow, WebhookTarget,
};
pub use document_merge::valid_id as valid_block_id;
pub use documents::index as index_document;
pub use documents::{Created, DocRow, MAX_DOC_BYTES, OpsOutcome, Saved, ShareRow};
pub use email_posting::{EmailAddressRow, EmailTarget};
pub use error::{Result, StoreError};
pub use file_text::{
    BACKFILL_BATCH, KIND as KIND_FILE_TEXT, PreviewRow, PreviewTarget, TextOutcome, TextStart,
    TextTarget,
};
pub use files::{
    FileBlob, FileConfig, FileStore, FileUsage, NewUpload, ThumbRow, UploadClaim, UploadMeta,
    files_of,
};
pub use identity::*;
pub use lists::KIND_LIST_DUE;
pub use lists::{due_on_import as lists_due_on_import, index_list, index_row as index_list_row};
pub use mentions::rebuild_imported;
pub use migrate::{BINARY_LEVEL, latest_version, pending_versions};
pub use people::{EmailAccess, PeopleFilter};
pub use people::{defined_fields, set_field_value};
pub use pg::doctor as pg_doctor;
pub use pg::off_runtime as pg_off_runtime;
pub use pg::{PostgresConfig, StorageBackend, StorageConfig, latest_pg_version};
pub use push::{
    ACTIVE_GRAIN_US, HOLD_LIMIT_US, IDLE_AWAY_US, KIND_IDLE_AWAY, KIND_PUSH, PushGate, PushPlan,
    bump_hold_epoch, hold_epoch,
};
pub use refused::{
    AdminRequest, AskedConversation, AskedSettings, RefusedCaller, Thing, digest as refused_digest,
};
pub use search::{SearchStore, search_of};
pub use seed::seed_demo;
pub use sign_in_records::{
    exchange_failed, first_factor_passed, known, sign_in_completed, sign_in_failed,
};
pub use sqlite::{SqlStorage, SqliteStorage, statements_on_this_thread};
pub use types::*;
pub use user_prefs::MAX_BYTES as MAX_PREFS_BYTES;
pub use user_prefs::validate_document as validate_prefs_document;
pub use ws_delete::{
    Deleted, GRACE_US, KIND_PURGE, PURGE_WORKSPACE_BATCH, PurgeProgress, WORKSPACE_TABLES,
};

pub use admin::KIND_GUEST_EXPIRE;
pub use auth_state::{ThrottleHold, ThrottleLimits};
pub use call_guests::{
    CreatedLink, GuestJoin, GuestLinks, GuestName, GuestNotice, GuestPolicy, GuestRow, KIND_WAIT,
    LINK_MAX_USES, LINK_TTL_US, LOCKOUT_US, LinkOptions, MAX_GUESTS_PER_CALL, MAX_LINKS_PER_CALL,
    MAX_NAME_CHARS, WAIT_US,
};
pub use calls::{
    CallJoin, FLAG_MIN_US, IDLE_US, KIND_IDLE, KIND_RING, MAX_REACTION_CHARS, RING_US,
};
pub use clips::check_snippet;
pub use convs::sql;
pub use dnd::{DndState, compute_dnd, valid_tz, validate_schedule};
pub use drafts::{DraftOutcome, MAX_DRAFTS};
pub use export_schedules::{Fired, KIND_EXPORT_SCHEDULE};
pub use flows::{
    Answer, BUTTON_TIMEOUT_US, ButtonClick, Claim, FormOutcome, KIND_RUN as KIND_WF_RUN,
    KIND_SCHEDULE as KIND_WF_SCHEDULE, OpenedForm, OptionsTarget, RunCtx, STEP_TIMEOUT_US,
    Target as WfTarget, WaitOnPost, WorkflowRow,
};
pub use integrations::{ClientRow, Installed, valid_redirect as valid_integration_redirect};
pub use jobs::enqueue as enqueue_job_in;
pub use jobs::{
    Delivery, Job, JobFailure, KIND_REMINDER, KIND_SCHEDULED, KindFilter, LEASE_US, MAX_ATTEMPTS,
    PURGE_BATCH, next_occurrence,
};
pub use lists::{
    CSV_MAX_BYTES, CSV_SYNC_BYTES, ColsSaved, KIND_LIST_IMPORT, RowSaved, csv_file_name, csv_parse,
};
pub use notify::{Digest, DigestLine, EMAIL_SCAN_CAP, KEYWORD_SCAN_CAP, KIND_EMAIL};
pub use passkeys::{MAX_PASSKEYS, PasskeyRow};
pub use people::ExpiredStatus;
pub use polls::{KIND_POLL_CLOSE, NewPoll};
pub use previews::{PreviewImage, PreviewPlan, StoredCard, links_of};
pub use webinars::{
    AudienceNotice, CallPeople, DEFAULT_LINK_USES, GuestHand, HARD_ATTENDEES, MAX_HOSTS,
    MAX_PANELISTS, MAX_QUESTION_CHARS, MAX_QUESTIONS, QuestionNotice, RoleChange, StoredQuestion,
    WebinarLimits, question_text,
};

/// Operations of the server on one organisation's database. Methods are
/// blocking; see the module documentation. `ws` is a workspace id and `user`
/// or `actor` the caller's user id (authenticated by the layer above).
pub trait Storage: Send + Sync + 'static {
    /// The concrete storage, for the per-area operations of `convs` and `people`.
    fn as_any(&self) -> &dyn std::any::Any;

    // ---- organisation ----
    /// Creates the organisation row and its log epoch. `conflict` if it exists.
    fn create_org(&self, name: &str) -> Result<OrgInfo>;
    fn get_org(&self) -> Result<OrgInfo>;
    /// The current log epoch (`e_...`).
    fn epoch(&self) -> Result<String>;
    /// Starts a new epoch (after restore or import); every client then resets.
    fn rotate_epoch(&self) -> Result<String>;

    // ---- workspaces, users, memberships ----
    fn create_workspace(&self, name: &str) -> Result<WorkspaceInfo>;
    fn list_workspaces(&self) -> Result<Vec<WorkspaceInfo>>;
    fn create_user(&self, new: NewUser) -> Result<User>;
    fn get_user(&self, id: &str) -> Result<User>;
    fn list_users(&self) -> Result<Vec<User>>;
    /// Adds (or changes the role of) a workspace member; event `member_updated`.
    fn add_workspace_member(&self, ws: &str, user: &str, role: &str) -> Result<Committed<Member>>;
    /// The user's role in the workspace, or `None` when not a member.
    fn workspace_role(&self, ws: &str, user: &str) -> Result<Option<String>>;
    fn list_members(&self, ws: &str) -> Result<Vec<Member>>;
    fn create_group(&self, ws: &str, name: &str, position: i64) -> Result<Committed<Group>>;
    fn list_groups(&self, ws: &str) -> Result<Vec<Group>>;

    // ---- conversations ----
    /// Channels and private channels. Direct and group conversations use `open_direct`.
    fn create_conversation(
        &self,
        ws: &str,
        actor: &str,
        req: CreateConversation,
    ) -> Result<Committed<Conversation>>;
    /// Opens or returns the direct (two people) or group conversation of `user_ids` plus the actor.
    fn open_direct(
        &self,
        ws: &str,
        actor: &str,
        user_ids: &[Id],
    ) -> Result<Committed<Conversation>>;
    /// Conversations the user is in (open directs included), oldest first.
    fn list_conversations(&self, ws: &str, user: &str) -> Result<Vec<Conversation>>;
    /// Public channels the user has not joined.
    fn list_joinable(&self, ws: &str, user: &str) -> Result<Vec<Conversation>>;
    fn get_conversation(&self, ws: &str, user: &str, conv: &str) -> Result<Conversation>;
    /// Joins a public channel; joining twice is a no-op without events.
    fn join_conversation(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
    ) -> Result<Committed<Conversation>>;
    fn leave_conversation(&self, ws: &str, user: &str, conv: &str) -> Result<Committed<()>>;
    fn add_members(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        user_ids: &[Id],
    ) -> Result<Committed<Conversation>>;
    /// Removes `target`: the conversation's creator or a workspace owner or admin may.
    fn remove_member(
        &self,
        ws: &str,
        actor: &str,
        conv: &str,
        target: &str,
    ) -> Result<Committed<()>>;
    fn conversation_members(&self, ws: &str, user: &str, conv: &str) -> Result<Vec<Id>>;

    // ---- messages ----
    /// Idempotent on `client_msg_id` per user: the same body returns the
    /// original (`replayed`), a different body is `idempotency_mismatch`.
    fn post_message(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        post: PostMessage,
    ) -> Result<Committed<Message>> {
        self.post_message_as(ws, user, conv, post, &Perms::default())
    }
    /// [`post_message`](Self::post_message) with the author's policies:
    /// `can_broadcast` for `@here`, `@channel` and `@everyone`, and the
    /// presence `@here` is resolved against.
    fn post_message_as(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        post: PostMessage,
        perms: &Perms,
    ) -> Result<Committed<Message>>;
    fn get_message(&self, ws: &str, user: &str, conv: &str, ts: Micros) -> Result<Message>;
    fn edit_message(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
        edit: EditMessage,
        perms: &Perms,
    ) -> Result<Committed<Message>>;
    fn delete_message(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
        perms: &Perms,
    ) -> Result<Committed<()>>;
    /// Newest first, strictly between `after` and `before`; thread replies are
    /// left out unless broadcast. `q.around` is ignored; use `history_around`.
    fn history(&self, ws: &str, user: &str, conv: &str, q: &HistoryQuery) -> Result<HistoryPage>;
    fn history_around(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        around: Micros,
        limit: Option<u32>,
    ) -> Result<AroundPage>;

    /// Current members of a conversation, with no viewer check: for fan-out.
    fn conversation_audience(&self, conv: &str) -> Result<Vec<Id>>;
    /// Replies of a thread, oldest first; the root leads when `q.after` is absent.
    fn thread_replies(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        root: Micros,
        q: &ThreadQuery,
    ) -> Result<HistoryPage>;

    // ---- read state ----
    /// Moves the marker (backwards too); event `read_marker` to the user.
    fn set_read_marker(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
    ) -> Result<Committed<ReadState>>;
    fn get_read_marker(&self, ws: &str, user: &str, conv: &str) -> Result<ReadState>;

    /// `GET /counts`: the read state of every conversation the user is in.
    fn counts(&self, ws: &str, user: &str) -> Result<Vec<CountsEntry>>;

    // ---- reactions ----
    /// Idempotent: no event when the user already reacted. `emoji` is
    /// `:name:` or a Unicode sequence; `too_large` past the per-message limit.
    fn add_reaction(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
        emoji: &str,
    ) -> Result<Committed<()>>;
    /// Idempotent: no event when the user had not reacted.
    fn remove_reaction(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        ts: Micros,
        emoji: &str,
    ) -> Result<Committed<()>>;

    // ---- thread followers, thread read state, inbox ----
    fn follow_thread(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        root: Micros,
    ) -> Result<Committed<()>>;
    fn unfollow_thread(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        root: Micros,
    ) -> Result<Committed<()>>;
    /// Moves the user's marker in one thread (backwards too).
    fn set_thread_read(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        root: Micros,
        ts: Micros,
    ) -> Result<Committed<()>>;
    /// Followed threads with replies, newest activity first.
    fn thread_inbox(
        &self,
        ws: &str,
        user: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Page<ThreadInboxItem>>;

    // ---- notification preferences, general channel ----
    /// Sets the given fields of the user's own prefs; event `prefs_changed`
    /// to the user when something changed.
    fn set_prefs(
        &self,
        ws: &str,
        user: &str,
        conv: &str,
        prefs: ConversationPrefs,
    ) -> Result<Committed<Conversation>>;
    /// Marks a public channel as the workspace's general channel, the only
    /// place `@everyone` works (one per workspace).
    fn set_general_channel(&self, ws: &str, conv: &str) -> Result<Committed<()>>;

    // ---- bootstrap ----
    /// One snapshot: rows and `seq` agree. `capabilities`, `policies` and
    /// `prefs` are left at their defaults for the caller to fill.
    fn bootstrap(&self, ws: &str, user: &str) -> Result<Bootstrap>;

    // ---- event log ----
    /// Events with `seq > after` the user may see now (audience against
    /// current membership; the user's own events always), at most `limit`.
    fn events_after(&self, ws: &str, user: &str, after: u64, limit: usize) -> Result<EventPage>;
    /// Unfiltered rows (administration, tests).
    fn events_raw(&self, ws: &str, after: u64, limit: usize) -> Result<Vec<EventRow>>;
    /// Wire frames of event rows from the current rows, for one viewer. A
    /// message since deleted yields no frame. Order is preserved.
    fn frames(&self, ws: &str, viewer: &str, rows: &[EventRow]) -> Result<Vec<DurableEvent>>;
    /// The last allocated `seq` (0 for an empty log).
    fn log_head(&self, ws: &str) -> Result<u64>;
    /// The lowest `seq` still stored; `head + 1` when the log is empty.
    fn oldest_retained(&self, ws: &str) -> Result<u64>;
    /// Whether a client at `after` (and `epoch`, when it sent one) can resume.
    fn resume_decision(&self, ws: &str, after: u64, epoch: Option<&str>) -> Result<Resume>;
    fn trim_events(&self, ws: &str, policy: &TrimPolicy) -> Result<TrimStats>;
    /// Deletes idempotency keys created before `older_than` (microseconds); returns the count.
    fn trim_idempotency(&self, older_than: Micros) -> Result<u64>;

    // ---- action records ----
    /// Writes a record on its own (see [`Tx::record`] to write it with a change).
    ///
    /// No name prefix is checked here, unlike [`ActionLog::record`]: in-process
    /// code with the storage, such as a job source or a resolver, is trusted
    /// and can write any name, including the server's own. The source address
    /// follows this store's [`StoreLimits`].
    ///
    /// [`ActionLog::record`]: parla_server_ext::ActionLog::record
    fn record_action(&self, action: NewAction) -> Result<Committed<ActionRecord>>;
    /// Records after `after` (`None`: from the oldest kept), in commit order.
    fn read_actions(&self, after: Option<&ActionCursor>, limit: u32) -> Result<ActionPage>;
    /// Deletes records created before `older_than` (microseconds); returns the count.
    fn trim_actions(&self, older_than: Micros) -> Result<u64>;
}

/// Runs a blocking storage call on Tokio's blocking pool.
pub async fn blocking<S, T, F>(storage: &Arc<S>, f: F) -> T
where
    S: Storage + ?Sized,
    T: Send + 'static,
    F: FnOnce(&S) -> T + Send + 'static,
{
    let s = storage.clone();
    match tokio::task::spawn_blocking(move || f(&s)).await {
        Ok(v) => v,
        Err(e) => match e.try_into_panic() {
            Ok(p) => std::panic::resume_unwind(p),
            Err(e) => panic!("storage task cancelled: {e}"),
        },
    }
}
