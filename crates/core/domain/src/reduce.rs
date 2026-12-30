//! Pure workspace reducer: no I/O, no GPUI. The `parla` binary executes the
//! returned effects.

use std::collections::HashMap;
use std::sync::Arc;
use web_time::Instant;

use crate::calls::{CallOutput, Load, Loaded, ProviderCall};
use crate::collections;
use crate::dnd_logic;
use crate::ids::{ClientMsgId, ConversationId, FileId, MessageId, MessageTs, UserId};
use crate::live_calls_logic;
use crate::live_calls_logic::RingEnd;
use crate::message_events;
use crate::model::{
    Bootstrap, DeliveryState, HistoryPage, Member, Message, PersistOp, ProviderError, ProviderEvent,
};
use crate::outbox::{OutboxItem, OutboxState};
use crate::outbox_logic::{self, OutboxOp};
use crate::people::{PresenceSetting, Status};
use crate::presence_logic;
use crate::profiles;
use crate::reactions::CustomEmoji;
use crate::reactions_logic;
use crate::reminder::ReminderId;
use crate::reminders_logic;
use crate::rich::EmojiRef;
use crate::schedule::{LocalSchedule, ScheduleId, ScheduledMessage};
use crate::scheduling;
use crate::state::{Connection, Session, WorkspaceState};
use crate::sync::{self, CatchUpResult};
use crate::sync_types::ConversationCounts;
use crate::threads;
use crate::unread;
use crate::window::MessageWindow;

#[derive(Clone, Debug)]
pub enum Input {
    Bootstrapped(Bootstrap),
    /// What the local store held at startup: painted before the first
    /// network answer. Never written back; the newest window of one
    /// conversation, ascending.
    CacheLoaded {
        conversations: Vec<crate::model::Conversation>,
        members: Vec<crate::model::Member>,
        conversation: Option<ConversationId>,
        messages: Vec<Message>,
    },
    Provider(ProviderEvent),
    HistoryLoaded {
        conversation: ConversationId,
        page: HistoryPage,
    },
    /// A provider page a host stores directly, outside the reducer (an agent
    /// read). `has_more_after`: it becomes the newest stored block with newer
    /// messages of unknown position above it (sent before the write); false:
    /// nothing is left open above the stored rows.
    PageStored {
        conversation: ConversationId,
        has_more_after: bool,
    },
    /// A page of history older than `before` (the row the window asks older
    /// pages below, `MessageWindow::older_anchor`, when it was asked for)
    /// landed. Never the newest page, so an empty one only says the history
    /// ends there. One that no longer joins that row (the window was replaced
    /// or trimmed meanwhile) is only stored, the timeline is told, and the page
    /// below the window's current oldest row is asked once.
    OlderLoaded {
        conversation: ConversationId,
        before: MessageTs,
        page: HistoryPage,
    },
    /// Load the page before the oldest held row of a conversation (load more).
    /// Does nothing without a window, without history before it, while an
    /// older page is already in flight or without a row to ask below;
    /// otherwise marks it loading and asks `Effect::FetchOlder`.
    LoadOlder {
        conversation: ConversationId,
    },
    /// Try the first page of a conversation again. Only after
    /// `HistoryFailed`, and not while that page is being fetched: asks
    /// `Effect::FetchHistory { before: None }` and clears the failed mark.
    RetryHistory {
        conversation: ConversationId,
    },
    /// The older page `Effect::FetchOlder` (or the older `FetchHistory`)
    /// asked for will not arrive (lost, failed, or answered by a gap fill):
    /// load more may ask again.
    OlderFailed {
        conversation: ConversationId,
    },
    /// The host shows this conversation in its main view: loads it, reads it
    /// and keeps its new-messages marker (`WorkspaceState::opened_marker`),
    /// taken afresh when the main view arrives from another conversation.
    Open(ConversationId),
    /// As `Open`, by the host itself and not the user: the conversation shown
    /// when the app last quit. It is no sign that the user still has it, so a
    /// check whether it is gone goes on (`Effect::ConfirmGone`).
    Reopen(ConversationId),
    /// As `Open` for a conversation that opens under something that covers it
    /// (a thread over a narrow split pane): nothing in it is read until the
    /// host reports it on screen.
    OpenCovered(ConversationId),
    /// As `Open` for a conversation shown beside the main view (a pop-out):
    /// keeps a marker of its own (`WorkspaceState::popout_marker`), the main
    /// view's stays.
    OpenUnfocused(ConversationId),
    /// As `OpenUnfocused`, by the host itself and not the user: a pop-out
    /// restored at launch. Like `Reopen`, it leaves a check whether the
    /// conversation is gone running.
    ReopenUnfocused(ConversationId),
    /// The user opened something of this conversation by hand (a thread
    /// pop-out): a check whether it is gone is withdrawn, nothing else.
    Keep(ConversationId),
    /// The pop-out showing this conversation closed: its marker goes and its
    /// window is no longer kept beyond the recent ones.
    CloseUnfocused(ConversationId),
    /// The panes of a split main window changed: the focus went into the one
    /// showing `entered` (`None` when it did not move or the pane shows no
    /// conversation), and the panes without the focus show `beside`, which
    /// replaces the previous ones. What a pane shows keeps its window and its
    /// new-messages marker until it is not listed any more. Unlike `Open` and
    /// `OpenUnfocused` this reads nothing: `Focus` does, from the timeline the
    /// user looks at.
    ShowInPanes {
        entered: Option<ConversationId>,
        beside: Vec<ConversationId>,
    },
    /// `JumpTo` for a message of the conversation the host just showed in its
    /// main view: keeps that conversation's new-messages marker first.
    OpenAt(MessageId),
    /// Fetches the newest page of a conversation whose window was painted from
    /// a cache, so edits, reactions and deletes that happened while the host
    /// was away land as after a reconnect (`Provider(Connected { reconnect })`
    /// does the same for the loaded conversations on screen, and for any
    /// other held one when it is opened).
    Refetch(ConversationId),
    /// The first history page of a conversation failed to load.
    HistoryFailed(ConversationId),
    /// The window of this conversation was just painted from the store by a
    /// host that reconciles it with the server (`CacheLoaded` alone leaves
    /// that to the host). The next newest page, whichever fetch asked for
    /// it, drops the rows it no longer has and marks a hole it leaves
    /// ([`MessageWindow::is_painted`]).
    KeptPainted(ConversationId),
    /// A conversation found by a search or browse, to show before the user
    /// joins it: held as a non-member when the list lacks it. Preview itself
    /// persists nothing; a later meta change (`apply_meta`) may store the
    /// held record, which is harmless (a non-member is never listed).
    Preview(crate::model::Conversation),
    /// A catch-up finished; never notifies.
    CaughtUp(CatchUpResult),
    /// A catch-up that was in flight across a reconnect: its messages count,
    /// but it says nothing of what was missed since.
    OutdatedCaughtUp(CatchUpResult),
    /// A catch-up job that started at `after` failed outright.
    CatchUpFailed {
        conversation: ConversationId,
        after: crate::ids::MessageTs,
    },
    /// A page requested by `Effect::FetchBetween` for a gap fill.
    GapPageLoaded {
        conversation: ConversationId,
        after: Option<MessageTs>,
        before: MessageTs,
        page: HistoryPage,
    },
    Send {
        conversation: ConversationId,
        text: Arc<str>,
        thread: Option<MessageTs>,
        id: ClientMsgId,
        /// The local timestamp of the optimistic row.
        now: MessageTs,
        /// Unix milliseconds of the same instant, for outbox ordering.
        now_ms: i64,
    },
    SendFinished {
        conversation: ConversationId,
        id: ClientMsgId,
        result: Result<Message, ProviderError>,
    },
    OutboxLoaded(Vec<OutboxItem>),
    /// The provider confirmed these cached channels are no longer the user's
    /// (answer to `Effect::ConfirmGone`); they are dropped from the sidebar and
    /// the store.
    ConversationsGone(Vec<ConversationId>),
    /// The host holds a complete first listing and these cached channels were
    /// not in it, for a provider that cannot confirm one by lookup
    /// (`Capabilities::conversation_lookup` off): they are dropped like a
    /// confirmed `ConversationsGone`. Direct chats, groups, archived channels
    /// and rows the user is not a member of are never dropped.
    ConversationsUnlisted(Vec<ConversationId>),
    Retry(ClientMsgId),
    /// The retry timer of `Effect::RetryOutbox` fired: send the next queued item.
    OutboxRetry,
    Discard(ClientMsgId),
    Edit {
        id: MessageId,
        text: Arc<str>,
    },
    Delete(MessageId),
    /// Delete a file the user uploaded (`Capabilities::delete_files`). On
    /// success the host applies `ProviderEvent::FileDeleted` for it.
    DeleteFile(FileId),
    CountsLoaded(Vec<ConversationCounts>),
    /// Counts asked for before the last reconnect, likewise.
    OutdatedCounts(Vec<ConversationCounts>),
    Focus {
        conversation: Option<ConversationId>,
        at_bottom: bool,
        window_active: bool,
    },
    MarkUnread(MessageId),
    /// Marks a conversation read up to `ts` (the aggregate views' "Mark all read").
    MarkRead {
        conversation: ConversationId,
        ts: MessageTs,
    },
    /// The last `Effect::MarkRead` sent for `conversation` finished; `ok` is
    /// false when the provider refused it or could not be reached.
    MarkReadSettled {
        conversation: ConversationId,
        ok: bool,
    },
    OpenThread(MessageId),
    /// `OpenThread` where the user is not looking: unread until `ThreadShown`.
    OpenThreadHeld(MessageId),
    /// The user looks at a thread opened with `OpenThreadHeld`.
    ThreadShown(MessageId),
    CloseThread(MessageId),
    /// The user saw the thread under `root` up to `ts` (the app's focus, with
    /// `WorkspaceState::thread_reads_by_focus`): its mentions up to `ts`
    /// leave the badge and the provider is told, once per newest reply.
    ThreadSeen {
        root: MessageId,
        ts: MessageTs,
    },
    /// Ascending, root first when it was requested without `after`.
    RepliesLoaded {
        root: MessageId,
        page: HistoryPage,
    },
    Reply {
        root: MessageId,
        text: Arc<str>,
        broadcast: bool,
        id: ClientMsgId,
        /// The local timestamp of the optimistic row.
        now: MessageTs,
        /// Unix milliseconds of the same instant, for outbox ordering.
        now_ms: i64,
    },
    /// Follow (`follow`) or unfollow the thread under `root`.
    SetThreadFollowed {
        root: MessageId,
        follow: bool,
    },
    React {
        id: MessageId,
        emoji: EmojiRef,
        add: bool,
    },
    ReactFinished {
        id: MessageId,
        emoji: EmojiRef,
        add: bool,
        result: Result<(), ProviderError>,
    },
    CustomEmojiLoaded(Vec<CustomEmoji>),
    /// The workspace's app commands (`Effect::FetchAppCommands`).
    AppCommandsLoaded(Vec<crate::app_commands::AppCommand>),
    /// The provider's user groups (`Effect::FetchUserGroups`).
    UserGroupsLoaded(Vec<crate::user_groups::UserGroup>),
    /// The user groups the store held at startup; never written back.
    UserGroupsCached(Vec<crate::user_groups::UserGroup>),
    /// The workspace's user groups could not be loaded.
    UserGroupsFailed,
    /// Opens a user group's member list: sets the one slot and asks for the
    /// members (`Effect::FetchUserGroupMembers`).
    ShowUserGroup(Arc<str>),
    /// The members of a group (`Effect::FetchUserGroupMembers`).
    UserGroupMembersLoaded {
        id: Arc<str>,
        members: Vec<UserId>,
    },
    /// The members of a group could not be loaded.
    UserGroupMembersFailed(Arc<str>),
    /// Asks the provider for users a screen shows but the directory lacks
    /// (a live call's attendees); a no-op without member lookup, in lean
    /// mode, or for ids already known, in flight or failed.
    LookUpMembers(Vec<UserId>),
    /// Closes the member list: clears the slot.
    HideUserGroup,
    /// A `Effect::Call` finished.
    CallFinished {
        call: ProviderCall,
        result: Result<CallOutput, ProviderError>,
    },
    /// An `Effect::Load` finished.
    Loaded(Result<Loaded, (Load, ProviderError)>),
    /// Enter or leave lean mode.
    SetLean(bool),
    /// Schedule a send. Files (or a provider that cannot schedule) keep it
    /// local; `local_id` names the local copy.
    ScheduleSend {
        conversation: ConversationId,
        thread: Option<MessageTs>,
        text: Arc<str>,
        files: Vec<crate::files::Upload>,
        post_at: i64,
        local_id: ScheduleId,
        now_ms: i64,
    },
    Reschedule {
        item: ScheduledMessage,
        text: Arc<str>,
        post_at: i64,
    },
    DeleteSchedule(ScheduleId),
    LocalSchedulesLoaded(Vec<LocalSchedule>),
    /// The wake timer fired (unix seconds).
    LocalTick {
        now: i64,
    },
    SendLateAnswer {
        ids: Vec<ScheduleId>,
        send: bool,
    },
    LocalSent {
        id: ScheduleId,
        result: Result<(), ProviderError>,
    },
    /// Open a message that may be far from the live end.
    JumpTo(MessageId),
    /// Bring the first message at or after `at` (the start of a local day,
    /// chosen by the user) into view.
    JumpToDate {
        conversation: ConversationId,
        at: MessageTs,
    },
    /// The answer of `Effect::FetchAround`.
    AroundLoaded {
        target: MessageId,
        page: crate::search::AroundPage,
    },
    /// The answer of `Effect::FetchNewer { after }`, ascending. An answer
    /// whose window no longer ends at `after` is dropped.
    NewerLoaded {
        conversation: ConversationId,
        after: MessageTs,
        page: HistoryPage,
    },
    /// `Effect::FetchNewer { after }` failed or found nothing: the next
    /// trigger may ask again.
    NewerFailed {
        conversation: ConversationId,
        after: MessageTs,
    },
    /// Leave a detached window: back to the newest messages.
    JumpToLatest(ConversationId),
    /// Ask the provider to remind self or `user`; `when` is verbatim.
    AddReminder {
        text: Arc<str>,
        when: Arc<str>,
        /// The time Parla read from `when` in the user's zone; `None` when it could not.
        due: Option<crate::Due>,
        user: Option<crate::ids::UserId>,
    },
    /// Ask a provider that keeps reminders about messages to remind the user
    /// about `message` at `due` (unix seconds); `link` is what Parla knows of it.
    RemindAboutMessage {
        message: crate::ids::MessageId,
        due: i64,
        link: crate::reminder::ReminderLink,
    },
    /// The text of the messages provider reminders are about, read by the
    /// session from messages it holds: fills the links that came without it,
    /// with one change for all.
    ReminderLinkText(Vec<crate::reminder::LinkText>),
    /// Parla's own reminders found in the store when the provider keeps
    /// reminders now: they move to the provider, once per start (`now` is
    /// unix seconds). Needs `reminders` and `message_reminders` (the provider
    /// takes a resolved time); otherwise nothing happens.
    MigrateLocalReminders {
        rows: Vec<crate::reminder::Reminder>,
        now: i64,
    },
    CompleteReminder(ReminderId),
    DeleteReminder(ReminderId),
    /// Add a reminder kept in Parla itself (the provider has none): the session
    /// parsed `when` into `due`; persisted, no provider call.
    AddLocalReminder {
        id: ReminderId,
        text: Arc<str>,
        due: i64,
        recurring: bool,
        /// Seconds between occurrences when `recurring`.
        interval_secs: i64,
        user: crate::ids::UserId,
        /// The message the reminder is about, if any.
        link: Option<crate::reminder::ReminderLink>,
    },
    /// Move one of Parla's own reminders to `until` (unix seconds); it alerts again.
    SnoozeReminder {
        id: ReminderId,
        until: i64,
    },
    /// Change one of Parla's own reminders; `due: None` keeps its time.
    EditReminder {
        id: ReminderId,
        text: Arc<str>,
        due: Option<i64>,
        repeat: crate::reminder::ReminderRepeat,
        /// Unix seconds now: a reminder set to repeat moves past it.
        now: i64,
        /// The user's zone: a repeat keeps its wall-clock time across DST.
        zone: jiff::tz::TimeZone,
    },
    /// The reminders read from the store at startup (Parla-side list).
    LocalRemindersLoaded(Vec<crate::reminder::Reminder>),
    /// The reminder timer fired, or Parla started or reminders changed (unix
    /// seconds): Parla's own reminders now due raise their alert, once.
    ReminderTick {
        now: i64,
        /// The user's zone: a repeat keeps its wall-clock time across DST.
        zone: jiff::tz::TimeZone,
    },
    /// Show the reminder list, loading it once when it is not held yet.
    OpenReminders,
    /// Pause notifications (self DND) for `minutes`; optimistic.
    Snooze {
        minutes: u32,
        now_unix: i64,
    },
    /// End a self-DND snooze; optimistic.
    EndSnooze,
    /// Set a conversation's notification level; optimistic.
    SetNotifyPrefs {
        conversation: ConversationId,
        prefs: crate::people::ConversationPrefs,
    },
    /// Set a conversation's level in Parla itself (the provider keeps none).
    SetLocalNotifyPrefs {
        conversation: ConversationId,
        prefs: crate::people::ConversationPrefs,
    },
    /// Parla's own levels, read from the store once per session.
    LocalNotifyPrefsLoaded(
        std::collections::HashMap<ConversationId, crate::people::ConversationPrefs>,
    ),
    /// Set a conversation's thread, sound and timed-mute extras (Parla's own).
    SetNotifyExtras {
        conversation: ConversationId,
        extras: crate::people::NotifyExtras,
    },
    /// Parla's own extras, read from the store once per session.
    NotifyExtrasLoaded(std::collections::HashMap<ConversationId, crate::people::NotifyExtras>),
    /// A timed mute reached its deadline (fired by the one-shot timer).
    NotifyMuteTick {
        now: i64,
    },
    /// Star or unstar a conversation in Parla itself: no provider call, persisted.
    SetStarred {
        conversation: ConversationId,
        starred: bool,
    },
    /// Parla's own stars, read from the store once per session.
    StarredLoaded(std::collections::HashSet<ConversationId>),
    /// Collapse or expand the previews of a conversation: Parla only, persisted.
    SetPreviewsCollapsed {
        conversation: ConversationId,
        collapsed: bool,
    },
    /// The conversations with collapsed previews, read from the store once per session.
    PreviewsCollapsedLoaded(std::collections::HashSet<ConversationId>),
    /// Set or clear self status; optimistic, a failure refetches.
    SetStatus(Option<Status>),
    /// The profile editor opened: load the workspace's custom fields once.
    EditProfile,
    /// Save changes to the own profile; optimistic, refetched when settled.
    SaveProfile(crate::people::ProfileEdit),
    /// Set the own photo from a local image file (not optimistic).
    SetPhoto(std::path::PathBuf),
    /// Remove the own photo (not optimistic).
    RemovePhoto,
    /// Set self presence; optimistic, a failure leaves it unknown.
    SetPresence(PresenceSetting),
    /// The people whose presence is on screen now (the host debounces it).
    WatchPresence(Vec<UserId>),
    /// Start (or find) the direct message with a person and have it known.
    OpenDirect(UserId),
    /// Start (or find) the group conversation with several people. One person
    /// is a direct message; the signed-in user in the list is ignored.
    OpenGroup(Vec<UserId>),
    /// Hide a direct or group conversation (optimistic; a failure shows it again).
    CloseConversation(ConversationId),
    /// A channel admin write (create, join, leave, ...), when the provider
    /// has `Capabilities::channel_admin`.
    Admin(crate::channel_admin::AdminCall),
    /// Send a me-message in a conversation, when the provider has
    /// `Capabilities::me_messages` (no row is added: it comes back live).
    SendMe {
        conversation: ConversationId,
        text: Arc<str>,
    },
    /// Forward a message to a conversation (maybe the same one) with an
    /// optional note, when the provider has `Capabilities::forward`.
    Forward {
        message: MessageId,
        to: ConversationId,
        note: Arc<str>,
    },
    /// Press or change an app's control in a message, when the provider has
    /// `Capabilities::interactive_controls`.
    PressControl {
        message: MessageId,
        control: Arc<crate::rich::ControlRef>,
        input: crate::interact::ControlInput,
    },
    /// Submit the open form with these values.
    SubmitForm(Vec<crate::interact::FormValue>),
    /// Dismiss the open form without submitting.
    CloseForm,
    /// Read the apps' shortcuts (`Capabilities::app_shortcuts`).
    LoadAppShortcuts,
    /// Run an app shortcut; `message` is set for a message shortcut.
    RunShortcut {
        shortcut: Arc<crate::interact::AppShortcut>,
        conversation: ConversationId,
        message: Option<MessageId>,
    },
    /// Clear the last interaction failure.
    DismissInteractFailure,
    /// Show a conversation's pins, loading them once.
    OpenPins(ConversationId),
    /// Show a conversation's bookmarks, loading them once.
    OpenBookmarks(ConversationId),
    /// Show Saved for later, loading it once.
    OpenSaved,
    /// Show the activity feed, reading it again when already loaded.
    OpenActivity,
    /// Mark the feed item with this key read (here at once, then in the provider).
    MarkActivityRead {
        key: Arc<str>,
    },
    /// Show the Threads inbox, loading it once.
    OpenThreadInbox,
    /// The next page of Saved for later.
    MoreSaved,
    /// The next page of the Threads inbox.
    MoreThreadInbox,
    /// Pin or unpin a message; optimistic, a failure refetches.
    SetPinned {
        id: MessageId,
        pinned: bool,
    },
    /// Save or unsave a message for later; optimistic, a failure refetches.
    SetSaved {
        id: MessageId,
        saved: bool,
    },
    /// Mark a saved item done, archive it or set its due date; optimistic,
    /// a failure refetches.
    UpdateSaved {
        id: MessageId,
        change: crate::saved::SavedChange,
    },
    /// Show another Later tab; its first page is loaded and a page for the
    /// old tab that lands later is ignored.
    SavedFilter(crate::saved::SavedFilter),
    /// Add a bookmark to a conversation.
    AddBookmark {
        conversation: ConversationId,
        title: Arc<str>,
        link: Arc<str>,
    },
    /// Change a bookmark's title and link; optimistic, a failure refetches.
    EditBookmark {
        conversation: ConversationId,
        id: crate::saved::BookmarkId,
        title: Arc<str>,
        link: Arc<str>,
    },
    /// Remove a bookmark; optimistic, a failure refetches.
    RemoveBookmark {
        conversation: ConversationId,
        id: crate::saved::BookmarkId,
    },
    /// Show a profile, loading it unless it is cached.
    OpenProfile(crate::ids::UserId),
    /// The profile view closed.
    CloseProfile,
    /// The host dropped the profile loads in flight (the provider went away):
    /// each settles as failed, so the open profile offers a retry.
    ProfileLoadsDropped,
    /// Wall and monotonic time, sent before each batch of provider events.
    Clock {
        unix: i64,
        mono: Instant,
    },
    /// From `calls.ring`, on start and on settings change.
    SetRingEnabled(bool),
    /// Join the live call of a conversation (also ends its ring).
    JoinLiveCall(ConversationId),
    /// Start a live call in a conversation. Where one already runs or rings
    /// this is `JoinLiveCall`; otherwise it emits `Effect::StartLiveCall`.
    StartLiveCall(ConversationId),
    /// Ring these people into the live call of a conversation
    /// (`Capabilities::live_call_invite`). Nothing without a running live call,
    /// the capability or anyone to ring.
    InviteToLiveCall {
        conversation: ConversationId,
        users: Vec<UserId>,
    },
    /// Decline the active ring.
    DeclineRing,
    /// The ring timer fired.
    RingTimeout {
        now: Instant,
    },
    /// The user typed in the draft of `conversation` (its thread `thread`
    /// when set); a restored or programmatic text change is not typing.
    Typed {
        conversation: ConversationId,
        thread: Option<MessageTs>,
        now: Instant,
    },
    /// The typing expiry timer of `Effect::TypingWakeAt` fired.
    TypingExpired {
        now: Instant,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Changed {
    Conversations,
    Timeline(ConversationId),
    Members,
    Connection,
    Session,
    Thread(MessageId),
    Emoji,
    /// The app command list changed.
    AppCommands,
    Lean,
    Scheduled,
    /// `WorkspaceState::jump` or a window's detached state changed.
    Jump(ConversationId),
    Reminders,
    /// DND status changed (self or someone on screen).
    Dnd,
    /// Per-conversation notification levels changed.
    NotifyPrefs,
    /// A conversation's pins changed.
    Pins(ConversationId),
    /// A conversation's bookmarks changed.
    Bookmarks(ConversationId),
    /// Saved for later changed.
    Saved,
    /// A conversation's collapsed-previews flag changed: its timeline draws again.
    PreviewsCollapsed(ConversationId),
    /// The activity feed changed.
    Activity,
    /// The Threads inbox changed.
    ThreadInbox,
    /// A profile, or the self presence setting, changed.
    Profile(crate::ids::UserId),
    /// Someone on screen became active or away, or the watched set changed.
    Presence,
    /// Active live calls or `in_live_call` changed.
    LiveCalls,
    /// `WorkspaceState::ring` changed.
    Ring,
    /// Who is typing in this conversation (or one of its threads) changed.
    Typing(ConversationId),
    /// The open form, the app shortcuts or the last interaction failure changed.
    Interact,
}

#[derive(Clone, Debug)]
pub enum Effect {
    Persist(PersistOp),
    /// Ask the provider whether each cached channel is gone (the bootstrap
    /// did not list it); answered with `Input::ConversationsGone`. Errors keep
    /// the channel.
    ConfirmGone(Vec<ConversationId>),
    FetchHistory {
        conversation: ConversationId,
        before: Option<MessageTs>,
    },
    /// Load more: the host fetches the page before `before` (the window's
    /// `older_anchor`), from its store first and the provider otherwise, and
    /// answers `OlderLoaded`, a gap fill or `OlderFailed`. The conversation is
    /// already marked loading.
    FetchOlder {
        conversation: ConversationId,
        before: MessageTs,
    },
    /// Gap filling: messages strictly between `after` and `before`.
    FetchBetween {
        conversation: ConversationId,
        after: Option<MessageTs>,
        before: MessageTs,
    },
    MarkRead {
        conversation: ConversationId,
        ts: MessageTs,
    },
    CallSend {
        conversation: ConversationId,
        text: Arc<str>,
        id: ClientMsgId,
    },
    Outbox(OutboxOp),
    FetchReplies {
        root: MessageId,
        after: Option<MessageTs>,
    },
    CallReply {
        root: MessageId,
        text: Arc<str>,
        broadcast: bool,
        id: ClientMsgId,
    },
    CallReact {
        id: MessageId,
        emoji: EmojiRef,
        add: bool,
    },
    MarkThreadRead {
        root: MessageId,
        ts: MessageTs,
    },
    FetchCustomEmoji,
    /// Lists the workspace's app commands; answered with `Input::AppCommandsLoaded`.
    FetchAppCommands,
    /// Lists the workspace's user groups; answered with
    /// `Input::UserGroupsLoaded` or `Input::UserGroupsFailed`.
    FetchUserGroups,
    /// Lists one group's members; answered with `Input::UserGroupMembersLoaded`
    /// (`Input::UserGroupMembersFailed` on error).
    FetchUserGroupMembers(Arc<str>),
    CallEdit {
        id: MessageId,
        text: Arc<str>,
    },
    CallDelete {
        id: MessageId,
    },
    /// Deletes an uploaded file at the provider; on success the file is
    /// marked deleted as `ProviderEvent::FileDeleted` does.
    CallDeleteFile {
        file: FileId,
    },
    /// A provider write; the answer returns as `Input::CallFinished`.
    Call(ProviderCall),
    /// A provider read; the answer returns as `Input::Loaded`.
    Load(Load),
    /// Live posts only; never emitted for history or catch-up.
    MaybeNotify {
        conversation: ConversationId,
        message: MessageId,
    },
    /// A live post held before the first bootstrap, now that it can be
    /// judged (the provider's mutes and do-not-disturb answered or failed): the
    /// shell treats it like `MaybeNotify`, with the message here since no
    /// window need hold it.
    NotifyHeld(Box<Message>),
    /// Messages around `target` (a jump outside the held window).
    FetchAround {
        target: MessageId,
    },
    /// Messages newer than `after` for a detached window.
    FetchNewer {
        conversation: ConversationId,
        after: MessageTs,
    },
    /// Reload a conversation's window after leaving lean mode (store first).
    Reload(ConversationId),
    /// Send a local schedule now; the answer returns as `Input::LocalSent`.
    SendLocal(LocalSchedule),
    /// Ask whether to send overdue local schedules (`Input::SendLateAnswer`).
    AskLate(Vec<ScheduleId>),
    /// Arm one one-shot timer; when it fires answer `Input::OutboxRetry`. Sent
    /// when a send failed transiently while still online, since no reconnect
    /// will follow to flush the queue.
    RetryOutbox {
        after_secs: u32,
    },
    /// Arm one timer for this unix time (`Input::LocalTick`); `None` cancels.
    WakeAt(Option<i64>),
    /// Raise the desktop alert of a due local reminder (already marked fired).
    ReminderDue(crate::reminder::Reminder),
    /// Show and sound a live call ring. The shell arms one one-shot deadline
    /// at `since + RING_TIMEOUT` (answered by `Input::RingTimeout`) and
    /// cancels it on `StopRing`.
    StartRing(live_calls_logic::Ring),
    StopRing {
        conversation: ConversationId,
        reason: RingEnd,
    },
    /// Open the live call per `calls.join_with`.
    OpenLiveCall {
        conversation: ConversationId,
    },
    /// Start a new live call in a conversation where none runs and open it
    /// like a join. The shell reports a failure to start; nothing is fed back.
    StartLiveCall {
        conversation: ConversationId,
    },
    /// Tell the provider the user is typing (already throttled); nothing is
    /// fed back.
    SendTyping {
        conversation: ConversationId,
        thread: Option<MessageTs>,
    },
    /// Arm the one typing expiry timer for this instant (answered by
    /// `Input::TypingExpired`), replacing any earlier one; `None` cancels it.
    TypingWakeAt(Option<Instant>),
    Changed(Changed),
}

pub fn reduce(state: &mut WorkspaceState, input: Input) -> Vec<Effect> {
    let mut fx = Vec::new();
    collections::note_input(state, &input);
    keep_nominated(state, &input);
    // Whether the answer was asked for on this connection.
    let (input, current) = match input {
        Input::OutdatedCaughtUp(r) => (Input::CaughtUp(r), false),
        Input::OutdatedCounts(all) => (Input::CountsLoaded(all), false),
        other => (other, true),
    };
    match input {
        Input::Bootstrapped(b) => bootstrapped(state, b, &mut fx),
        Input::ConversationsGone(ids) => conversations_gone(state, ids, &mut fx),
        Input::ConversationsUnlisted(ids) => {
            use crate::model::ConversationKind::{Channel, PrivateChannel};
            for id in &ids {
                let channel = state.conversations.get(id).is_some_and(|c| {
                    matches!(c.kind, Channel | PrivateChannel) && c.is_member && !c.is_archived
                });
                if channel {
                    state.gone_candidates.insert(id.clone());
                }
            }
            conversations_gone(state, ids, &mut fx)
        }
        Input::CacheLoaded {
            conversations,
            members,
            conversation,
            messages,
        } => {
            for mut c in conversations {
                // A live post or close newer than this cached row wins over it.
                if let Some(open) = state
                    .conversation_pending
                    .get(&c.id)
                    .and_then(|p| p.is_open(c.latest.as_ref()))
                {
                    c.is_open = open;
                }
                state.conversations.entry(c.id.clone()).or_insert(c);
            }
            for m in members {
                state.members.entry(m.id.clone()).or_insert(m);
            }
            if let Some(c) = conversation
                && !messages.is_empty()
            {
                let w = window(state, &c);
                // Not one the server already answered (even an empty one).
                if w.is_empty() && !w.is_loaded() {
                    for m in messages {
                        w.insert(m);
                    }
                    w.set_has_more_before(true);
                    w.mark_stored();
                    w.note_load();
                    fx.push(Effect::Changed(Changed::Timeline(c)));
                }
            }
            fx.push(Effect::Changed(Changed::Conversations));
            fx.push(Effect::Changed(Changed::Members));
        }
        Input::Provider(e) => provider(state, e, &mut fx),
        Input::LoadOlder { conversation } => load_older(state, conversation, &mut fx),
        Input::RetryHistory { conversation } => {
            if state.history_failed.contains(&conversation)
                && !state.history_pending.contains(&conversation)
            {
                state.history_failed.remove(&conversation);
                fx.push(Effect::FetchHistory {
                    conversation,
                    before: None,
                });
            }
        }
        Input::OlderFailed { conversation } => {
            state.loading_older.remove(&conversation);
        }
        Input::HistoryLoaded { conversation, page } => {
            state.history_pending.remove(&conversation);
            state.history_failed.remove(&conversation);
            history_loaded(state, conversation, page, false, &mut fx)
        }
        Input::PageStored {
            conversation,
            has_more_after,
        } => crate::jump::note_top(state, &conversation, has_more_after),
        Input::OlderLoaded {
            conversation,
            before,
            page,
        } => {
            state.loading_older.remove(&conversation);
            older_loaded(state, conversation, before, page, &mut fx)
        }
        Input::HistoryFailed(c) => {
            state.history_pending.remove(&c);
            state.history_failed.insert(c.clone());
            state.refetching.remove(&c);
        }
        Input::KeptPainted(c) => {
            if let Some(w) = state.windows.get_mut(&c)
                && !w.is_empty()
                && !w.is_loaded()
            {
                w.set_painted(true);
            }
        }
        Input::SetLean(on) => crate::lean::set_lean(state, on, &mut fx),
        Input::JumpTo(id) => crate::jump::jump_to(state, id, &mut fx),
        Input::OpenAt(id) => {
            unread::capture_main_marker(state, &id.conversation);
            let c = id.conversation.clone();
            crate::jump::jump_to(state, id, &mut fx);
            refetch_stale(state, &c, &mut fx)
        }
        Input::JumpToDate { conversation, at } => {
            crate::jump::jump_to_date(state, conversation, at, &mut fx)
        }
        Input::AroundLoaded { target, page } => {
            crate::jump::around_loaded(state, target, page, &mut fx)
        }
        Input::NewerLoaded {
            conversation,
            after,
            page,
        } => crate::jump::newer_loaded(state, conversation, after, page, &mut fx),
        Input::NewerFailed {
            conversation,
            after,
        } => crate::jump::newer_failed(state, &conversation, &after),
        Input::JumpToLatest(c) => crate::jump::to_latest(state, c, &mut fx),
        Input::Snooze { minutes, now_unix } => {
            dnd_logic::snooze(state, minutes, now_unix, &mut fx);
        }
        Input::EndSnooze => dnd_logic::end_snooze(state, &mut fx),
        Input::SetNotifyPrefs {
            conversation,
            prefs,
        } => {
            dnd_logic::set_prefs(state, conversation, prefs, &mut fx);
        }
        Input::SetLocalNotifyPrefs {
            conversation,
            prefs,
        } => dnd_logic::set_local_prefs(state, conversation, prefs, &mut fx),
        Input::SetNotifyExtras {
            conversation,
            extras,
        } => dnd_logic::set_extras(state, conversation, extras, &mut fx),
        Input::NotifyExtrasLoaded(mut all) => {
            // What this session holds is newer than the stored rows.
            all.extend(state.local_notify_extras.clone());
            if state.local_notify_extras != all {
                state.local_notify_extras = all;
                fx.push(Effect::Changed(Changed::NotifyPrefs));
            }
        }
        Input::NotifyMuteTick { now } => dnd_logic::mute_tick(state, now, &mut fx),
        Input::SetStarred {
            conversation,
            starred,
        } => {
            // A first write for an id is stored even when it changes nothing
            // in memory: the stored set may not have loaded yet.
            let first = state.starred_touched.insert(conversation.clone());
            let changed = if starred {
                state.starred.insert(conversation.clone())
            } else {
                state.starred.remove(&conversation)
            };
            if changed {
                fx.push(Effect::Changed(Changed::Conversations));
                // A provider that keeps stars gets the same change; a failure
                // leaves Parla's own list as it is.
                if state.caps.conversation_stars {
                    fx.push(Effect::Call(ProviderCall::SetConversationStarred {
                        conversation: conversation.clone(),
                        starred,
                    }));
                }
            }
            if changed || first {
                fx.push(Effect::Persist(crate::PersistOp::LocalStarredPut {
                    conversation,
                    starred,
                }));
            }
        }
        Input::StarredLoaded(all) => crate::stars_logic::stored_loaded(state, all, &mut fx),
        Input::SetPreviewsCollapsed {
            conversation,
            collapsed,
        } => {
            // A first write for an id is stored even when it changes nothing
            // in memory: the stored set may not have loaded yet.
            let first = state
                .previews_collapsed_touched
                .insert(conversation.clone());
            let changed = if collapsed {
                state.previews_collapsed.insert(conversation.clone())
            } else {
                state.previews_collapsed.remove(&conversation)
            };
            if changed {
                fx.push(Effect::Changed(Changed::PreviewsCollapsed(
                    conversation.clone(),
                )));
            }
            if changed || first {
                fx.push(Effect::Persist(
                    crate::PersistOp::LocalPreviewsCollapsedPut {
                        conversation,
                        collapsed,
                    },
                ));
            }
        }
        Input::PreviewsCollapsedLoaded(mut all) => {
            for c in &state.previews_collapsed_touched {
                if state.previews_collapsed.contains(c) {
                    all.insert(c.clone());
                } else {
                    all.remove(c);
                }
            }
            if state.previews_collapsed != all {
                for c in state.previews_collapsed.symmetric_difference(&all) {
                    fx.push(Effect::Changed(Changed::PreviewsCollapsed(c.clone())));
                }
                state.previews_collapsed = all;
            }
        }
        Input::LocalNotifyPrefsLoaded(mut all) => {
            all.extend(state.local_notify_prefs.clone());
            if state.local_notify_prefs != all {
                state.local_notify_prefs = all;
                fx.push(Effect::Changed(Changed::NotifyPrefs));
            }
        }
        Input::Open(c) | Input::Reopen(c) => {
            unread::capture_main_marker(state, &c);
            open(state, c, &mut fx)
        }
        Input::OpenCovered(c) => {
            unread::capture_main_marker(state, &c);
            open_unread(state, &c, &mut fx);
        }
        Input::OpenUnfocused(c) | Input::ReopenUnfocused(c) => {
            state.unfocused.insert(c.clone());
            unread::capture_popout_marker(state, &c);
            open(state, c, &mut fx)
        }
        // Only `keep_nominated` reads it.
        Input::Keep(_) => {}
        Input::CloseUnfocused(c) => {
            state.unfocused.remove(&c);
            state.popout_markers.remove(&c);
        }
        Input::ShowInPanes { entered, beside } => show_in_panes(state, entered, beside, &mut fx),
        Input::Refetch(c) => refetch(state, &c, &mut fx),
        Input::Preview(c) => preview(state, c, &mut fx),
        Input::CatchUpFailed {
            conversation,
            after,
        } => {
            state.failed_catch_up.fail(conversation.clone(), after);
            // A newer channel-level message may be held already (a live post
            // while the job was in flight, or a newer sync that succeeded):
            // the hole under the oldest of them is recorded now.
            let held = state.windows.get(&conversation).and_then(|w| {
                let floor = state.failed_catch_up.after(&conversation)?;
                w.messages()
                    .iter()
                    .filter(|m| {
                        m.state == DeliveryState::Delivered
                            && m.id.ts > *floor
                            && (m.broadcast || m.thread_root.as_ref().is_none_or(|r| *r == m.id.ts))
                    })
                    .map(|m| m.id.ts.clone())
                    .min()
            });
            if let Some(g) =
                held.and_then(|ts| state.failed_catch_up.newer_stored(&conversation, &ts))
            {
                fx.push(Effect::Persist(PersistOp::AddGap(g)));
            }
        }
        Input::CaughtUp(r) => {
            let (add, close) = state.failed_catch_up.caught_up(&r);
            fx.extend(add.map(|g| Effect::Persist(PersistOp::AddGap(g))));
            fx.extend(close.map(|g| Effect::Persist(PersistOp::CloseGap(g))));
            // A newest page stored meanwhile may have recorded a hole in it.
            fx.extend(
                caught_up_range(state, &r, current)
                    .map(|g| Effect::Persist(PersistOp::CloseGap(g))),
            );
            let c = r.conversation;
            state.open_tops.remove(&c);
            if let Some(w) = state.windows.get_mut(&c).filter(|w| w.is_live()) {
                let marked = w.may_have_hole();
                if let Some(g) = r.gap.as_ref().filter(|_| !w.is_empty()) {
                    // The held messages end before the gap, so keeping them
                    // would leave a hole that scrolling up never crosses
                    // (`sync::next_older` looks for a gap at the oldest held
                    // message). Start from the new tail, keep what is newer
                    // than the gap or still pending, and let the gap fill
                    // as the oldest held message is passed.
                    let keep: Vec<Message> = w
                        .messages()
                        .iter()
                        .filter(|m| m.id.ts >= g.before || m.state != DeliveryState::Delivered)
                        .cloned()
                        .collect();
                    w.replace(r.messages.clone(), None, true, false);
                    for m in keep {
                        w.insert(m);
                    }
                } else {
                    for m in r.messages.iter().cloned() {
                        w.insert(m);
                    }
                }
                if current {
                    w.confirm(None);
                } else if marked {
                    // `replace` above drops the mark.
                    w.mark_unconfirmed();
                }
                w.note_load();
                fx.push(Effect::Changed(Changed::Timeline(c.clone())));
            }
            if let Some(conv) = state.conversations.get_mut(&c)
                && let Some(newest) = r.messages.last()
                && conv.latest.as_ref().is_none_or(|l| *l < newest.id.ts)
            {
                conv.latest = Some(newest.id.ts.clone());
                fx.push(Effect::Changed(Changed::Conversations));
            }
            // Catch-up never rings: no `MaybeNotify` here.
            fx.push(Effect::Persist(PersistOp::Messages {
                conversation: c,
                messages: r.messages,
            }));
            if let Some(g) = r.gap {
                fx.push(Effect::Persist(PersistOp::AddGap(g)));
            }
        }
        Input::GapPageLoaded {
            conversation,
            after,
            before,
            page,
        } => {
            if let Some(w) = state.windows.get_mut(&conversation) {
                w.insert_page(&page.messages);
                w.note_load();
                fx.push(Effect::Changed(Changed::Timeline(conversation.clone())));
            }
            let oldest = page.messages.iter().map(|m| &m.id.ts).min();
            let closed = sync::covered(
                &conversation,
                after.as_ref(),
                &before,
                oldest,
                page.has_more,
            );
            fx.push(Effect::Persist(PersistOp::Messages {
                conversation,
                messages: page.messages,
            }));
            if let Some(g) = closed {
                fx.push(Effect::Persist(PersistOp::CloseGap(g)));
            }
        }
        Input::Send {
            conversation,
            text,
            thread,
            id,
            now,
            now_ms,
        } => outbox_logic::enqueue(
            state,
            OutboxItem {
                id,
                conversation,
                thread,
                broadcast: false,
                text,
                created_ms: 0,
                attempts: 0,
                state: OutboxState::Queued,
            },
            now,
            now_ms,
            &mut fx,
        ),
        Input::Reply {
            root,
            text,
            broadcast,
            id,
            now,
            now_ms,
        } => outbox_logic::enqueue(
            state,
            OutboxItem {
                id,
                conversation: root.conversation,
                thread: Some(root.ts),
                broadcast,
                text,
                created_ms: 0,
                attempts: 0,
                state: OutboxState::Queued,
            },
            now,
            now_ms,
            &mut fx,
        ),
        Input::SendFinished {
            conversation,
            id,
            result,
        } => {
            let item = state.outbox.iter().find(|i| i.id == id).cloned();
            // Read before `finished` records it: the echo may have settled
            // this send already.
            let settled = result.as_ref().is_ok_and(|m| state.settled.contains(&m.id));
            outbox_logic::finished(state, &id, &result, &mut fx);
            if let Ok(mut m) = result {
                m.client_msg_id = Some(id);
                m.state = DeliveryState::Delivered;
                if let Some(i) = item {
                    if m.thread_root.is_none() {
                        m.thread_root = i.thread;
                    }
                    m.broadcast |= i.broadcast;
                }
                if let Some(root) = m.thread_root.clone() {
                    threads::deliver_reply(state, &m, true, settled, &mut fx);
                    let root = MessageId {
                        conversation: conversation.clone(),
                        ts: root,
                    };
                    crate::thread_follow::replied(state, root, &mut fx);
                }
                if m.thread_root.is_none() || m.broadcast {
                    match state.windows.get_mut(&conversation) {
                        // A detached window ends before the sent message:
                        // its unsent row goes, and the message arrives with
                        // the newer pages.
                        Some(w) if !w.is_live() => {
                            if let Some(c) = &m.client_msg_id {
                                w.remove_unsent(c);
                            }
                        }
                        _ => window(state, &conversation).insert(m.clone()),
                    }
                }
                crate::jump::persist_posted(state, m, &mut fx);
                fx.push(Effect::Changed(Changed::Timeline(conversation)));
            }
        }
        Input::OutboxLoaded(items) => outbox_logic::loaded(state, items, &mut fx),
        Input::Retry(id) => outbox_logic::retry(state, &id, &mut fx),
        Input::OutboxRetry => outbox_logic::flush(state, &mut fx),
        Input::Discard(id) => outbox_logic::discard(state, &id, &mut fx),
        Input::CountsLoaded(all) => unread::counts_loaded(state, all, current, &mut fx),
        // Turned into the two above before the match.
        Input::OutdatedCaughtUp(_) | Input::OutdatedCounts(_) => {}
        Input::Focus {
            conversation,
            at_bottom,
            window_active,
        } => unread::focus(state, conversation, at_bottom, window_active, &mut fx),
        Input::MarkUnread(id) => unread::mark_unread(state, id, &mut fx),
        Input::MarkRead { conversation, ts } => unread::mark_read(state, conversation, ts, &mut fx),
        Input::MarkReadSettled { conversation, ok } => {
            unread::mark_settled(state, conversation, ok)
        }
        Input::OpenThread(root) => threads::open(state, root, &mut fx),
        Input::OpenThreadHeld(root) => threads::open_held(state, root, &mut fx),
        Input::ThreadShown(root) => threads::shown(state, root, &mut fx),
        Input::SetThreadFollowed { root, follow } => {
            crate::thread_follow::set(state, root, follow, &mut fx)
        }
        Input::CloseThread(root) => threads::close(state, &root, &mut fx),
        Input::ThreadSeen { root, ts } => threads::seen(state, root, ts, &mut fx),
        Input::RepliesLoaded { root, page } => threads::loaded(state, root, page, &mut fx),
        Input::React { id, emoji, add } => reactions_logic::react(state, id, emoji, add, &mut fx),
        Input::ReactFinished {
            id,
            emoji,
            add,
            result,
        } => reactions_logic::finished(state, id, emoji, add, result, &mut fx),
        Input::CustomEmojiLoaded(all) => reactions_logic::emoji_loaded(state, all, &mut fx),
        Input::AppCommandsLoaded(all) => crate::app_commands::loaded(state, all, &mut fx),
        Input::UserGroupsLoaded(all) => {
            crate::user_groups::loaded(state, all, &mut fx);
            unread::held_groups(state, &mut fx);
        }
        Input::UserGroupsCached(all) => crate::user_groups::cached(state, all, &mut fx),
        Input::UserGroupsFailed => unread::held_groups(state, &mut fx),
        Input::ShowUserGroup(id) => crate::user_groups::show(state, id, &mut fx),
        Input::UserGroupMembersLoaded { id, members } => {
            crate::user_groups::members_loaded(state, &id, members, &mut fx)
        }
        Input::UserGroupMembersFailed(id) => {
            crate::user_groups::members_failed(state, &id, &mut fx)
        }
        Input::HideUserGroup => crate::user_groups::hide(state, &mut fx),
        Input::LookUpMembers(ids) => crate::members_logic::look_up(state, ids, &mut fx),
        Input::CallFinished { call, result } => {
            dnd_logic::call_finished(state, &call, &result, &mut fx);
            collections::call_finished(state, &call, &result, &mut fx);
            profiles::call_finished(state, &call, &result, &mut fx);
            presence_logic::call_finished(state, &call, &result, &mut fx);
            crate::channel_admin::call_finished(state, &call, &result, &mut fx);
            scheduling::call_finished(state, call.clone(), result.clone(), &mut fx);
            crate::thread_follow::call_finished(state, &call, &result, &mut fx);
            crate::interact::call_finished(state, &call, &result, &mut fx);
            reminders_logic::call_finished(state, call, result, &mut fx);
        }
        Input::Clock { unix, mono } => live_calls_logic::clock(state, unix, mono),
        Input::SetRingEnabled(on) => live_calls_logic::set_ring_enabled(state, on, &mut fx),
        Input::JoinLiveCall(c) => live_calls_logic::join(state, c, &mut fx),
        Input::StartLiveCall(c) => live_calls_logic::start(state, c, &mut fx),
        Input::InviteToLiveCall {
            conversation,
            users,
        } => live_calls_logic::invite(state, conversation, users, &mut fx),
        Input::DeclineRing => live_calls_logic::decline(state, &mut fx),
        Input::RingTimeout { now } => live_calls_logic::timeout(state, now, &mut fx),
        Input::Typed {
            conversation,
            thread,
            now,
        } => crate::typing::typed(state, conversation, thread, now, &mut fx),
        Input::TypingExpired { now } => crate::typing::expired(state, now, &mut fx),
        Input::Loaded(r) => {
            match &r {
                Ok(Loaded::Conversation(c)) => {
                    crate::channel_admin::conversation_loaded(state, c.clone(), &mut fx)
                }
                Ok(Loaded::ConversationMembers {
                    conversation,
                    members,
                }) => crate::channel_admin::members_listed(state, conversation, members, &mut fx),
                // Forgotten, so the next change asks again.
                Err((Load::Conversation(id), _)) => {
                    state.conversation_fetching.remove(id);
                    // Before the first bootstrap, what waits is for it.
                    if state.self_user.is_some() {
                        state.conversation_pending.remove(id);
                    }
                }
                _ => {}
            }
            live_calls_logic::handle_loaded(state, &r, &mut fx);
            if matches!(
                &r,
                Ok(Loaded::Dnd(_) | Loaded::DndUsers(_) | Loaded::NotifyPrefs(_))
            ) {
                dnd_logic::handle_loaded(state, &r, &mut fx);
            }
            unread::held_answer(state, &r, &mut fx);
            crate::stars_logic::handle_loaded(state, &r, &mut fx);
            crate::members_logic::handle_loaded(state, &r, &mut fx);
            collections::handle_loaded(state, &r, &mut fx);
            profiles::handle_loaded(state, &r, &mut fx);
            crate::interact::handle_loaded(state, &r, &mut fx);
            scheduling::handle_loaded(state, r.clone(), &mut fx);
            reminders_logic::handle_loaded(state, r, &mut fx);
        }
        Input::ScheduleSend {
            conversation,
            thread,
            text,
            files,
            post_at,
            local_id,
            now_ms,
        } => scheduling::schedule_send(
            state,
            scheduling::SendArgs {
                conversation,
                thread,
                text,
                files,
                post_at,
                local_id,
                now_ms,
            },
            &mut fx,
        ),
        Input::Reschedule {
            item,
            text,
            post_at,
        } => scheduling::reschedule(state, item, text, post_at, &mut fx),
        Input::DeleteSchedule(id) => scheduling::delete(state, id, &mut fx),
        Input::LocalSchedulesLoaded(all) => scheduling::local_loaded(state, all, &mut fx),
        Input::LocalTick { now } => scheduling::tick(state, now, &mut fx),
        Input::SendLateAnswer { ids, send } => {
            scheduling::late_answer(state, ids, send, &mut fx);
        }
        Input::LocalSent { id, result } => scheduling::local_sent(state, id, result, &mut fx),
        Input::AddReminder {
            text,
            when,
            due,
            user,
        } => {
            reminders_logic::add(text, when, due, user, &mut fx);
        }
        Input::RemindAboutMessage { message, due, link } => {
            reminders_logic::remind_message(state, message, due, link, &mut fx);
        }
        Input::ReminderLinkText(fills) => reminders_logic::link_text(state, &fills, &mut fx),
        Input::MigrateLocalReminders { rows, now } => {
            reminders_logic::migrate(state, rows, now, &mut fx)
        }
        Input::CompleteReminder(id) => reminders_logic::complete(state, id, &mut fx),
        Input::DeleteReminder(id) => reminders_logic::delete(state, id, &mut fx),
        Input::OpenReminders => reminders_logic::open(state, &mut fx),
        Input::AddLocalReminder {
            id,
            text,
            due,
            recurring,
            interval_secs,
            user,
            link,
        } => reminders_logic::add_local(
            state,
            id,
            text,
            due,
            (recurring, interval_secs),
            (user, link),
            &mut fx,
        ),
        Input::SnoozeReminder { id, until } => reminders_logic::snooze(state, &id, until, &mut fx),
        Input::EditReminder {
            id,
            text,
            due,
            repeat,
            now,
            zone,
        } => reminders_logic::edit(state, &id, text, due, repeat, (now, &zone), &mut fx),
        Input::LocalRemindersLoaded(all) => reminders_logic::local_loaded(state, all, &mut fx),
        Input::ReminderTick { now, zone } => reminders_logic::tick(state, now, &zone, &mut fx),
        Input::OpenPins(c) => collections::open_pins(state, c, &mut fx),
        Input::OpenBookmarks(c) => collections::open_bookmarks(state, c, &mut fx),
        Input::OpenSaved => collections::open_saved(state, &mut fx),
        Input::OpenActivity => collections::open_activity(state, &mut fx),
        Input::MarkActivityRead { key } => collections::mark_activity_read(state, &key, &mut fx),
        Input::OpenThreadInbox => collections::open_inbox(state, &mut fx),
        Input::MoreSaved => collections::more_saved(state, &mut fx),
        Input::MoreThreadInbox => collections::more_inbox(state, &mut fx),
        Input::SetPinned { id, pinned } => collections::set_pinned(state, id, pinned, &mut fx),
        Input::SetSaved { id, saved } => collections::set_saved(state, id, saved, &mut fx),
        Input::UpdateSaved { id, change } => collections::update_saved(state, id, change, &mut fx),
        Input::SavedFilter(f) => collections::saved_filter(state, f, &mut fx),
        Input::AddBookmark {
            conversation,
            title,
            link,
        } => collections::add_bookmark(conversation, title, link, &mut fx),
        Input::EditBookmark {
            conversation,
            id,
            title,
            link,
        } => collections::edit_bookmark(state, conversation, id, title, link, &mut fx),
        Input::RemoveBookmark { conversation, id } => {
            collections::remove_bookmark(state, conversation, id, &mut fx);
        }
        Input::SetStatus(s) => profiles::set_status(state, s, &mut fx),
        Input::EditProfile => profiles::edit_profile(state, &mut fx),
        Input::SaveProfile(e) => profiles::save_profile(state, e, &mut fx),
        Input::SetPhoto(p) => profiles::set_photo(state, p, &mut fx),
        Input::RemovePhoto => profiles::remove_photo(state, &mut fx),
        Input::SetPresence(p) => profiles::set_presence(state, p, &mut fx),
        Input::WatchPresence(users) => presence_logic::watch(state, users, &mut fx),
        Input::OpenDirect(u) => presence_logic::open_direct(state, u, &mut fx),
        Input::OpenGroup(users) => presence_logic::open_group(state, users, &mut fx),
        Input::CloseConversation(c) => presence_logic::close_conversation(state, c, &mut fx),
        Input::Admin(call) => crate::channel_admin::request(state, call, &mut fx),
        Input::SendMe { conversation, text } => {
            if state.caps.me_messages {
                fx.push(Effect::Call(ProviderCall::SendMe { conversation, text }));
            }
        }
        Input::Forward { message, to, note } => {
            if state.caps.forward {
                let note = Arc::from(note.trim());
                fx.push(Effect::Call(ProviderCall::Forward { message, to, note }));
            }
        }
        Input::PressControl {
            message,
            control,
            input,
        } => {
            crate::interact::press(state, message, control, input, &mut fx);
        }
        Input::SubmitForm(values) => crate::interact::submit(state, values, &mut fx),
        Input::CloseForm => crate::interact::close(state, &mut fx),
        Input::LoadAppShortcuts => crate::interact::request_shortcuts(state, &mut fx),
        Input::RunShortcut {
            shortcut,
            conversation,
            message,
        } => {
            crate::interact::run_shortcut(state, shortcut, conversation, message, &mut fx);
        }
        Input::DismissInteractFailure => crate::interact::dismiss_failure(state, &mut fx),
        Input::OpenProfile(u) => profiles::open(state, u, &mut fx),
        Input::CloseProfile => {
            state.open_profile = None;
            state.open_direct_failed = None;
        }
        Input::ProfileLoadsDropped => profiles::loads_dropped(state, &mut fx),
        Input::Edit { id, text } => fx.push(Effect::CallEdit { id, text }),
        Input::Delete(id) => fx.push(Effect::CallDelete { id }),
        Input::DeleteFile(file) => {
            if state.caps.delete_files {
                fx.push(Effect::CallDeleteFile { file });
            }
        }
    }
    live_calls_logic::dnd_check(state, &mut fx);
    crate::members_logic::scan(state, &mut fx);
    fx
}

pub(crate) fn window<'a>(
    state: &'a mut WorkspaceState,
    c: &ConversationId,
) -> &'a mut MessageWindow {
    let cap = state.window_capacity;
    state
        .windows
        .entry(c.clone())
        .or_insert_with(|| MessageWindow::new(cap))
}

/// An external member that arrives without an organisation name keeps the one
/// already known for the same (still external) member.
fn keep_org(old: Option<&Member>, m: &mut Member) {
    if m.external
        && m.org.is_none()
        && let Some(old) = old
        && old.external
    {
        m.org = old.org.clone();
    }
}

fn bootstrapped(state: &mut WorkspaceState, mut b: Bootstrap, fx: &mut Vec<Effect>) {
    // Before the first bootstrap, what waits are the posts it must count.
    let early = match state.self_user {
        None => std::mem::take(&mut state.conversation_pending),
        Some(_) => Default::default(),
    };
    let mut listed = HashMap::new();
    let mut held_posts = Vec::new();
    state.self_user = Some(b.self_user);
    state.name = b.workspace_name;
    nominate_unlisted(state, &b.conversations, fx);
    // The bootstrap's thread counts are the provider's truth.
    state.thread_reads.clear();
    for c in &mut b.conversations {
        // A group the person closed stays closed across a restart: a bootstrap
        // that shows it open (providers may infer that for groups) has no
        // newer message than the held copy.
        if let Some(held) = state.conversations.get(&c.id)
            && c.kind == crate::model::ConversationKind::Group
            && c.is_open
            && !held.is_open
            && c.latest <= held.latest
        {
            c.is_open = false;
        }
        if !early.is_empty() {
            listed.insert(c.id.clone(), c.latest.clone());
        }
        // A post or a close newer than this answer wins over it; the held row
        // has the last of them.
        if let Some(open) = early.get(&c.id).and_then(|p| p.is_open(c.latest.as_ref())) {
            c.is_open = state.conversations.get(&c.id).map_or(open, |h| h.is_open);
        }
        if let Some(held) = state.conversations.get(&c.id) {
            let marked_here = state.read_marks.contains_key(&c.id);
            unread::keep_read_state(held, c, marked_here);
        }
        state.conversations.insert(c.id.clone(), c.clone());
    }
    if !early.is_empty() {
        held_posts = unread::count_early_posts(state, early, &listed, fx);
        // The stored rows say the same as the held ones.
        for c in &mut b.conversations {
            if let Some(held) = state.conversations.get(&c.id) {
                c.clone_from(held);
            }
        }
    }
    for m in &mut b.members {
        keep_org(state.members.get(&m.id), m);
        state.members.insert(m.id.clone(), m.clone());
    }
    fx.push(Effect::Persist(PersistOp::Conversations(b.conversations)));
    fx.push(Effect::Persist(PersistOp::Members(b.members)));
    fx.push(Effect::Changed(Changed::Conversations));
    fx.push(Effect::Changed(Changed::Members));
    // After the members: a notification names the author.
    unread::judge_early_posts(state, held_posts, fx);
    // Reads the provider offers, when it supports them.
    if state.caps.dnd {
        fx.push(Effect::Load(Load::Dnd));
    }
    if state.caps.notify_prefs {
        fx.push(Effect::Load(Load::NotifyPrefs));
    }
    crate::stars_logic::request(state, fx);
    if state.caps.scheduled_send {
        fx.push(Effect::Load(Load::Scheduled));
    }
    // The workspace's custom emoji, so reactions and text show images.
    if state.caps.custom_emoji {
        fx.push(Effect::FetchCustomEmoji);
    }
    // Slash commands of the workspace's apps.
    if state.caps.app_commands {
        fx.push(Effect::FetchAppCommands);
    }
    // User groups, for `@` completion and mentions of groups the user is in.
    if state.caps.user_groups {
        fx.push(Effect::FetchUserGroups);
    }
}

/// The most cached channels one bootstrap asks the provider about.
const MAX_GONE_CHECKS: usize = 32;

/// A cached channel the bootstrap listing lacks is only a candidate: the
/// listing may be partial (archived channels, shared or grid channels), so the
/// shell asks the provider about each one (`Effect::ConfirmGone`) and answers
/// with `Input::ConversationsGone` for the ones it confirms. Direct chats and
/// groups are never candidates (a closed one is not listed), nor are archived
/// channels or rows the user is not a member of. An empty listing is treated as
/// a failed one.
fn nominate_unlisted(
    state: &mut WorkspaceState,
    listed: &[crate::model::Conversation],
    fx: &mut Vec<Effect>,
) {
    use crate::model::ConversationKind::{Channel, PrivateChannel};
    let is_channel = |c: &crate::model::Conversation| matches!(c.kind, Channel | PrivateChannel);
    if !state.caps.conversation_lookup || !listed.iter().any(is_channel) {
        return;
    }
    state.gone_candidates.clear();
    let ids: std::collections::HashSet<&ConversationId> = listed.iter().map(|c| &c.id).collect();
    let mut candidates: Vec<&ConversationId> = state
        .conversations
        .values()
        .filter(|c| is_channel(c) && c.is_member && !c.is_archived && !ids.contains(&c.id))
        .map(|c| &c.id)
        .collect();
    // Channels asked about before (and kept) go last.
    candidates.sort_by_key(|c| state.gone_asked.contains(*c));
    let candidates: Vec<ConversationId> = candidates
        .into_iter()
        .take(MAX_GONE_CHECKS)
        .cloned()
        .collect();
    if candidates.is_empty() {
        return;
    }
    state.gone_candidates.extend(candidates.iter().cloned());
    state.gone_asked.extend(candidates.iter().cloned());
    fx.push(Effect::ConfirmGone(candidates));
}

/// Any sign the user still has a nominated channel withdraws the nomination:
/// a live event for it, a membership or metadata change, a join or create
/// result, a message sent to it, the user opening it (not `Input::Reopen` or
/// `Input::ReopenUnfocused`).
fn keep_nominated(state: &mut WorkspaceState, input: &Input) {
    if state.gone_candidates.is_empty() {
        return;
    }
    let mut touched: Vec<&ConversationId> = Vec::new();
    match input {
        Input::Provider(e) => match e {
            ProviderEvent::MessagePosted(m) | ProviderEvent::MessageUpdated(m) => {
                touched.push(&m.id.conversation)
            }
            ProviderEvent::MessageEdited { id, .. }
            | ProviderEvent::MessageDeleted(id)
            | ProviderEvent::ReactionChanged { id, .. }
            | ProviderEvent::PinChanged { id, .. } => touched.push(&id.conversation),
            ProviderEvent::ReadMarker { conversation, .. }
            | ProviderEvent::ConversationMemberChanged { conversation, .. }
            | ProviderEvent::BookmarksChanged(conversation) => touched.push(conversation),
            ProviderEvent::ConversationMetaChanged(m) => touched.push(&m.id),
            _ => {}
        },
        Input::CallFinished { call, result } => {
            if let ProviderCall::Admin(a) = call {
                touched.extend(a.conversation());
            }
            if let Ok(CallOutput::Conversation(c)) = result {
                touched.push(&c.id);
            }
        }
        Input::Send { conversation, .. }
        | Input::Open(conversation)
        | Input::OpenCovered(conversation)
        | Input::OpenUnfocused(conversation)
        | Input::Keep(conversation)
        | Input::ShowInPanes {
            entered: Some(conversation),
            ..
        } => touched.push(conversation),
        _ => {}
    }
    for c in touched {
        state.gone_candidates.remove(c);
    }
}

/// `Input::ConversationsGone`: the provider confirmed these channels are no
/// longer the user's. A channel with an unsent message or a local scheduled
/// send is kept, as is one the user has left since (it is handled as a leave).
fn conversations_gone(state: &mut WorkspaceState, ids: Vec<ConversationId>, fx: &mut Vec<Effect>) {
    let mut any = false;
    for id in ids {
        let held = state.conversations.get(&id).is_some_and(|c| c.is_member);
        let nominated = state.gone_candidates.remove(&id);
        if !nominated
            || !held
            || state.outbox.iter().any(|o| o.conversation == id)
            || state.local_schedules.iter().any(|l| l.conversation == id)
        {
            continue;
        }
        any = true;
        state.gone_asked.remove(&id);
        state.conversations.remove(&id);
        state.popout_markers.remove(&id);
        state.pane_markers.remove(&id);
        state.main_marker.take_if(|(held, _)| *held == id);
        state.windows.remove(&id);
        state.threads.retain(|k, _| k.conversation != id);
        state.thread_reads.retain(|k, _| k.conversation != id);
        state.conversation_pending.remove(&id);
        state.conversation_fetching.remove(&id);
        state.notify_prefs.remove(&id);
        state.local_notify_prefs.remove(&id);
        state.local_notify_extras.remove(&id);
        state.starred.remove(&id);
        state.previews_collapsed.remove(&id);
        state.previews_collapsed_touched.remove(&id);
        state.pins.remove(&id);
        state.bookmarks.remove(&id);
        state.live_calls.remove(&id);
        state.failed_catch_up.forget(&id);
        state.open_tops.remove(&id);
        if state.jump.as_ref().is_some_and(|j| j.conversation == id) {
            state.jump = None;
        }
        state.refetching.remove(&id);
        if state.opened.as_ref() == Some(&id) {
            state.opened = None;
        }
        fx.push(Effect::Persist(PersistOp::DeleteConversation(id)));
    }
    if any {
        fx.push(Effect::Changed(Changed::Conversations));
    }
}

fn preview(state: &mut WorkspaceState, mut c: crate::model::Conversation, fx: &mut Vec<Effect>) {
    if state.conversations.contains_key(&c.id) {
        return;
    }
    c.is_member = false;
    c.unread = false;
    c.mentions = 0;
    state.conversations.insert(c.id.clone(), c);
    fx.push(Effect::Changed(Changed::Conversations));
}

/// Load more: asks the page below the window's oldest row once, unless one is
/// in flight, nothing is held before it or no window is open.
fn load_older(state: &mut WorkspaceState, conversation: ConversationId, fx: &mut Vec<Effect>) {
    let Some(w) = state.windows.get(&conversation) else {
        return;
    };
    if !w.has_more_before() || state.loading_older.contains(&conversation) {
        return;
    }
    let Some(before) = w.older_anchor().cloned() else {
        return;
    };
    state.loading_older.insert(conversation.clone());
    fx.push(Effect::FetchOlder {
        conversation,
        before,
    });
}

/// An older page (`Input::OlderLoaded`): joined to the row the window asks
/// older pages below ([`crate::MessageWindow::older_anchor`]). If the window
/// moved since (a newest page with a hole replaced it, a live post pushed its
/// oldest row out, that row was deleted), the page does not touch it: the rows
/// stay in the store, the timeline is told (it may be waiting on this page) and
/// the page below the window's current oldest row is asked once, if there is
/// history before it. One ask per answer: the answer to that ask joins, or asks
/// again in turn; nothing asks without an answer.
fn older_loaded(
    state: &mut WorkspaceState,
    conversation: ConversationId,
    before: MessageTs,
    page: HistoryPage,
    fx: &mut Vec<Effect>,
) {
    let joins = state
        .windows
        .get(&conversation)
        .is_some_and(|w| w.older_anchor() == Some(&before));
    if joins {
        // Held by the window now: a kept copy of the message is no longer needed.
        for m in &page.messages {
            collections::forget(state, &m.id);
        }
        history_loaded(state, conversation, page, true, fx);
        return;
    }
    if !page.messages.is_empty() {
        fx.push(Effect::Persist(PersistOp::Messages {
            conversation: conversation.clone(),
            messages: page.messages,
        }));
    }
    let Some(w) = state.windows.get(&conversation) else {
        return;
    };
    let ask = w
        .has_more_before()
        .then(|| w.older_anchor().cloned())
        .flatten();
    fx.push(Effect::Changed(Changed::Timeline(conversation.clone())));
    if let Some(before) = ask {
        fx.push(Effect::FetchHistory {
            conversation,
            before: Some(before),
        });
    }
}

/// A page of history landed. A page that starts below the held rows is an
/// older one; any other is the newest page, which reconciles a window the
/// reconnect refetch or the store paint left unconfirmed. `older`: the page
/// was asked for below the oldest held row, so it is never the newest, empty
/// or not.
fn history_loaded(
    state: &mut WorkspaceState,
    conversation: ConversationId,
    page: HistoryPage,
    older: bool,
    fx: &mut Vec<Effect>,
) {
    // The reconnect refetch's answer is the newest page; an older page that
    // lands first (load more) leaves the flag for it. A window painted from
    // the store is reconciled by its first newest page, whichever fetch asked
    // for it. An empty page is the newest one when the window was painted
    // from the store.
    let asked = state.refetching.contains(&conversation);
    let newest = !older
        && state.windows.get(&conversation).is_some_and(|w| {
            !w.is_older_page(&page.messages) || (page.messages.is_empty() && w.is_painted())
        });
    let refetch = newest && asked;
    // Read before the page clears it.
    let seen = state
        .windows
        .get(&conversation)
        .filter(|_| refetch)
        .and_then(|w| w.stale_top().cloned());
    let painted = newest
        && state
            .windows
            .get(&conversation)
            .is_some_and(|w| w.is_painted());
    if refetch {
        state.refetching.remove(&conversation);
    }
    if newest && let Some(w) = state.windows.get_mut(&conversation) {
        w.set_stale(false);
    }
    if !older {
        state.open_tops.remove(&conversation);
    }
    if painted
        && state
            .windows
            .get(&conversation)
            .is_some_and(|w| !w.is_live())
    {
        // Scrolled up past the window's capacity before the server answered:
        // the newest page does not touch the rows above it, so it cannot
        // join them. The store keeps it; leaving for the newest messages
        // loads the window afresh.
        fx.push(Effect::Persist(newest_page(conversation, page)));
        return;
    }
    let emptied = painted && page.messages.is_empty() && !page.has_more;
    let hole = state
        .windows
        .get(&conversation)
        .filter(|_| newest && page.has_more)
        .and_then(|w| hole_below(w, &page.messages));
    if refetch || painted || hole.is_some() {
        if let Some((after, before)) = hole {
            // The page does not reach the kept rows: showing both would hide
            // a hole that scrolling up never crosses. Start from the page and
            // let the gap fill as the oldest held row is passed.
            let w = window(state, &conversation);
            let newest_page = page.messages.iter().map(|m| m.id.ts.clone()).max();
            // Unsent rows and posts newer than the page stay.
            let keep: Vec<Message> = w
                .messages()
                .iter()
                .filter(|m| {
                    m.state != DeliveryState::Delivered
                        || newest_page.as_ref().is_some_and(|n| m.id.ts > *n)
                })
                .cloned()
                .collect();
            w.replace(page.messages.clone(), None, true, false);
            for m in keep {
                w.insert(m);
            }
            let hole = crate::Gap {
                conversation: conversation.clone(),
                after,
                before: before.clone(),
            };
            // Scrolling up fills it, and so does a catch-up in flight that
            // started under it (`Input::CaughtUp`). No failed job is
            // remembered: a later reconnect would fetch the range again.
            let recorded = state
                .failed_catch_up
                .newer_stored(&conversation, &before)
                .unwrap_or(hole);
            fx.push(Effect::Persist(PersistOp::AddGap(recorded)));
        } else if emptied {
            let gone = state
                .windows
                .get(&conversation)
                .map(|w| w.painted_rows())
                .unwrap_or_default();
            for id in gone {
                forget_deleted(state, id, fx);
            }
        } else if let Some(w) = state.windows.get(&conversation) {
            for id in w.missing_from(&page.messages, page.has_more, seen.as_ref()) {
                forget_deleted(state, id, fx);
            }
        }
    }
    let w = window(state, &conversation);
    if painted {
        w.set_painted(false);
    }
    w.mark_loaded();
    let before = w.has_more_before();
    w.set_has_more_before(false);
    w.insert_page(&page.messages);
    let dropped = w.has_more_before();
    w.set_has_more_before(page.has_more || dropped || (before && page.messages.is_empty()));
    if newest && w.is_live() {
        w.confirm_stored(&page.messages, page.has_more);
    }
    if emptied {
        w.set_has_more_before(false);
    }
    w.note_load();
    // An older page joins the row it was asked below.
    fx.push(Effect::Persist(if older {
        PersistOp::Messages {
            conversation: conversation.clone(),
            messages: page.messages,
        }
    } else {
        newest_page(conversation.clone(), page)
    }));
    fx.push(Effect::Changed(Changed::Timeline(conversation.clone())));
    // The newest page under the focus is read, as after a jump to the latest.
    if !older {
        unread::maybe_mark_read(state, &conversation, fx);
    }
}

/// How the store keeps a newest page: with what lies under it, so older rows
/// it does not reach are not taken for its history.
fn newest_page(conversation: ConversationId, page: HistoryPage) -> PersistOp {
    PersistOp::Page {
        conversation,
        messages: page.messages,
        more_before: page.has_more,
        above: crate::Above::Live,
    }
}

/// The range a finished catch-up leaves whole: from its start (or its oldest
/// message when it left a gap of its own) to the newest message known. What
/// is newer than its answer came live or with a newest page, so only a job of
/// this connection (`current`) says that much; another reaches its own newest.
fn caught_up_range(
    state: &WorkspaceState,
    r: &sync::CatchUpResult,
    current: bool,
) -> Option<crate::Gap> {
    let (oldest, newest) = sync::page_span(&r.messages)?;
    let after = if r.gap.is_some() {
        oldest
    } else {
        r.after.clone()
    };
    let c = &r.conversation;
    let held = state.windows.get(c).filter(|w| w.is_live());
    let before = [
        held.and_then(|w| w.newest_delivered_ts()),
        state.conversations.get(c).and_then(|x| x.latest.as_ref()),
    ]
    .into_iter()
    .flatten()
    .filter(|_| current)
    .fold(newest, |top, t| top.max(t.clone()));
    (after < before).then(|| crate::Gap {
        conversation: c.clone(),
        after,
        before,
    })
}

/// After a reconnect: fetches the newest page of every conversation on
/// screen (the main view, the panes and the pop-outs) again, once each, so
/// edits, reactions and deletes from the offline gap land (the catch-up only
/// sees newer posts). The rest are fetched when shown (`refetch_stale`).
fn refetch_on_screen(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    let mut shown: Vec<ConversationId> = state
        .main_marker
        .iter()
        .map(|(c, _)| c)
        .chain(state.pane_markers.keys())
        .chain(&state.unfocused)
        .cloned()
        .collect();
    shown.sort_unstable();
    shown.dedup();
    for c in shown {
        refetch_stale(state, &c, fx);
    }
}

/// Fetches the newest page of `c` again when a reconnect left its window
/// stale. A window not loaded yet already has its first page owed, and
/// offline the next reconnect does it.
fn refetch_stale(state: &mut WorkspaceState, c: &ConversationId, fx: &mut Vec<Effect>) {
    if state.connection == Connection::Online
        && state
            .windows
            .get(c)
            .is_some_and(|w| w.is_stale() && w.is_loaded() && w.is_live())
    {
        start_refetch(state, c, fx);
    }
}

/// `Input::Refetch`: the newest page of `c` again, reconciling what its
/// window holds (one with no row, or a detached one, has nothing to
/// reconcile).
fn refetch(state: &mut WorkspaceState, c: &ConversationId, fx: &mut Vec<Effect>) {
    if state
        .windows
        .get(c)
        .is_some_and(|w| !w.is_empty() && w.is_live())
    {
        start_refetch(state, c, fx);
    }
}

fn start_refetch(state: &mut WorkspaceState, c: &ConversationId, fx: &mut Vec<Effect>) {
    state.refetching.insert(c.clone());
    fx.push(Effect::FetchHistory {
        conversation: c.clone(),
        before: None,
    });
}

/// `(newest row from the store, oldest row of the page)` when a newest page
/// starts above every row the store gave the window: the rows between are
/// unknown. A post that landed live since does not count.
fn hole_below(w: &crate::MessageWindow, page: &[Message]) -> Option<(MessageTs, MessageTs)> {
    let after = w
        .painted_top()
        .or_else(|| w.stored_top())
        .filter(|_| w.is_live())?
        .clone();
    let lo = page.iter().map(|m| &m.id.ts).min()?;
    (*lo > after).then(|| (after, lo.clone()))
}

/// `Input::ShowInPanes`: `beside` replaces what the panes without the focus
/// hold, and `entered` becomes the open conversation, read by nobody yet.
fn show_in_panes(
    state: &mut WorkspaceState,
    entered: Option<ConversationId>,
    beside: Vec<ConversationId>,
    fx: &mut Vec<Effect>,
) {
    // A pane restored at launch holds a conversation nothing has opened, so
    // its first page is owed too.
    let new: Vec<ConversationId> = beside
        .iter()
        .filter(|c| {
            state.opened.as_ref() != Some(*c)
                && !state.pane_markers.contains_key(*c)
                && state.conversations.contains_key(*c)
        })
        .cloned()
        .collect();
    let left = unread::hold_pane_markers(state, beside, entered.as_ref());
    for c in new {
        if unfetched(window(state, &c)) {
            fx.push(Effect::FetchHistory {
                conversation: c,
                before: None,
            });
        }
    }
    if let Some(c) = entered {
        unread::capture_entered_marker(state, &c, left);
        open_unread(state, &c, fx);
    }
}

fn open(state: &mut WorkspaceState, c: ConversationId, fx: &mut Vec<Effect>) {
    if let Some(ts) = open_unread(state, &c, fx) {
        unread::mark_read(state, c, ts, fx);
    }
}

/// Whether the first page of `w` is still to be asked for.
fn unfetched(w: &MessageWindow) -> bool {
    // A window can hold messages without ever having had a page: a send or
    // a live message to a conversation not opened yet creates it. Nothing
    // older is known then (`has_more_before` is off, so there is no load
    // more either), so the first page is still owed. A cache-painted window
    // (older rows flagged) and a detached one are left as they are.
    w.is_empty() || (!w.is_loaded() && !w.has_more_before() && w.is_live())
}

/// Opens `c` without reading it: what is opened last, its window held and its
/// first page asked for when it is still owed. Returns its newest message.
fn open_unread(
    state: &mut WorkspaceState,
    c: &ConversationId,
    fx: &mut Vec<Effect>,
) -> Option<MessageTs> {
    state.opened = Some(c.clone());
    collections::on_open(state, c, fx);
    profiles::on_open_direct(state, c, fx);
    let latest = state.conversations.get(c).and_then(|x| x.latest.clone());
    let w = window(state, c);
    let unfetched = unfetched(w);
    let newest = w.newest_ts().cloned().or(latest);
    crate::held::opened(state, c);
    if unfetched {
        fx.push(Effect::FetchHistory {
            conversation: c.clone(),
            before: None,
        });
    } else {
        refetch_stale(state, c, fx);
    }
    newest
}

/// A message gone for good (deleted live, or found missing from a refetched
/// page): reminders, unread counts, every held copy, collections and the
/// store all forget it.
fn forget_deleted(state: &mut WorkspaceState, id: MessageId, fx: &mut Vec<Effect>) {
    reminders_logic::message_changed(state, &id, None, fx);
    unread::on_deleted(state, &id, fx);
    if state
        .windows
        .get_mut(&id.conversation)
        .is_some_and(|w| w.remove(&id))
    {
        fx.push(Effect::Changed(Changed::Timeline(id.conversation.clone())));
    }
    // Open thread panels hold their own copies of replies and root.
    for (root, t) in state.threads.iter_mut() {
        if root.conversation != id.conversation {
            continue;
        }
        let mut changed = t.replies.remove(&id);
        if t.root.as_ref().is_some_and(|m| m.id == id) {
            t.root = None;
            changed = true;
        }
        if changed {
            fx.push(Effect::Changed(Changed::Thread(root.clone())));
        }
    }
    collections::forget(state, &id);
    fx.push(Effect::Persist(PersistOp::DeleteMessage(id)));
}

fn provider(state: &mut WorkspaceState, e: ProviderEvent, fx: &mut Vec<Effect>) {
    match e {
        ProviderEvent::Connected { reconnect } => {
            live_calls_logic::connected(state, reconnect, fx);
            state.connection = Connection::Online;
            fx.push(Effect::Changed(Changed::Connection));
            outbox_logic::flush(state, fx);
            if reconnect {
                state.reconnects += 1;
                for w in state.windows.values_mut() {
                    w.mark_unconfirmed();
                    w.set_stale(true);
                }
                state.collections.forget_failed();
                threads::refetch_open(state, fx);
                refetch_on_screen(state, fx);
                // Stars changed while offline sent no event.
                crate::stars_logic::request(state, fx);
                // Emoji changes made while offline sent no event.
                if state.caps.custom_emoji {
                    fx.push(Effect::FetchCustomEmoji);
                }
                if state.caps.app_commands {
                    fx.push(Effect::FetchAppCommands);
                }
            }
        }
        ProviderEvent::Disconnected => {
            state.refetching.clear();
            state.connection = Connection::Offline;
            fx.push(Effect::Changed(Changed::Connection));
            crate::typing::clear(state, fx);
        }
        ProviderEvent::SessionExpired => {
            state.session = Session::Expired;
            state.session_expires_at = None;
            fx.push(Effect::Changed(Changed::Session));
        }
        ProviderEvent::SessionExpiresAt(at) => {
            if state.session_expires_at != at {
                state.session_expires_at = at;
                fx.push(Effect::Changed(Changed::Session));
            }
        }
        // A private reply (an app's answer to a command): shown in the open
        // conversation, never stored, never unread, never notified.
        ProviderEvent::MessagePosted(m) if m.ephemeral => {
            let c = m.id.conversation.clone();
            if m.thread_root.is_none()
                && let Some(w) = state.windows.get_mut(&c).filter(|w| w.is_live())
            {
                w.insert(m);
                fx.push(Effect::Changed(Changed::Timeline(c)));
            }
        }
        ProviderEvent::MessagePosted(mut m) => {
            let c = m.id.conversation.clone();
            // Read before this copy is noted: the send's answer may have
            // settled it already.
            let settled = state.settled.contains(&m.id);
            if m.client_msg_id.is_none() {
                m.client_msg_id = outbox_logic::echo_of(state, &m);
            }
            if let Some(a) = &m.author {
                crate::typing::posted(state, &c, a, fx);
            }
            if let Some(cid) = &m.client_msg_id {
                outbox_logic::note_settled(state, &m.id);
                outbox_logic::on_echo(state, cid, fx);
            }
            let reply = m.thread_root.is_some();
            unread::delivered_again(state, &m.id);
            // A plain reply is never counted here, but it may still notify.
            if state.self_user.is_none() && reply && !m.broadcast {
                unread::hold_post(state, &m);
            }
            threads::deliver_reply(state, &m, false, settled, fx);
            // A plain reply stays in its thread; only a broadcast reaches
            // the channel (and its unread state).
            if !reply || m.broadcast {
                if let Some(w) = state.windows.get_mut(&c).filter(|w| w.is_live()) {
                    w.insert(m.clone());
                    fx.push(Effect::Changed(Changed::Timeline(c.clone())));
                }
                if let Some(conv) = state.conversations.get_mut(&c)
                    && (conv.latest.as_ref().is_none_or(|l| *l < m.id.ts) || !conv.is_open)
                {
                    conv.latest = Some(m.id.ts.clone());
                    // A new message reopens a closed direct conversation.
                    conv.is_open = true;
                    fx.push(Effect::Changed(Changed::Conversations));
                }
                unread::live_post(state, &m, fx);
                if let Some(g) = state.failed_catch_up.newer_stored(&c, &m.id.ts) {
                    fx.push(Effect::Persist(PersistOp::AddGap(g)));
                }
            }
            fx.push(Effect::MaybeNotify {
                conversation: c.clone(),
                message: m.id.clone(),
            });
            crate::jump::persist_posted(state, m, fx);
        }
        ProviderEvent::MessageEdited {
            id,
            text,
            plain,
            edited,
        } => {
            reminders_logic::message_changed(state, &id, Some(&plain), fx);
            message_events::edited(state, id, text, plain, edited, fx)
        }
        ProviderEvent::MessageDeleted(id) => forget_deleted(state, id, fx),
        ProviderEvent::ReactionChanged {
            id,
            emoji,
            user,
            added,
        } => reactions_logic::changed(state, id, emoji, user, added, fx),
        ProviderEvent::FormOpened(f) => crate::interact::opened(state, f, fx),
        ProviderEvent::FormUpdated(f) => crate::interact::updated(state, f, fx),
        ProviderEvent::CustomEmojiChanged => fx.push(Effect::FetchCustomEmoji),
        ProviderEvent::AppCommandsChanged => {
            if state.caps.app_commands {
                fx.push(Effect::FetchAppCommands);
            }
        }
        ProviderEvent::UserGroupChanged(g) => crate::user_groups::changed(state, g, fx),
        ProviderEvent::UserGroupDetailsChanged(mut g) => {
            g.is_member = state.user_groups.get(&g.id).is_some_and(|x| x.is_member);
            crate::user_groups::changed(state, g, fx)
        }
        ProviderEvent::UserGroupRemoved(id) => crate::user_groups::removed(state, &id, fx),
        ProviderEvent::UserGroupMembersChanged { id, added, removed } => {
            crate::user_groups::members_changed(state, &id, &added, &removed, fx)
        }
        ProviderEvent::ReadMarker { conversation, ts } => {
            unread::hold_marker(state, &conversation, &ts);
            if let Some(c) = state.conversations.get_mut(&conversation) {
                c.last_read = Some(ts.clone());
                unread::recompute(state, &conversation);
                fx.push(Effect::Changed(Changed::Conversations));
            }
            unread::store_marker(state, conversation, ts, fx);
        }
        ProviderEvent::ConversationMetaChanged(meta) => {
            crate::channel_admin::apply_meta(state, meta, fx);
        }
        ProviderEvent::ConversationMemberChanged {
            conversation,
            user,
            joined,
        } => crate::channel_admin::member_changed(state, conversation, user, joined, fx),
        ProviderEvent::MemberUpdated(mut m) => {
            profiles::member_updated(state, &mut m, fx);
            // An update that carries no picture (a bot announced from a message)
            // keeps the one already known.
            if let Some(old) = state.members.get(&m.id)
                && m.avatar.is_none()
            {
                m.avatar = old.avatar.clone();
            }
            keep_org(state.members.get(&m.id), &mut m);
            state.members.insert(m.id.clone(), m.clone());
            fx.push(Effect::Persist(PersistOp::Members(vec![m])));
            fx.push(Effect::Changed(Changed::Members));
        }
        ProviderEvent::Typing {
            conversation,
            user,
            thread,
        } => crate::typing::event(state, conversation, user, thread, fx),
        ProviderEvent::Presence { user, active } => presence_logic::event(state, user, active, fx),
        ProviderEvent::ScheduledChanged => scheduling::refetch(fx),
        ProviderEvent::RemindersChanged => reminders_logic::changed(state, fx),
        ProviderEvent::StarredChanged {
            conversation,
            starred,
        } => crate::stars_logic::event(state, conversation, starred, fx),
        ProviderEvent::DndChanged { user, status } => {
            let changed = state.dnd.get(&user) != Some(&status);
            state.dnd.insert(user, status);
            if changed {
                fx.push(Effect::Changed(Changed::Dnd));
            }
        }
        // A true snapshot, like `Loaded(NotifyPrefs)`: replaces the map, keeping
        // conversations with a write in flight.
        ProviderEvent::NotifyPrefsChanged(prefs) => {
            let r = Ok(Loaded::NotifyPrefs(prefs));
            dnd_logic::handle_loaded(state, &r, fx);
            unread::held_answer(state, &r, fx);
        }
        ProviderEvent::NotifyKeywordsChanged(keywords) => {
            if state.provider_keywords != keywords {
                state.provider_keywords = keywords;
                fx.push(Effect::Changed(Changed::NotifyPrefs));
            }
            unread::held_keywords(state, fx);
        }
        ProviderEvent::MessageUpdated(m) => {
            reminders_logic::message_changed(state, &m.id, Some(&m.plain), fx);
            message_events::updated(state, m, fx)
        }
        ProviderEvent::ThreadUpdated {
            root,
            reply_count,
            latest_reply,
            reply_users,
        } => {
            message_events::thread_updated(state, root, reply_count, latest_reply, reply_users, fx)
        }
        ProviderEvent::FileDeleted(f) => message_events::file_deleted(state, f, fx),
        ProviderEvent::FileChanged(f) => message_events::file_changed(state, f, fx),
        ProviderEvent::ThreadFollowChanged { root, followed } => {
            crate::thread_follow::provider_changed(state, root, followed, fx)
        }
        ProviderEvent::ThreadReadMarker { root, ts } => {
            unread::thread_read(state, &root, &ts, fx);
            collections::inbox_event(state, fx)
        }
        ProviderEvent::ThreadInboxChanged => collections::inbox_event(state, fx),
        ProviderEvent::ThreadMentionCounts(by) => unread::thread_mention_counts(state, by, fx),
        ProviderEvent::ProfileChanged(u) => profiles::changed(state, u, fx),
        ProviderEvent::LiveCallUpdated(h) => live_calls_logic::updated(state, h, fx),
        ProviderEvent::LiveCallEnded {
            conversation, id, ..
        } => live_calls_logic::ended(state, &conversation, &id, fx),
        ProviderEvent::LiveCallRing {
            conversation,
            live_call,
            from,
        } => live_calls_logic::ring(state, conversation, live_call, from, fx),
        ProviderEvent::LiveCallRingCancelled { conversation } => {
            live_calls_logic::cancelled(state, &conversation, fx)
        }
        ProviderEvent::InLiveCall { user, active } => {
            live_calls_logic::in_live_call(state, user, active, fx)
        }
        ProviderEvent::PinChanged { id, pinned } => collections::pin_event(state, id, pinned, fx),
        ProviderEvent::BookmarksChanged(c) => collections::bookmarks_event(state, c, fx),
        ProviderEvent::SavedChanged => collections::saved_event(state, fx),
        ProviderEvent::ActivityChanged(item) => collections::activity_event(state, item, fx),
        ProviderEvent::ActivityRemoved { key } => collections::activity_removed(state, &key, fx),
        ProviderEvent::WorkspaceRenamed { name } => {
            if state.name != name {
                state.name = name;
                fx.push(Effect::Changed(Changed::Conversations));
            }
        }
        // Sections are the host's own settings, not workspace state.
        ProviderEvent::SectionChanged(_) | ProviderEvent::DraftChanged { .. } => {}
    }
}
