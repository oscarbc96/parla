//! One generic effect pair for provider writes (`ProviderCall`) and reads
//! (`Load`); feature tasks add the reducer rules that consume the results.

use std::collections::HashMap;
use std::sync::Arc;

use crate::activity::ActivityItem;
use crate::ids::{ConversationId, MessageId, MessageTs, UserId};
use crate::live_call::{LiveCall, LiveCallId};
use crate::model::{Conversation, Member, Message};
use crate::people::{ConversationPrefs, DndStatus, PresenceSetting, Profile, Status};
use crate::reminder::{Reminder, ReminderId};
use crate::saved::{Bookmark, BookmarkId, InboxThread, Pin, SavedChange, SavedFilter, SavedItem};
use crate::schedule::ScheduledMessage;
use crate::search::Page;

#[derive(Clone, Debug)]
pub enum ProviderCall {
    Schedule {
        conversation: ConversationId,
        thread: Option<MessageTs>,
        text: Arc<str>,
        post_at: i64,
    },
    DeleteScheduled(ScheduledMessage),
    AddReminder {
        text: Arc<str>,
        when: Arc<str>,
        /// The time Parla read from `when` in the user's zone; `None` when it could not.
        due: Option<crate::Due>,
        user: Option<UserId>,
    },
    /// Move a provider reminder to `until` (unix seconds).
    SnoozeReminder {
        id: ReminderId,
        until: i64,
    },
    /// Remind about a message at `due` (unix seconds); `link` is what Parla
    /// knows of the message, kept when the provider's reminder lacks it.
    RemindMessage {
        message: crate::ids::MessageId,
        due: i64,
        link: crate::reminder::ReminderLink,
    },
    /// One of Parla's own reminders sent to the provider that keeps reminders
    /// now (`call` asks for it); the local row `from` goes only once the
    /// provider accepted.
    MigrateReminder {
        from: ReminderId,
        call: Box<ProviderCall>,
    },
    CompleteReminder(ReminderId),
    DeleteReminder(ReminderId),
    SetStatus(Option<Status>),
    /// Save changes to the own profile (`Capabilities::profile_edit`).
    SetProfile(crate::people::ProfileEdit),
    /// Set the own photo from a local image file (`Capabilities::profile_photo`).
    SetPhoto(std::path::PathBuf),
    RemovePhoto,
    SetPresence(PresenceSetting),
    /// Watch these people's presence (replaces the previous set).
    WatchPresence(Vec<UserId>),
    /// Open (or create) the direct message with a person.
    OpenDirect(UserId),
    /// Open (or create) the group conversation with these other people
    /// (sorted, deduplicated, the signed-in user left out).
    OpenGroup(Vec<UserId>),
    /// Hide a direct or group conversation.
    CloseConversation(ConversationId),
    Snooze(u32),
    EndSnooze,
    SetNotifyPrefs {
        conversation: ConversationId,
        prefs: ConversationPrefs,
    },
    DeclineLiveCall {
        conversation: ConversationId,
        id: LiveCallId,
    },
    InviteToLiveCall {
        conversation: ConversationId,
        id: LiveCallId,
        users: Vec<UserId>,
    },
    SetPinned {
        id: MessageId,
        pinned: bool,
    },
    UpdateSaved {
        id: MessageId,
        change: SavedChange,
    },
    SetSaved {
        id: MessageId,
        saved: bool,
    },
    /// Mark one activity feed item read (`Capabilities::activity`).
    MarkActivityRead(ActivityItem),
    AddBookmark {
        conversation: ConversationId,
        title: Arc<str>,
        link: Arc<str>,
    },
    EditBookmark {
        conversation: ConversationId,
        id: BookmarkId,
        title: Arc<str>,
        link: Arc<str>,
    },
    RemoveBookmark {
        conversation: ConversationId,
        id: BookmarkId,
    },
    SetThreadFollowed {
        root: MessageId,
        follow: bool,
        /// The user's read cursor in the thread (its newest delivered reply), when known.
        last_read: Option<MessageTs>,
    },
    /// Star or unstar a conversation on the provider too
    /// (`Capabilities::conversation_stars`).
    SetConversationStarred {
        conversation: ConversationId,
        starred: bool,
    },
    /// A me-message ("/me waves") in the conversation, when the provider has
    /// `Capabilities::me_messages`. No answer row: it arrives as a live event.
    SendMe {
        conversation: ConversationId,
        text: Arc<str>,
    },
    /// Forward a message to another conversation with an optional note, when
    /// the provider has `Capabilities::forward`. No answer row: it arrives as
    /// a live event.
    Forward {
        message: crate::ids::MessageId,
        to: ConversationId,
        note: Arc<str>,
    },
    /// An app's control was pressed or changed (`Capabilities::interactive_controls`).
    PressControl {
        message: MessageId,
        control: Arc<crate::rich::ControlRef>,
        input: crate::interact::ControlInput,
    },
    /// Submit the open form; answers `CallOutput::Form`.
    SubmitForm {
        form: crate::interact::FormId,
        values: Vec<crate::interact::FormValue>,
    },
    /// Run an app shortcut (`Capabilities::app_shortcuts`).
    RunShortcut {
        shortcut: Arc<crate::interact::AppShortcut>,
        conversation: ConversationId,
        message: Option<MessageId>,
    },
    /// Channel admin; `Create` and `Join` answer `CallOutput::Conversation`.
    Admin(crate::channel_admin::AdminCall),
}

#[derive(Clone, Debug)]
pub enum CallOutput {
    None,
    Scheduled(ScheduledMessage),
    Reminder(Reminder),
    Dnd(DndStatus),
    Bookmark(Bookmark),
    Conversation(Conversation),
    /// The app's answer to a submitted form.
    Form(crate::interact::FormOutcome),
    /// A channel invite or a live call invite, person by person.
    Invite(crate::channel_admin::InviteReport),
}

#[derive(Clone, Debug)]
pub enum Load {
    Scheduled,
    Reminders,
    Dnd,
    DndUsers(Vec<UserId>),
    NotifyPrefs,
    /// The conversations the provider has starred (`Capabilities::conversation_stars`).
    Starred,
    /// The apps' shortcuts (`Capabilities::app_shortcuts`).
    AppShortcuts,
    Profile(UserId),
    /// The editable custom profile fields of the workspace.
    ProfileFields,
    LiveCalls,
    Pins(ConversationId),
    Bookmarks(ConversationId),
    Saved {
        filter: SavedFilter,
        cursor: Option<Arc<str>>,
    },
    ThreadInbox {
        cursor: Option<Arc<str>>,
    },
    /// The activity feed, one page (`Capabilities::activity`).
    Activity {
        cursor: Option<Arc<str>>,
    },
    Message(MessageId),
    /// A conversation by id, for a live change to one not held yet.
    Conversation(ConversationId),
    /// Members by id, for authors the directory did not carry.
    Members(Vec<UserId>),
    /// Everyone in a conversation (all pages), when the channel details'
    /// Show all members asks for the list.
    ConversationMembers(ConversationId),
}

#[derive(Clone, Debug)]
pub enum Loaded {
    Scheduled(Vec<ScheduledMessage>),
    Reminders(Vec<Reminder>),
    Dnd(DndStatus),
    DndUsers(HashMap<UserId, DndStatus>),
    NotifyPrefs(HashMap<ConversationId, ConversationPrefs>),
    /// The provider's whole starred set.
    Starred(Vec<ConversationId>),
    AppShortcuts(Vec<crate::interact::AppShortcut>),
    Profile(Profile),
    ProfileFields(Vec<crate::people::ProfileFieldDef>),
    LiveCalls(Vec<LiveCall>),
    Pins(ConversationId, Vec<Pin>),
    Bookmarks(ConversationId, Vec<Bookmark>),
    /// A page of the tab `SavedFilter`.
    Saved(SavedFilter, Page<SavedItem>),
    ThreadInbox(Page<InboxThread>),
    /// A page of the activity feed, newest first.
    Activity(Page<ActivityItem>),
    Message(Message),
    /// A conversation by id; `None` fields are unknown, not empty.
    Conversation(Conversation),
    /// The ids asked for and the members found (ids not found are absent).
    Members {
        asked: Vec<UserId>,
        found: Vec<Member>,
    },
    /// A conversation's whole member list, in the provider's order.
    ConversationMembers {
        conversation: ConversationId,
        members: Vec<UserId>,
    },
}
