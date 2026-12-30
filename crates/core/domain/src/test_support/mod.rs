//! Test support for core crates: shared builders and an in-memory
//! [`ChatProvider`]. Compiled only with the `test-support` feature.

pub mod demo;
pub mod fixture;

mod catalog;
mod text_search;
pub use catalog::fake_catalog;

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use futures::StreamExt;
use futures::channel::mpsc;
use futures::future::{BoxFuture, ready};
use futures::stream::BoxStream;
use settings::{ProviderId, WorkspaceKey};

use crate::{
    AccountInfo, ActivityItem, Bookmark, BookmarkId, CallSurface, ContentEncoder, InboxThread,
    LiveCall, LiveCallId, MediaCapability, NativeCallJoin, Pin, PlainEncoder, RelayCallJoin,
    RelayTransport, RelayTransportKind, SavedChange, SavedFilter, SavedItem, SecretText,
};
use crate::{
    Bootstrap, Capabilities, ChatProvider, ClientMsgId, ContentParser, Conversation,
    ConversationCounts, ConversationId, ConversationKind, CustomEmoji, EmojiRef, ExtCodec,
    HistoryPage, Member, Message, MessageId, MessageTs, NoExtCodec, PlainParser, ProviderError,
    ProviderEvent, ProviderFactory, RemoteUrl, Upload, UserId,
};
use crate::{
    ConversationPrefs, DndStatus, FileHit, FileId, MessageHit, Page, PresenceSetting, Profile,
    Reminder, ReminderId, ScheduleId, ScheduledMessage, SearchQuery, Status,
};

// ---- builders ----------------------------------------------------------

/// A sample list: Task, Owner, Due, Status, Done, Estimate and Link columns
/// and six rows with varied values, some empty.
pub fn sample_list(id: &str) -> crate::ListDoc {
    use crate::{ChoiceTone, ColumnKind, ColumnRole, ListCell, ListColumn, ListDoc, ListRow};
    let col = |id: &str, name: &str, kind| ListColumn {
        id: Arc::from(id),
        name: Arc::from(name),
        kind,
        role: ColumnRole::Plain,
        tones: Vec::new(),
    };
    let t = |s: &str| ListCell::Text(Arc::from(s));
    let d = |s: &str| ListCell::Date(Arc::from(s));
    let c = |s: &[&str]| ListCell::Choices(s.iter().map(|x| Arc::from(*x)).collect());
    let l = |s: &str| ListCell::Links(vec![Arc::from(s)]);
    let p = |u: &[&str]| ListCell::People(u.iter().map(|x| uid(x)).collect());
    let row = |i: u32, cells: Vec<ListCell>| ListRow {
        id: Arc::from(format!("R{i}")),
        cells,
    };
    ListDoc {
        id: FileId(Arc::from(id)),
        title: Arc::from("Launch tasks"),
        columns: vec![
            col("c1", "Task", ColumnKind::Text),
            col("c2", "Owner", ColumnKind::People),
            ListColumn {
                role: ColumnRole::Due,
                ..col("c3", "Due", ColumnKind::Date)
            },
            ListColumn {
                tones: vec![
                    (Arc::from("In progress"), ChoiceTone::Info),
                    (Arc::from("Done"), ChoiceTone::Success),
                    (Arc::from("Blocked"), ChoiceTone::Danger),
                    (Arc::from("Urgent"), ChoiceTone::Warning),
                ],
                ..col("c4", "Status", ColumnKind::Choice)
            },
            ListColumn {
                role: ColumnRole::Done,
                ..col("c5", "Done", ColumnKind::Checkbox)
            },
            col("c6", "Estimate", ColumnKind::Number),
            col("c7", "Link", ColumnKind::Link),
        ],
        rows: vec![
            row(
                1,
                vec![
                    t("Write docs"),
                    p(&["U1"]),
                    d("2026-03-04"),
                    c(&["In progress"]),
                    ListCell::Check(false),
                    ListCell::Number(3.0),
                    l("https://example.test/docs"),
                ],
            ),
            row(
                2,
                vec![
                    t("Ship beta"),
                    p(&["U2"]),
                    d("2026-02-01"),
                    c(&["Done"]),
                    ListCell::Check(true),
                    ListCell::Number(12.5),
                    ListCell::Empty,
                ],
            ),
            row(
                3,
                vec![
                    t("alpha review"),
                    p(&["U1", "U2"]),
                    ListCell::Empty,
                    c(&["Blocked", "Urgent"]),
                    ListCell::Check(false),
                    ListCell::Number(8.0),
                    l("https://example.test/review"),
                ],
            ),
            row(
                4,
                vec![
                    t("Fix login"),
                    ListCell::Empty,
                    d("2026-01-15"),
                    ListCell::Empty,
                    ListCell::Check(true),
                    ListCell::Empty,
                    ListCell::Empty,
                ],
            ),
            row(5, vec![t("Plan retro"), p(&["U2"]), d("2026-04-10")]),
            row(
                6,
                vec![
                    ListCell::Empty,
                    ListCell::Empty,
                    ListCell::Empty,
                    c(&["Done"]),
                    ListCell::Check(false),
                    ListCell::Number(1.0),
                    ListCell::Empty,
                ],
            ),
        ],
        channels: Vec::new(),
        web_url: Some(Arc::from("https://example.test/lists/launch")),
        truncated: false,
    }
}

/// A canvas with every block the reader shows: heading, a paragraph with
/// bold, link and mention, bullet and ordered lists, two checklist items
/// (the second checked), a quote, code and a divider.
pub fn sample_canvas(id: &str) -> crate::Canvas {
    use crate::{Block, Inline, ListStyle, RichText, Style};
    let t = |s: &str| Inline::Text {
        text: s.into(),
        style: Style::default(),
    };
    let bold = |s: &str| Inline::Text {
        text: s.into(),
        style: Style {
            bold: true,
            ..Style::default()
        },
    };
    let check = |label: &str, checked: bool| Block::List {
        style: ListStyle::Check { checked },
        indent: 0,
        items: vec![vec![t(label)]],
    };
    let blocks = vec![
        Block::Heading(vec![t("Getting started")]),
        Block::Paragraph(vec![
            t("Read the "),
            bold("rules"),
            t(" at "),
            Inline::Link {
                url: "https://example.test/rules".into(),
                label: Some("the wiki".into()),
                style: Style::default(),
            },
            t(", ask "),
            Inline::User {
                id: UserId("U1".into()),
                label: Some("ana".into()),
            },
            t(" in "),
            Inline::Conversation {
                id: ConversationId("C1".into()),
                label: Some("general".into()),
            },
            t("."),
        ]),
        Block::List {
            style: ListStyle::Bullet,
            indent: 0,
            items: vec![vec![t("First point")], vec![t("Second point")]],
        },
        Block::List {
            style: ListStyle::Ordered { start: 1 },
            indent: 0,
            items: vec![vec![t("Step one")], vec![t("Step two")]],
        },
        check("Write the draft", false),
        check("Review the draft", true),
        Block::Quote(vec![Block::Paragraph(vec![t("Ship small, ship often.")])]),
        Block::Code {
            lang: None,
            text: "cargo build".into(),
            links: Default::default(),
        },
        Block::Divider,
        Block::Paragraph(vec![t("The end.")]),
    ];
    crate::Canvas {
        id: crate::FileId(id.into()),
        title: "Team handbook".into(),
        body: RichText {
            blocks: blocks.into(),
        },
        web_url: Some(format!("https://example.test/docs/{id}").into()),
    }
}

pub fn cid(s: &str) -> ConversationId {
    ConversationId(Arc::from(s))
}

pub fn uid(s: &str) -> UserId {
    UserId(Arc::from(s))
}

pub fn ts(s: &str) -> MessageTs {
    MessageTs(Arc::from(s))
}

pub fn mid(c: &str, t: &str) -> MessageId {
    MessageId {
        conversation: cid(c),
        ts: ts(t),
    }
}

pub fn cmid(s: &str) -> ClientMsgId {
    ClientMsgId(Arc::from(s))
}

/// A delivered message by user `u2` in conversation `c` at `t`.
pub fn msg(c: &str, t: &str, text: &str) -> Message {
    Message::new(mid(c, t), Some(uid("u2")), Arc::from(text))
}

/// A joined public channel with no unread state.
pub fn conv(id: &str, name: &str) -> Conversation {
    Conversation {
        id: cid(id),
        kind: ConversationKind::Channel,
        name: Arc::from(name),
        peer: None,
        is_member: true,
        is_archived: false,
        is_open: true,
        is_muted: false,
        last_read: None,
        latest: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
        participants: Arc::from([]),
        member_ids: Arc::from([]),
        topic: Default::default(),
        member_count: None,
        purpose: Default::default(),
        external: false,
        ext: Default::default(),
    }
}

/// A human, active member whose real name equals the display name.
pub fn member(id: &str, name: &str) -> Member {
    Member {
        id: uid(id),
        display_name: Arc::from(name),
        real_name: Arc::from(name),
        handle: Arc::from(""),
        is_bot: false,
        deleted: false,
        status: None,
        title: None,
        tz: None,
        avatar: None,
        external: false,
        org: None,
        details: None,
        ext: Default::default(),
    }
}

/// A joined channel shared with people from another organisation.
pub fn external_conv(id: &str, name: &str) -> Conversation {
    Conversation {
        external: true,
        ..conv(id, name)
    }
}

/// A person from another organisation; `org` is its name when known.
pub fn external_member(id: &str, name: &str, org: Option<&str>) -> Member {
    Member {
        external: true,
        org: org.map(Arc::from),
        ..member(id, name)
    }
}

// ---- FakeProvider ------------------------------------------------------

/// Provider operations that can have errors injected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Bootstrap,
    History,
    Send,
    Edit,
    Delete,
    MarkRead,
    HistoryBetween,
    Replies,
    Reply,
    React,
    MarkThreadRead,
    Counts,
    CustomEmoji,
    AppCommands,
    RunAppCommand,
    Fetch,
    Download,
    Upload,
    SearchMessages,
    SearchFiles,
    ListFiles,
    SearchPeople,
    SearchConversations,
    Schedule,
    Scheduled,
    DeleteScheduled,
    Reminders,
    Drafts,
    PutDraft,
    AddReminder,
    SnoozeReminder,
    RemindMessage,
    CompleteReminder,
    DeleteReminder,
    Profile,
    SetStatus,
    ProfileFields,
    SetProfile,
    SetPhoto,
    RemovePhoto,
    SetPresence,
    WatchPresence,
    OpenDirect,
    OpenGroup,
    CloseConversation,
    SendMe,
    PressControl,
    SubmitForm,
    AppShortcuts,
    RunShortcut,
    DeleteFile,
    Forward,
    Dnd,
    DndUsers,
    Snooze,
    EndSnooze,
    NotifyPrefs,
    SetNotifyPrefs,
    UserGroups,
    Starred,
    LiveCalls,
    DeclineLiveCall,
    InviteToLiveCall,
    CallSurface,
    NativeCallJoin,
    NativeCallStart,
    RelayCallJoin,
    SetCallMedia,
    /// Every webinar call (`start_webinar` ... `call_guest_link`).
    Webinar,
    LeaveLiveCall,
    Message,
    Conversation,
    Members,
    Pins,
    SetPinned,
    Bookmarks,
    AddBookmark,
    EditBookmark,
    RemoveBookmark,
    Saved,
    SetSaved,
    UpdateSaved,
    Activity,
    MarkActivityRead,
    ThreadInbox,
    SetThreadFollowed,
    /// Every channel admin write (`create_channel` ... `invite`).
    Admin,
    BrowseChannels,
    /// Every sidebar section read or write.
    Sections,
    /// Only the answer of `create_section` can be held with this (errors
    /// still use [`Op::Sections`]): the create is in flight until released.
    SectionCreate,
}

/// An outgoing call the fake accepted (failed calls are not recorded).
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    ReconnectNow,
    Suspend,
    /// `ChatProvider::drafts` (the provider's drafts were listed).
    ListDrafts,
    /// `ChatProvider::put_draft`.
    PutDraft {
        key: crate::DraftKey,
        text: Option<String>,
        edited: i64,
    },
    /// `ChatProvider::typing`.
    Typing {
        conversation: ConversationId,
        thread: Option<MessageTs>,
    },
    Send {
        conversation: ConversationId,
        text: String,
        thread: Option<MessageTs>,
        id: ClientMsgId,
    },
    Edit {
        id: MessageId,
        text: String,
    },
    Delete(MessageId),
    MarkRead {
        conversation: ConversationId,
        ts: MessageTs,
    },
    Reply {
        conversation: ConversationId,
        root: MessageTs,
        text: String,
        broadcast: bool,
        id: ClientMsgId,
    },
    React {
        id: MessageId,
        emoji: EmojiRef,
        add: bool,
    },
    MarkThreadRead {
        conversation: ConversationId,
        root: MessageTs,
        ts: MessageTs,
    },
    Fetch(RemoteUrl),
    HistoryBetween {
        conversation: ConversationId,
        after: MessageTs,
        before: Option<MessageTs>,
    },
    Download {
        url: RemoteUrl,
        dest: PathBuf,
    },
    Upload {
        conversation: ConversationId,
        thread: Option<MessageTs>,
        files: Vec<Upload>,
        text: Option<String>,
        id: ClientMsgId,
    },
    Schedule {
        conversation: ConversationId,
        thread: Option<MessageTs>,
        text: String,
        post_at: i64,
    },
    DeleteScheduled(ScheduleId),
    AddReminder {
        text: String,
        when: String,
        due: Option<crate::Due>,
        user: Option<UserId>,
    },
    SnoozeReminder {
        id: ReminderId,
        until: i64,
    },
    RemindMessage {
        id: MessageId,
        due: i64,
    },
    CompleteReminder(ReminderId),
    DeleteReminder(ReminderId),
    SetStatus(Option<Status>),
    SetProfile(crate::ProfileEdit),
    SetPhoto(std::path::PathBuf),
    RemovePhoto,
    SetPresence(PresenceSetting),
    WatchPresence(Vec<UserId>),
    OpenDirect(UserId),
    /// An app command run (`run_app_command`).
    AppCommand {
        conversation: ConversationId,
        thread: Option<MessageTs>,
        /// Boxed so the variant does not grow every recorded `Call`.
        cmd: Box<crate::AppCommand>,
        text: Arc<str>,
    },
    OpenGroup(Vec<UserId>),
    CloseConversation(ConversationId),
    /// A control pressed or changed (`press_control`).
    PressControl {
        message: MessageId,
        control: Box<crate::ControlRef>,
        input: Box<crate::ControlInput>,
    },
    /// A form submitted (`submit_form`).
    SubmitForm {
        form: crate::FormId,
        values: Vec<crate::FormValue>,
    },
    /// A shortcut run (`run_shortcut`).
    RunShortcut {
        shortcut: Box<crate::AppShortcut>,
        conversation: ConversationId,
        message: Option<MessageId>,
    },
    /// A me-message (`send_me`).
    SendMe {
        conversation: ConversationId,
        text: Arc<str>,
    },
    /// A file deletion (`delete_file`).
    DeleteFile(FileId),
    /// A forwarded message (`forward`).
    Forward {
        message: MessageId,
        to: ConversationId,
        note: Arc<str>,
    },
    /// A channel admin write (`create_channel` ... `invite`).
    Admin(crate::AdminCall),
    /// A channel browser page for this query.
    BrowseChannels(String),
    SetConversationStarred {
        conversation: ConversationId,
        starred: bool,
    },
    CreateSection {
        name: String,
        before: Option<crate::RemoteSectionId>,
    },
    RenameSection {
        id: crate::RemoteSectionId,
        name: String,
    },
    MoveSection {
        id: crate::RemoteSectionId,
        before: Option<crate::RemoteSectionId>,
    },
    DeleteSection(crate::RemoteSectionId),
    MoveSectionConversation {
        conversation: ConversationId,
        from: Option<crate::RemoteSectionId>,
        to: Option<crate::RemoteSectionId>,
    },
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
    CallSurface(ConversationId),
    NativeCallJoin(ConversationId),
    NativeCallStart(ConversationId),
    RelayCallJoin(ConversationId),
    SetCallMedia {
        conversation: ConversationId,
        call: String,
        media: crate::CallMedia,
        on: bool,
    },
    StartWebinar {
        conversation: ConversationId,
        start: crate::WebinarStart,
    },
    SetCallRole {
        call: String,
        user: String,
        role: crate::CallRole,
    },
    CallAttendees {
        call: String,
        cursor: Option<String>,
    },
    SetCallHand {
        call: String,
        up: bool,
    },
    CallReaction {
        call: String,
        emoji: String,
    },
    PostCallQuestion {
        call: String,
        text: String,
        anonymous: bool,
    },
    CallQuestions(String),
    VoteCallQuestion {
        call: String,
        question: String,
        on: bool,
    },
    SetCallQuestionState {
        call: String,
        question: String,
        state: crate::CallQuestionState,
    },
    DeleteCallQuestion {
        call: String,
        question: String,
    },
    RemoveCallParticipant {
        call: String,
        user: String,
    },
    CallGuestLink(String),
    LeaveLiveCall(ConversationId),
    SetPinned {
        id: MessageId,
        pinned: bool,
    },
    AddBookmark {
        conversation: ConversationId,
        title: String,
        link: String,
    },
    EditBookmark {
        conversation: ConversationId,
        id: BookmarkId,
        title: String,
        link: String,
    },
    RemoveBookmark {
        conversation: ConversationId,
        id: BookmarkId,
    },
    UpdateSaved {
        id: MessageId,
        change: SavedChange,
    },
    SetSaved {
        id: MessageId,
        saved: bool,
    },
    /// `ChatProvider::mark_activity_read`: the feed item's key.
    MarkActivityRead {
        key: Arc<str>,
    },
    SetThreadFollowed {
        root: MessageId,
        follow: bool,
    },
    Members(Vec<UserId>),
}

/// Scripted history per conversation. A conversation can be scripted lazily
/// ([`FakeProvider::add_lazy_messages`]): its messages are generated the first
/// time anything reads or changes them, like a server that only builds a page
/// when one is asked for. A large fixture then costs memory only for the
/// conversations a scenario actually opens. A generated one
/// ([`FakeProvider::add_generated_messages`]) keeps nothing between reads until
/// it is changed, so a memory scenario measures the app and not this server.
#[derive(Default)]
struct History(HashMap<ConversationId, Slot>);

type Generator = Box<dyn FnOnce() -> Vec<Message> + Send>;
type Regenerator = Box<dyn Fn() -> Vec<Message> + Send>;

#[derive(Default)]
struct Slot {
    generate: std::cell::RefCell<Option<Generator>>,
    /// Builds the messages again for every read; `None` once they are changed.
    regenerate: Option<Regenerator>,
    items: std::cell::OnceCell<Vec<Message>>,
}

impl Slot {
    fn force(&self) -> &Vec<Message> {
        self.items.get_or_init(|| {
            let generate = self.generate.borrow_mut().take();
            generate.map(|g| g()).unwrap_or_default()
        })
    }

    fn read(&self) -> Cow<'_, [Message]> {
        match &self.regenerate {
            Some(g) => Cow::Owned(g()),
            None => Cow::Borrowed(self.force()),
        }
    }

    fn edit(&mut self) -> &mut Vec<Message> {
        if let Some(g) = self.regenerate.take() {
            self.items = g().into();
        }
        self.force();
        self.items.get_mut().expect("forced above")
    }
}

impl History {
    fn get(&self, c: &ConversationId) -> Option<Cow<'_, [Message]>> {
        self.0.get(c).map(Slot::read)
    }

    fn get_mut(&mut self, c: &ConversationId) -> Option<&mut Vec<Message>> {
        self.0.get_mut(c).map(Slot::edit)
    }

    fn entry_or_default(&mut self, c: &ConversationId) -> &mut Vec<Message> {
        self.0.entry(c.clone()).or_default().edit()
    }
}

fn unknown_section(id: &crate::RemoteSectionId) -> ProviderError {
    ProviderError::Other(format!("unknown section {}", id.0))
}

type SurfaceFactory = Arc<dyn Fn() -> Result<CallSurface, ProviderError> + Send + Sync>;

#[derive(Default)]
struct Inner {
    /// The provider's drafts (`drafts`).
    remote_drafts: Vec<crate::RemoteDraft>,
    /// What `app_shortcuts` answers.
    app_shortcuts: Vec<crate::AppShortcut>,
    /// What `submit_form` answers (`Closed` when unset).
    form_outcome: Option<crate::FormOutcome>,
    /// The user's own sections (`sidebar_sections`), in order.
    sections: Vec<crate::RemoteSection>,
    /// How many section calls were attempted, with or without the capability.
    section_attempts: u32,
    /// Counter for the ids `create_section` hands out (`S1`, `S2`, ...).
    next_section: u32,
    /// Every section write is echoed to the event streams as the
    /// `SectionChanged` a real provider sends for it.
    section_echo: bool,
    /// Cameras or screens a call has no room for (`set_call_media` says Full).
    call_media_full: std::collections::HashSet<crate::CallMedia>,
    /// Channel members for `conversation_members` and `invite`.
    channel_members: HashMap<ConversationId, Vec<UserId>>,
    /// The M3 calls panic when polled outside a Tokio runtime, as a real
    /// provider's I/O does (see [`FakeProvider::set_needs_runtime`]).
    needs_runtime: bool,
    /// Bootstraps that never answer (see [`FakeProvider::hang_bootstrap`]).
    hang_bootstrap: bool,
    /// `open_direct` answers without membership (see
    /// [`FakeProvider::open_direct_without_membership`]).
    direct_not_member: bool,
    /// Conversations the bootstrap leaves out though the provider has them.
    hidden_from_bootstrap: Vec<ConversationId>,
    self_user: Option<UserId>,
    name: Arc<str>,
    conversations: Vec<Conversation>,
    members: Vec<Member>,
    /// Known to `members()` lookups only, not part of the bootstrap.
    lookup_members: Vec<Member>,
    /// Per conversation, ascending by timestamp.
    messages: History,
    calls: Vec<Call>,
    /// Every provider request, accepted or not (perf counters).
    requests: u64,
    errors: HashMap<Op, VecDeque<ProviderError>>,
    /// Calls of an op to let through before its queued errors apply.
    skip_errors: HashMap<Op, u32>,
    /// Ops whose answers wait for [`FakeProvider::release`].
    held: std::collections::HashSet<Op>,
    waiting: Vec<futures::channel::oneshot::Sender<()>>,
    subscribers: Vec<mpsc::UnboundedSender<ProviderEvent>>,
    /// Events pushed before anyone subscribed; the first subscriber gets them.
    backlog: Vec<ProviderEvent>,
    /// The timestamp of the last message sent.
    last_sent: Option<MessageTs>,
    counts: Option<Vec<ConversationCounts>>,
    emoji: Vec<CustomEmoji>,
    lists: HashMap<FileId, crate::ListDoc>,
    list_too_large: bool,
    app_commands: Vec<crate::AppCommand>,
    /// The failure `run_app_command` answers while set (`None`: it succeeds).
    app_command_error: Option<crate::AppCommandError>,
    user_groups: Vec<crate::UserGroup>,
    user_group_members: HashMap<String, Vec<UserId>>,
    canvases: HashMap<crate::FileId, crate::Canvas>,
    canvas_too_large: bool,
    conversation_canvases: HashMap<ConversationId, crate::FileId>,
    files: HashMap<RemoteUrl, Vec<u8>>,
    message_hits: Vec<MessageHit>,
    /// Searches read the messages held, each through this, instead of answering
    /// `message_hits`.
    text_search: Option<fn(&str) -> String>,
    file_hits: Vec<FileHit>,
    workspace_files: Vec<FileHit>,
    scheduled: Vec<ScheduledMessage>,
    reminders: Vec<Reminder>,
    profiles: HashMap<UserId, Profile>,
    dnd: DndStatus,
    dnd_users: HashMap<UserId, DndStatus>,
    notify_prefs: HashMap<ConversationId, ConversationPrefs>,
    starred: Vec<ConversationId>,
    live_calls: Vec<LiveCall>,
    /// The role a relay join answers with (`Panelist` by default).
    relay_role: crate::CallRole,
    /// The webinar joins' signal streams (`push_call_signal`).
    call_signals: Vec<mpsc::UnboundedSender<crate::CallSignal>>,
    /// The attendee list's pages, from the first (`call_attendees`).
    attendee_pages: Vec<crate::CallAttendeePage>,
    /// What `call_questions` answers.
    questions: Vec<crate::CallQuestion>,
    surface: Option<SurfaceFactory>,
    /// What `native_call_join` allows for cameras and screen shares.
    native_media: Option<(MediaCapability, MediaCapability)>,
    /// The meeting `native_call_join` answers with instead of its own.
    native_meeting: Option<String>,
    /// `native_call_join` answers without a gesture codec.
    native_no_gestures: bool,
    pins: HashMap<ConversationId, Vec<Pin>>,
    bookmarks: HashMap<ConversationId, Vec<Bookmark>>,
    saved: Vec<SavedItem>,
    activity: Vec<ActivityItem>,
    inbox: Vec<InboxThread>,
    next_id: u64,
    web_origin: Option<String>,
}

impl Inner {
    /// The signals of one webinar join, fed by `push_call_signal`.
    fn signals(&mut self) -> crate::CallSignals {
        let (tx, rx) = mpsc::unbounded();
        self.call_signals.push(tx);
        crate::CallSignals(rx.boxed())
    }
}

/// The fake's channel name rule: lowercase, spaces become hyphens, only
/// letters, digits, `-` and `_`.
pub fn fake_channel_name(typed: &str) -> crate::ChannelName {
    let name: String = typed
        .trim()
        .chars()
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .flat_map(char::to_lowercase)
        .collect();
    let problem = if name.is_empty() {
        Some(crate::NameProblem::Empty)
    } else if !name
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    {
        Some(crate::NameProblem::Characters)
    } else {
        None
    };
    crate::ChannelName { name, problem }
}

/// In-memory [`ChatProvider`]: scripted data, recorded outgoing calls, a
/// pushable event stream and injectable errors. Provider id is `"fake"`.
pub struct FakeProvider {
    key: WorkspaceKey,
    caps: Capabilities,
    /// `history` leaves out thread replies that were not also sent to the
    /// conversation.
    threaded_history: bool,
    inner: Mutex<Inner>,
}

impl FakeProvider {
    pub fn new(workspace_id: &str, self_user: UserId) -> Self {
        Self {
            key: WorkspaceKey::new("fake", workspace_id),
            caps: Capabilities::default(),
            threaded_history: false,
            inner: Mutex::new(Inner {
                self_user: Some(self_user),
                name: Arc::from("Fake Workspace"),
                // Sent messages get timestamps after this unless scripted later.
                last_sent: Some(MessageTs(Arc::from("1000000000.000000"))),
                ..Default::default()
            }),
        }
    }

    /// Adds a list document the fake answers `list` with.
    pub fn with_list(self, list: crate::ListDoc) -> Self {
        self.add_list(list);
        self
    }

    pub fn add_list(&self, list: crate::ListDoc) {
        self.lock().lists.insert(list.id.clone(), list);
    }

    /// Makes `list` answer `ProviderError::TooLarge`.
    pub fn with_list_too_large(self) -> Self {
        self.lock().list_too_large = true;
        self
    }

    pub fn with_capabilities(mut self, caps: Capabilities) -> Self {
        self.caps = caps;
        self
    }

    /// Makes `history` leave out thread replies that were not also sent to the
    /// conversation, as a real provider does. By default it returns them all.
    pub fn with_threaded_history(mut self) -> Self {
        self.threaded_history = true;
        self
    }

    /// Makes `search_messages` look the query up in the messages held (sent ones
    /// too) instead of answering the scripted hits. `readable` turns a message's
    /// text into what a reader sees: that is what is searched and shown.
    pub fn with_text_search(self, readable: fn(&str) -> String) -> Self {
        self.lock().text_search = Some(readable);
        self
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("fake provider lock")
    }

    /// Makes turning `media` on answer `Full` (the call has as many as it
    /// takes), or allowed again.
    pub fn set_call_media_full(&self, media: crate::CallMedia, full: bool) {
        let mut g = self.lock();
        if full {
            g.call_media_full.insert(media);
        } else {
            g.call_media_full.remove(&media);
        }
    }

    /// The role a relay join answers with (a webinar's attendee); any role
    /// but a meeting's panelist makes the join a webinar's, with signals.
    pub fn set_relay_role(&self, role: crate::CallRole) {
        self.lock().relay_role = role;
    }

    /// Sends `ev` to the signals of every webinar join still listened to.
    pub fn push_call_signal(&self, ev: crate::CallSignal) {
        self.lock()
            .call_signals
            .retain(|tx| tx.unbounded_send(ev.clone()).is_ok());
    }

    /// How many webinar joins still have a listener for their signals.
    pub fn call_signal_listeners(&self) -> usize {
        let mut g = self.lock();
        g.call_signals.retain(|tx| !tx.is_closed());
        g.call_signals.len()
    }

    /// The attendee list `call_attendees` pages through: page `n` is
    /// answered for the cursor `"p<n>"` (the first for none).
    pub fn set_call_attendees(&self, pages: Vec<crate::CallAttendeePage>) {
        self.lock().attendee_pages = pages;
    }

    /// The questions `call_questions` answers.
    pub fn set_call_questions(&self, qs: Vec<crate::CallQuestion>) {
        self.lock().questions = qs;
    }

    pub fn set_workspace_name(&self, name: &str) {
        self.lock().name = Arc::from(name);
    }

    pub fn add_conversation(&self, c: Conversation) {
        self.lock().conversations.push(c);
    }

    /// The members `conversation_members` answers for `c`.
    pub fn set_channel_members(&self, c: &ConversationId, users: &[UserId]) {
        self.lock()
            .channel_members
            .insert(c.clone(), users.to_vec());
    }

    pub fn add_member(&self, m: Member) {
        self.lock().members.push(m);
    }

    /// A member the bootstrap does not carry; only `members()` finds it.
    pub fn add_lookup_member(&self, m: Member) {
        self.lock().lookup_members.push(m);
    }

    /// Script one history message (kept sorted by timestamp).
    pub fn add_message(&self, m: Message) {
        let mut g = self.lock();
        let v = g.messages.entry_or_default(&m.id.conversation);
        v.push(m);
        v.sort_by(|a, b| a.id.ts.cmp(&b.id.ts));
    }

    /// Script many history messages of one conversation at once (sorted once).
    pub fn add_messages(&self, c: &ConversationId, ms: Vec<Message>) {
        let mut g = self.lock();
        let v = g.messages.entry_or_default(c);
        v.extend(ms);
        v.sort_by(|a, b| a.id.ts.cmp(&b.id.ts));
    }

    /// Script the history of one conversation, built by `generate` the first
    /// time it is read or changed (so an unopened conversation holds no
    /// messages). `generate` must return them ascending by timestamp.
    pub fn add_lazy_messages(
        &self,
        c: &ConversationId,
        generate: impl FnOnce() -> Vec<Message> + Send + 'static,
    ) {
        let mut g = self.lock();
        let slot = g.messages.0.entry(c.clone()).or_default();
        debug_assert!(slot.items.get().is_none(), "history already forced");
        *slot.generate.borrow_mut() = Some(Box::new(generate));
    }

    /// Script the history of one conversation, built by `generate` again for
    /// every read and held only from the first change on. `generate` must be
    /// deterministic and return the messages ascending by timestamp.
    pub fn add_generated_messages(
        &self,
        c: &ConversationId,
        generate: impl Fn() -> Vec<Message> + Send + 'static,
    ) {
        let mut g = self.lock();
        let slot = g.messages.0.entry(c.clone()).or_default();
        debug_assert!(slot.items.get().is_none(), "history already forced");
        slot.regenerate = Some(Box::new(generate));
    }

    /// Set what `app_shortcuts` answers.
    pub fn set_app_shortcuts(&self, list: Vec<crate::AppShortcut>) {
        self.lock().app_shortcuts = list;
    }

    /// Set what `submit_form` answers next and after (default `Closed`).
    pub fn set_form_outcome(&self, outcome: crate::FormOutcome) {
        self.lock().form_outcome = Some(outcome);
    }

    /// Open `form` as if an app had (a `FormOpened` event).
    pub fn open_form(&self, form: crate::Form) {
        self.push_event(ProviderEvent::FormOpened(form));
    }

    /// Outgoing calls so far, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.lock().calls.clone()
    }

    /// How many provider requests (bootstrap, history, sends, ...) were made,
    /// failed ones included. Unlike [`calls`](Self::calls) this counts reads too.
    pub fn request_count(&self) -> u64 {
        self.lock().requests
    }

    /// Who the next bootstrap says is signed in: another member of the same
    /// workspace signing in.
    pub fn set_self_user(&self, user: UserId) {
        self.lock().self_user = Some(user);
    }

    /// Make the next call of `op` fail with `err` (queued FIFO, one per call).
    pub fn fail_next(&self, op: Op, err: ProviderError) {
        self.lock().errors.entry(op).or_default().push_back(err);
    }

    /// Let the next `n` calls of `op` through before queued errors apply
    /// (a later page failing after earlier ones succeeded).
    pub fn fail_after(&self, op: Op, n: u32, err: ProviderError) {
        let mut g = self.lock();
        g.skip_errors.insert(op, n);
        g.errors.entry(op).or_default().push_back(err);
    }

    /// Hold the answers of `op` (a slow network) until [`release`](Self::release).
    pub fn hold(&self, op: Op) {
        self.lock().held.insert(op);
    }

    /// Lets every held answer through and stops holding.
    pub fn release(&self) {
        let mut g = self.lock();
        g.held.clear();
        for tx in g.waiting.drain(..) {
            tx.send(()).ok();
        }
    }

    /// Lets only the newest held answer through (the older ones keep waiting,
    /// so a stale answer can land after a newer one).
    pub fn release_newest(&self) {
        if let Some(tx) = self.lock().waiting.pop() {
            tx.send(()).ok();
        }
    }

    /// Lets only the oldest held answer through (the newer ones keep waiting,
    /// so an answer asked for earlier lands after a later request).
    pub fn release_oldest(&self) {
        let mut g = self.lock();
        if !g.waiting.is_empty() {
            g.waiting.remove(0).send(()).ok();
        }
    }

    /// Make every bootstrap call hang forever (a stalled connection).
    /// The bootstrap stops listing `c` (the provider still has it).
    pub fn hide_from_bootstrap(&self, c: ConversationId) {
        self.lock().hidden_from_bootstrap.push(c);
    }

    /// `c` is gone for good: not listed, not found.
    pub fn remove_conversation(&self, c: &ConversationId) {
        self.lock().conversations.retain(|x| &x.id != c);
    }

    pub fn hang_bootstrap(&self) {
        self.lock().hang_bootstrap = true;
    }

    /// Later bootstraps answer again (see [`FakeProvider::hang_bootstrap`]).
    pub fn release_bootstrap(&self) {
        self.lock().hang_bootstrap = false;
    }

    /// `open_direct` answers with `is_member` false, as a provider whose
    /// open reply lacks the membership flag does.
    pub fn open_direct_without_membership(&self) {
        self.lock().direct_not_member = true;
    }

    /// Script the provider's starred set (what `starred_conversations` answers).
    pub fn set_starred(&self, starred: Vec<ConversationId>) {
        self.lock().starred = starred;
    }

    /// Script the provider's drafts (what `drafts` answers).
    pub fn set_remote_drafts(&self, drafts: Vec<crate::RemoteDraft>) {
        self.lock().remote_drafts = drafts;
    }

    /// Script the provider's own sections (what `sidebar_sections` answers).
    pub fn set_sections(&self, sections: Vec<crate::RemoteSection>) {
        self.lock().sections = sections;
    }

    /// Opt in: every section write also emits the `SectionChanged` events a
    /// real provider echoes for it (off by default).
    pub fn echo_section_writes(&self, on: bool) {
        self.lock().section_echo = on;
    }

    /// Makes the M3 calls (sections among them) panic when polled outside a
    /// Tokio runtime, like a real provider's I/O: a regression guard for
    /// callers that must run provider futures on the runtime.
    pub fn set_needs_runtime(&self, on: bool) {
        self.lock().needs_runtime = on;
    }

    /// The provider's sections as the calls so far left them.
    pub fn sections(&self) -> Vec<crate::RemoteSection> {
        self.lock().sections.clone()
    }

    /// How many section calls (reads and writes) were attempted, counting
    /// those the missing capability refused.
    pub fn section_attempts(&self) -> u32 {
        self.lock().section_attempts
    }

    /// Deliver `ev` to every live event stream; if none was ever created,
    /// buffer it for the first one.
    pub fn push_event(&self, ev: ProviderEvent) {
        let mut g = self.lock();
        g.subscribers.retain(|s| !s.is_closed());
        if g.subscribers.is_empty() {
            g.backlog.push(ev);
            return;
        }
        for s in &g.subscribers {
            let _ = s.unbounded_send(ev.clone());
        }
    }

    /// Alias of [`push_event`](Self::push_event).
    pub fn push(&self, ev: ProviderEvent) {
        self.push_event(ev);
    }

    /// Script the answer of `counts()` (default: derived from conversations).
    pub fn set_counts(&self, counts: Vec<ConversationCounts>) {
        self.lock().counts = Some(counts);
    }

    /// Adds an app command to `app_commands()`'s answer.
    pub fn add_app_command(&self, c: crate::AppCommand) {
        self.lock().app_commands.push(c);
    }

    /// Makes `run_app_command` fail with `e` (`None`: succeed again).
    pub fn set_app_command_error(&self, e: Option<crate::AppCommandError>) {
        self.lock().app_command_error = e;
    }

    pub fn add_custom_emoji(&self, e: CustomEmoji) {
        self.lock().emoji.push(e);
    }

    /// Seeds `canvas` and pins it to `conversation` (`conversation_canvas`
    /// answers its id, `canvas` its body).
    pub fn with_canvas(self, conversation: &ConversationId, canvas: crate::Canvas) -> Self {
        self.add_canvas(Some(conversation), canvas);
        self
    }

    /// Makes every `canvas` read answer `ProviderError::TooLarge`.
    pub fn with_canvas_too_large(self) -> Self {
        self.lock().canvas_too_large = true;
        self
    }

    /// Seeds `canvas`, pinned to `conversation` when given.
    pub fn add_canvas(&self, conversation: Option<&ConversationId>, canvas: crate::Canvas) {
        let mut g = self.lock();
        if let Some(c) = conversation {
            g.conversation_canvases.insert(c.clone(), canvas.id.clone());
        }
        g.canvases.insert(canvas.id.clone(), canvas);
    }

    /// Adds a user group to `user_groups()`'s answer.
    pub fn add_user_group(&self, g: crate::UserGroup) {
        self.lock().user_groups.push(g);
    }

    /// Sets the members `user_group_members(id)` answers.
    pub fn add_user_group_members(&self, id: &str, members: Vec<UserId>) {
        self.lock()
            .user_group_members
            .insert(id.to_string(), members);
    }

    /// Serve `bytes` for `url` from `fetch` and `download`.
    pub fn add_file(&self, url: RemoteUrl, bytes: Vec<u8>) {
        self.lock().files.insert(url, bytes);
    }

    /// Adds a file to the workspace `list_files` enumerates (needs
    /// `Capabilities::list_files`). Separate from the `search_files` script.
    pub fn add_workspace_file(&self, hit: FileHit) {
        self.lock().workspace_files.push(hit);
    }

    /// Script the answer of `search_messages`.
    pub fn set_search_hits(&self, hits: Vec<MessageHit>) {
        self.lock().message_hits = hits;
    }

    pub fn set_profile(&self, p: Profile) {
        self.lock().profiles.insert(p.user.clone(), p);
    }

    /// The self user's do-not-disturb state.
    pub fn set_dnd(&self, d: DndStatus) {
        self.lock().dnd = d;
    }

    /// Another person's do-not-disturb state (`dnd_users`).
    pub fn set_dnd_user(&self, user: UserId, d: DndStatus) {
        self.lock().dnd_users.insert(user, d);
    }

    pub fn set_live_calls(&self, all: Vec<LiveCall>) {
        self.lock().live_calls = all;
    }

    /// Scripts `call_surface`: `f` runs on every call so each gets a fresh
    /// surface (secrets are not `Clone`).
    pub fn set_call_surface(
        &self,
        f: impl Fn() -> Result<CallSurface, ProviderError> + Send + Sync + 'static,
    ) {
        self.lock().surface = Some(Arc::new(f));
    }

    /// Every later `native_call_join` answers with this meeting id.
    pub fn set_native_meeting(&self, meeting: &str) {
        self.lock().native_meeting = Some(meeting.to_owned());
    }

    /// What `native_call_join` lets this attendee do with cameras and screen
    /// shares (the default is send and receive for both).
    pub fn set_native_call_media(&self, video: MediaCapability, content: MediaCapability) {
        self.lock().native_media = Some((video, content));
    }

    /// Whether later `native_call_join` answers carry a gesture codec (they
    /// do by default).
    pub fn set_native_call_gestures(&self, on: bool) {
        self.lock().native_no_gestures = !on;
    }

    pub fn set_pins(&self, c: &ConversationId, all: Vec<Pin>) {
        self.lock().pins.insert(c.clone(), all);
    }

    pub fn set_saved_items(&self, all: Vec<SavedItem>) {
        self.lock().saved = all;
    }

    pub fn set_activity(&self, all: Vec<ActivityItem>) {
        self.lock().activity = all;
    }

    pub fn set_thread_inbox(&self, all: Vec<InboxThread>) {
        self.lock().inbox = all;
    }

    pub fn set_web_origin(&self, origin: impl Into<String>) {
        self.lock().web_origin = Some(origin.into());
    }

    /// Delivers `ev` to the live event streams (the body of
    /// [`push_event`](Self::push_event) for a caller that holds the lock).
    fn emit_locked(g: &mut Inner, ev: ProviderEvent) {
        g.subscribers.retain(|s| !s.is_closed());
        if g.subscribers.is_empty() {
            g.backlog.push(ev);
            return;
        }
        for s in &g.subscribers {
            let _ = s.unbounded_send(ev.clone());
        }
    }

    /// The echo of section `id` being created, renamed or moved.
    fn echo_upsert(g: &mut Inner, id: &crate::RemoteSectionId) {
        if !g.section_echo {
            return;
        }
        let Some(i) = g.sections.iter().position(|s| s.id == *id) else {
            return;
        };
        let ev = crate::SectionChange::Upserted {
            id: id.clone(),
            name: g.sections[i].name.clone(),
            before: g.sections.get(i + 1).map(|s| s.id.clone()),
        };
        Self::emit_locked(g, ProviderEvent::SectionChanged(ev));
    }

    /// Flattens a write that may reject its input.
    fn rejecting<T: Send + 'static>(
        fut: BoxFuture<'_, Result<Result<T, ProviderError>, ProviderError>>,
    ) -> BoxFuture<'_, Result<T, ProviderError>> {
        Box::pin(async move { fut.await? })
    }

    /// Runs one M3 operation: `Unsupported` when `allowed` is false, else the
    /// injected error for `op`, else `f` (which may record a [`Call`]).
    fn m3<T: Send + 'static>(
        &self,
        allowed: bool,
        op: Op,
        f: impl FnOnce(&mut Inner) -> T,
    ) -> BoxFuture<'_, Result<T, ProviderError>> {
        self.m3_held_by(allowed, op, op, f)
    }

    /// [`m3`](Self::m3) whose answer is held by `hold` instead of `op`.
    fn m3_held_by<T: Send + 'static>(
        &self,
        allowed: bool,
        op: Op,
        hold: Op,
        f: impl FnOnce(&mut Inner) -> T,
    ) -> BoxFuture<'_, Result<T, ProviderError>> {
        let mut g = self.lock();
        let r = if !allowed {
            Err(ProviderError::Unsupported)
        } else {
            match Self::take_error(&mut g, op) {
                Some(e) => Err(e),
                None => Ok(f(&mut g)),
            }
        };
        let needs = g.needs_runtime;
        if g.held.contains(&hold) {
            let (tx, rx) = futures::channel::oneshot::channel();
            g.waiting.push(tx);
            return Self::in_runtime(
                needs,
                Box::pin(async move {
                    rx.await.ok();
                    r
                }),
            );
        }
        Self::in_runtime(needs, Box::pin(ready(r)))
    }

    /// With `needs`, `fut` panics when first polled outside a Tokio runtime
    /// ("there is no reactor running"), the crash a real provider's I/O gives
    /// a caller that awaits it on the UI executor.
    fn in_runtime<T: Send + 'static>(
        needs: bool,
        fut: BoxFuture<'static, T>,
    ) -> BoxFuture<'static, T> {
        if !needs {
            return fut;
        }
        Box::pin(async move {
            #[cfg(not(target_arch = "wasm32"))]
            assert!(
                tokio::runtime::Handle::try_current().is_ok(),
                "there is no reactor running, must be called from the context of a Tokio 1.x runtime"
            );
            fut.await
        })
    }

    /// `r` at once, or once [`release`](Self::release)d while `op` is held.
    fn answer<T: Send + 'static>(
        g: &mut Inner,
        op: Op,
        r: Result<T, ProviderError>,
    ) -> BoxFuture<'static, Result<T, ProviderError>> {
        if g.held.contains(&op) {
            let (tx, rx) = futures::channel::oneshot::channel();
            g.waiting.push(tx);
            return Box::pin(async move {
                rx.await.ok();
                r
            });
        }
        Box::pin(ready(r))
    }

    /// Append a new message by the self user with a fresh increasing timestamp.
    fn post(
        g: &mut Inner,
        c: &ConversationId,
        text: &str,
        thread: Option<MessageTs>,
        id: ClientMsgId,
    ) -> Message {
        // The newest, not the last one: replies are held after the messages of
        // their conversation.
        let newest = g
            .messages
            .get(c)
            .and_then(|v| v.iter().map(|m| &m.id.ts).max().cloned());
        let t = newest
            .max(g.last_sent.take())
            .expect("a first timestamp is set")
            .just_after();
        g.last_sent = Some(t.clone());
        let mut m = Message::new(
            MessageId {
                conversation: c.clone(),
                ts: t,
            },
            g.self_user.clone(),
            Arc::from(text),
        );
        m.thread_root = thread;
        m.client_msg_id = Some(id);
        g.messages.entry_or_default(c).push(m.clone());
        m
    }

    fn take_error(g: &mut Inner, op: Op) -> Option<ProviderError> {
        g.requests += 1;
        if let Some(n) = g.skip_errors.get_mut(&op).filter(|n| **n > 0) {
            *n -= 1;
            return None;
        }
        g.errors.get_mut(&op)?.pop_front()
    }
}

/// The deterministic join a fake native call start or join returns.
fn fake_native_join(g: &Inner, c: &ConversationId, me: Option<UserId>) -> NativeCallJoin {
    let id = c.0.to_string();
    let user = me.map(|u| u.0.to_string()).unwrap_or_default();
    let (video, content) = g
        .native_media
        .unwrap_or((MediaCapability::SendReceive, MediaCapability::SendReceive));
    let meeting = g
        .native_meeting
        .clone()
        .unwrap_or_else(|| format!("meeting-{id}"));
    NativeCallJoin {
        meeting_id: meeting.into(),
        attendee_id: format!("attendee-{user}").into(),
        external_user_id: user.into(),
        join_token: SecretText::new(format!("join-token-{id}")),
        signaling_url: format!("wss://signal.example.test/control/meeting-{id}").into(),
        audio_host_url: "audio.example.test:443".into(),
        video,
        content,
        turn_control_url: Some("https://turn.example.test/v2/turn_sessions".into()),
        gestures: (!g.native_no_gestures)
            .then(|| Arc::new(FakeGestureCodec) as Arc<dyn crate::CallGestureCodec>),
    }
}

/// A neutral gesture codec for tests: topic `gesture`, data `hello`,
/// `hand:up`, `hand:down`, `react:<shortcode>` or `want`.
#[derive(Debug)]
pub struct FakeGestureCodec;

impl FakeGestureCodec {
    pub const TOPIC: &'static str = "gesture";

    fn data(bytes: &[u8]) -> Vec<crate::CallData> {
        vec![crate::CallData {
            topic: Self::TOPIC.into(),
            data: bytes.to_vec(),
        }]
    }
}

impl crate::CallGestureCodec for FakeGestureCodec {
    fn hello(&self) -> Vec<crate::CallData> {
        Self::data(b"hello")
    }

    fn encode(&self, gesture: &crate::CallGesture) -> Vec<crate::CallData> {
        match gesture {
            crate::CallGesture::Hand(true) => Self::data(b"hand:up"),
            crate::CallGesture::Hand(false) => Self::data(b"hand:down"),
            crate::CallGesture::Reaction(r) => Self::data(format!("react:{r}").as_bytes()),
            crate::CallGesture::StateWanted => Self::data(b"want"),
        }
    }

    fn decode(&self, topic: &str, data: &[u8]) -> Option<crate::CallGesture> {
        if topic != Self::TOPIC {
            return None;
        }
        match std::str::from_utf8(data).ok()? {
            "hand:up" => Some(crate::CallGesture::Hand(true)),
            "hand:down" => Some(crate::CallGesture::Hand(false)),
            "want" => Some(crate::CallGesture::StateWanted),
            other => other
                .strip_prefix("react:")
                .map(|r| crate::CallGesture::Reaction(r.to_string())),
        }
    }
}

impl ChatProvider for FakeProvider {
    fn workspace(&self) -> &WorkspaceKey {
        &self.key
    }

    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }

    fn bootstrap(&self) -> BoxFuture<'_, Result<Bootstrap, ProviderError>> {
        let mut g = self.lock();
        if g.hang_bootstrap {
            g.requests += 1;
            return Box::pin(std::future::pending());
        }
        let r = match Self::take_error(&mut g, Op::Bootstrap) {
            Some(e) => Err(e),
            None => Ok(Bootstrap {
                self_user: g.self_user.clone().expect("self user"),
                workspace_name: g.name.clone(),
                conversations: g
                    .conversations
                    .iter()
                    .filter(|c| !g.hidden_from_bootstrap.contains(&c.id))
                    .cloned()
                    .collect(),
                members: g.members.clone(),
            }),
        };
        if g.held.contains(&Op::Bootstrap) {
            let (tx, rx) = futures::channel::oneshot::channel();
            g.waiting.push(tx);
            return Box::pin(async move {
                rx.await.ok();
                r
            });
        }
        Box::pin(ready(r))
    }

    fn history(
        &self,
        c: &ConversationId,
        before: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::History) {
            Some(e) => Err(e),
            None => {
                let all = g.messages.get(c).unwrap_or_default();
                let older: Vec<&Message> = all
                    .iter()
                    .filter(|m| before.as_ref().is_none_or(|b| m.id.ts < *b))
                    .filter(|m| {
                        !self.threaded_history
                            || m.broadcast
                            || m.thread_root.as_ref().is_none_or(|r| *r == m.id.ts)
                    })
                    .collect();
                let keep = (limit as usize).min(older.len());
                let start = older.len() - keep;
                Ok(HistoryPage {
                    messages: older[start..].iter().map(|m| (*m).clone()).collect(),
                    has_more: start > 0,
                    thread_read: None,
                })
            }
        };
        if g.held.contains(&Op::History) {
            let (tx, rx) = futures::channel::oneshot::channel();
            g.waiting.push(tx);
            return Box::pin(async move {
                rx.await.ok();
                r
            });
        }
        Box::pin(ready(r))
    }

    fn send(
        &self,
        c: &ConversationId,
        text: &str,
        thread: Option<MessageTs>,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::Send) {
            Some(e) => Err(e),
            None => {
                let m = Self::post(&mut g, c, text, thread.clone(), id.clone());
                g.calls.push(Call::Send {
                    conversation: c.clone(),
                    text: text.to_owned(),
                    thread,
                    id,
                });
                Ok(m)
            }
        };
        Self::answer(&mut g, Op::Send, r)
    }

    fn edit(&self, id: &MessageId, text: &str) -> BoxFuture<'_, Result<(), ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::Edit) {
            Some(e) => Err(e),
            None => {
                if let Some(m) = g
                    .messages
                    .get_mut(&id.conversation)
                    .and_then(|v| v.iter_mut().find(|m| m.id == *id))
                {
                    m.text = Arc::from(text);
                }
                g.calls.push(Call::Edit {
                    id: id.clone(),
                    text: text.to_owned(),
                });
                Ok(())
            }
        };
        Box::pin(ready(r))
    }

    fn delete(&self, id: &MessageId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::Delete) {
            Some(e) => Err(e),
            None => {
                if let Some(v) = g.messages.get_mut(&id.conversation) {
                    v.retain(|m| m.id != *id);
                }
                g.calls.push(Call::Delete(id.clone()));
                Ok(())
            }
        };
        Box::pin(ready(r))
    }

    fn mark_read(
        &self,
        c: &ConversationId,
        ts: &MessageTs,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::MarkRead) {
            Some(e) => Err(e),
            None => {
                g.calls.push(Call::MarkRead {
                    conversation: c.clone(),
                    ts: ts.clone(),
                });
                // Like a real server: later counts say the conversation is
                // read, so a late counts answer cannot resurrect its unread.
                if let Some(conv) = g.conversations.iter_mut().find(|k| k.id == *c) {
                    conv.last_read = Some(ts.clone());
                    if conv.latest.as_ref().is_none_or(|l| l <= ts) {
                        conv.unread = false;
                        conv.mentions = 0;
                    }
                }
                Ok(())
            }
        };
        Self::answer(&mut g, Op::MarkRead, r)
    }

    fn history_between(
        &self,
        c: &ConversationId,
        after: MessageTs,
        before: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::HistoryBetween) {
            Some(e) => Err(e),
            None => {
                g.calls.push(Call::HistoryBetween {
                    conversation: c.clone(),
                    after: after.clone(),
                    before: before.clone(),
                });
                let mut v: Vec<Message> = g
                    .messages
                    .get(c)
                    .unwrap_or_default()
                    .iter()
                    .filter(|m| m.id.ts > after && before.as_ref().is_none_or(|b| m.id.ts < *b))
                    .cloned()
                    .collect();
                v.reverse();
                let has_more = v.len() > limit as usize;
                v.truncate(limit as usize);
                Ok(HistoryPage {
                    messages: v,
                    has_more,
                    thread_read: None,
                })
            }
        };
        Self::answer(&mut g, Op::HistoryBetween, r)
    }

    fn replies(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        after: Option<MessageTs>,
        limit: u32,
    ) -> BoxFuture<'_, Result<HistoryPage, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::Replies) {
            Some(e) => Err(e),
            None => {
                let mut v: Vec<Message> = g
                    .messages
                    .get(c)
                    .unwrap_or_default()
                    .iter()
                    .filter(|m| {
                        let is_root = m.id.ts == *root;
                        let is_reply = m.thread_root.as_ref() == Some(root);
                        match &after {
                            None => is_root || is_reply,
                            Some(a) => is_reply && m.id.ts > *a,
                        }
                    })
                    .cloned()
                    .collect();
                let has_more = v.len() > limit as usize;
                v.truncate(limit as usize);
                Ok(HistoryPage {
                    messages: v,
                    has_more,
                    thread_read: None,
                })
            }
        };
        Box::pin(ready(r))
    }

    fn reply(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        text: &str,
        broadcast: bool,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::Reply) {
            Some(e) => Err(e),
            None => {
                let m = Self::post(&mut g, c, text, Some(root.clone()), id.clone());
                if let Some(stored) = g.messages.get_mut(c).and_then(|v| v.last_mut()) {
                    stored.broadcast = broadcast;
                }
                let mut m = m;
                m.broadcast = broadcast;
                g.calls.push(Call::Reply {
                    conversation: c.clone(),
                    root: root.clone(),
                    text: text.to_owned(),
                    broadcast,
                    id,
                });
                Ok(m)
            }
        };
        Self::answer(&mut g, Op::Reply, r)
    }

    fn react(
        &self,
        id: &MessageId,
        emoji: &EmojiRef,
        add: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::React) {
            Some(e) => Err(e),
            None => {
                g.calls.push(Call::React {
                    id: id.clone(),
                    emoji: emoji.clone(),
                    add,
                });
                Ok(())
            }
        };
        Box::pin(ready(r))
    }

    fn mark_thread_read(
        &self,
        c: &ConversationId,
        root: &MessageTs,
        ts: &MessageTs,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::MarkThreadRead) {
            Some(e) => Err(e),
            None => {
                g.calls.push(Call::MarkThreadRead {
                    conversation: c.clone(),
                    root: root.clone(),
                    ts: ts.clone(),
                });
                Ok(())
            }
        };
        Box::pin(ready(r))
    }

    fn counts(&self) -> BoxFuture<'_, Result<Vec<ConversationCounts>, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::Counts) {
            Some(e) => Err(e),
            None => Ok(g.counts.clone().unwrap_or_else(|| {
                g.conversations
                    .iter()
                    .map(|c| ConversationCounts {
                        conversation: c.id.clone(),
                        latest: c.latest.clone(),
                        last_read: c.last_read.clone(),
                        unread: c.unread,
                        mentions: c.mentions,
                        thread_mentions: c.thread_mentions,
                    })
                    .collect()
            })),
        };
        Self::answer(&mut g, Op::Counts, r)
    }

    fn custom_emoji(&self) -> BoxFuture<'_, Result<Vec<CustomEmoji>, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::CustomEmoji) {
            Some(e) => Err(e),
            None => Ok(g.emoji.clone()),
        };
        Self::answer(&mut g, Op::CustomEmoji, r)
    }

    fn list(&self, file: &FileId) -> BoxFuture<'_, Result<crate::ListDoc, ProviderError>> {
        let g = self.lock();
        let r = if g.list_too_large {
            Err(ProviderError::TooLarge)
        } else {
            g.lists
                .get(file)
                .cloned()
                .ok_or_else(|| ProviderError::Other("list not found".into()))
        };
        Box::pin(ready(r))
    }

    fn canvas(&self, file: &crate::FileId) -> BoxFuture<'_, Result<crate::Canvas, ProviderError>> {
        let g = self.lock();
        let r = if g.canvas_too_large {
            Err(ProviderError::TooLarge)
        } else {
            g.canvases
                .get(file)
                .cloned()
                .ok_or_else(|| ProviderError::Other("canvas not found".into()))
        };
        drop(g);
        Box::pin(ready(r))
    }

    fn conversation_canvas(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Option<crate::FileId>, ProviderError>> {
        Box::pin(ready(Ok(self.lock().conversation_canvases.get(c).cloned())))
    }

    fn app_commands(&self) -> BoxFuture<'_, Result<Vec<crate::AppCommand>, ProviderError>> {
        let caps = self.caps.app_commands;
        self.m3(caps, Op::AppCommands, |g| g.app_commands.clone())
    }

    fn run_app_command(
        &self,
        c: &ConversationId,
        thread: Option<&MessageTs>,
        cmd: &crate::AppCommand,
        text: &str,
    ) -> BoxFuture<'_, Result<(), crate::AppCommandError>> {
        let (conversation, thread, cmd, text) = (
            c.clone(),
            thread.cloned(),
            Box::new(cmd.clone()),
            Arc::<str>::from(text),
        );
        let r = self.m3(self.caps.app_commands, Op::RunAppCommand, move |g| {
            if let Some(e) = g.app_command_error.clone() {
                return Err(e);
            }
            g.calls.push(Call::AppCommand {
                conversation,
                thread,
                cmd,
                text,
            });
            Ok(())
        });
        Box::pin(async move {
            match r.await {
                Ok(done) => done,
                Err(e) => Err(crate::AppCommandError::Provider(e)),
            }
        })
    }

    fn user_groups(&self) -> BoxFuture<'_, Result<Vec<crate::UserGroup>, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::UserGroups) {
            Some(e) => Err(e),
            None => Ok(g.user_groups.clone()),
        };
        Box::pin(ready(r))
    }

    fn user_group_members(&self, id: &str) -> BoxFuture<'_, Result<Vec<UserId>, ProviderError>> {
        let r = self.lock().user_group_members.get(id).cloned();
        Box::pin(ready(
            r.ok_or_else(|| ProviderError::Other("no such group".into())),
        ))
    }

    fn fetch(
        &self,
        url: &RemoteUrl,
        max_bytes: u64,
    ) -> BoxFuture<'_, Result<Vec<u8>, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::Fetch) {
            Some(e) => Err(e),
            None => match g.files.get(url).cloned() {
                None => Err(ProviderError::Other("not found".into())),
                Some(b) if b.len() as u64 > max_bytes => Err(ProviderError::TooLarge),
                Some(b) => {
                    g.calls.push(Call::Fetch(url.clone()));
                    Ok(b)
                }
            },
        };
        Box::pin(ready(r))
    }

    fn download(&self, url: &RemoteUrl, dest: &Path) -> BoxFuture<'_, Result<u64, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::Download) {
            Some(e) => Err(e),
            None => match g.files.get(url).cloned() {
                None => Err(ProviderError::Other("not found".into())),
                Some(b) => match std::fs::write(dest, &b) {
                    Err(e) => Err(ProviderError::Other(e.to_string())),
                    Ok(()) => {
                        g.calls.push(Call::Download {
                            url: url.clone(),
                            dest: dest.to_path_buf(),
                        });
                        Ok(b.len() as u64)
                    }
                },
            },
        };
        Box::pin(ready(r))
    }

    fn upload(
        &self,
        c: &ConversationId,
        thread: Option<MessageTs>,
        files: Vec<Upload>,
        text: Option<&str>,
        id: ClientMsgId,
    ) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let mut g = self.lock();
        let r = match Self::take_error(&mut g, Op::Upload) {
            Some(e) => Err(e),
            None => {
                let m = Self::post(&mut g, c, text.unwrap_or(""), thread.clone(), id.clone());
                g.calls.push(Call::Upload {
                    conversation: c.clone(),
                    thread,
                    files,
                    text: text.map(str::to_owned),
                    id,
                });
                Ok(m)
            }
        };
        // Answers at once, or once released while `Op::Upload` is held.
        Self::answer(&mut g, Op::Upload, r)
    }

    fn search_messages(
        &self,
        q: &SearchQuery,
        cursor: Option<Arc<str>>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Page<MessageHit>, ProviderError>> {
        let q = q.clone();
        // The cursor is the offset of the next hit, so tests can page.
        let start: usize = cursor.and_then(|c| c.parse().ok()).unwrap_or(0);
        self.m3(self.caps.search, Op::SearchMessages, move |g| {
            let hits = match g.text_search {
                Some(readable) => Cow::Owned(text_search::hits(g, &q, readable)),
                None => Cow::Borrowed(&g.message_hits),
            };
            let end = start.saturating_add(limit as usize);
            Page {
                items: hits
                    .iter()
                    .skip(start)
                    .take(limit as usize)
                    .cloned()
                    .collect(),
                next: (end < hits.len()).then(|| Arc::from(end.to_string())),
            }
        })
    }

    fn search_files(
        &self,
        _q: &SearchQuery,
        _cursor: Option<Arc<str>>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Page<FileHit>, ProviderError>> {
        self.m3(self.caps.search, Op::SearchFiles, |g| Page {
            items: g.file_hits.iter().take(limit as usize).cloned().collect(),
            next: None,
        })
    }

    fn list_files(
        &self,
        q: &crate::FileListQuery,
        cursor: Option<Arc<str>>,
        limit: u32,
    ) -> BoxFuture<'_, Result<Page<FileHit>, ProviderError>> {
        let q = q.clone();
        let start = cursor.and_then(|c| c.parse::<usize>().ok()).unwrap_or(0);
        self.m3(self.caps.list_files, Op::ListFiles, move |g| {
            // Newest first: `created`, else the message ts.
            let key = |h: &FileHit| {
                h.created
                    .map(|t| t.as_second() as f64)
                    .or_else(|| h.ts.as_ref().and_then(|t| t.0.parse::<f64>().ok()))
                    .unwrap_or(0.0)
            };
            let mut all: Vec<&FileHit> = g
                .workspace_files
                .iter()
                .filter(|h| q.kind.is_none_or(|k| h.file.kind == k))
                .filter(|h| {
                    q.author
                        .as_ref()
                        .is_none_or(|a| h.author.as_ref() == Some(a))
                })
                .collect();
            all.sort_by(|a, b| key(b).total_cmp(&key(a)));
            let end = (start + limit as usize).min(all.len());
            Page {
                items: all
                    .get(start..end)
                    .unwrap_or_default()
                    .iter()
                    .map(|h| (*h).clone())
                    .collect(),
                next: (end < all.len()).then(|| Arc::from(end.to_string())),
            }
        })
    }

    fn search_people(
        &self,
        text: &str,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<Member>, ProviderError>> {
        let needle = text.to_lowercase();
        self.m3(self.caps.search, Op::SearchPeople, move |g| {
            g.members
                .iter()
                .filter(|m| {
                    m.display_name.to_lowercase().contains(&needle)
                        || m.real_name.to_lowercase().contains(&needle)
                })
                .take(limit as usize)
                .cloned()
                .collect()
        })
    }

    fn search_conversations(
        &self,
        text: &str,
        limit: u32,
    ) -> BoxFuture<'_, Result<Vec<Conversation>, ProviderError>> {
        let needle = text.to_lowercase();
        self.m3(self.caps.search, Op::SearchConversations, move |g| {
            g.conversations
                .iter()
                .filter(|c| c.name.to_lowercase().contains(&needle))
                .take(limit as usize)
                .cloned()
                .collect()
        })
    }

    fn schedule(
        &self,
        c: &ConversationId,
        thread: Option<MessageTs>,
        text: &str,
        post_at: i64,
    ) -> BoxFuture<'_, Result<ScheduledMessage, ProviderError>> {
        let (c, text) = (c.clone(), text.to_owned());
        self.m3(self.caps.scheduled_send, Op::Schedule, move |g| {
            g.next_id += 1;
            let s = ScheduledMessage {
                id: ScheduleId(Arc::from(format!("sched-{}", g.next_id))),
                conversation: c.clone(),
                thread: thread.clone(),
                text: Arc::from(text.as_str()),
                post_at,
            };
            g.scheduled.push(s.clone());
            g.calls.push(Call::Schedule {
                conversation: c,
                thread,
                text,
                post_at,
            });
            s
        })
    }

    fn scheduled(&self) -> BoxFuture<'_, Result<Vec<ScheduledMessage>, ProviderError>> {
        self.m3(self.caps.scheduled_send, Op::Scheduled, |g| {
            g.scheduled.clone()
        })
    }

    fn delete_scheduled(&self, s: &ScheduledMessage) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = s.id.clone();
        self.m3(self.caps.scheduled_send, Op::DeleteScheduled, move |g| {
            g.scheduled.retain(|x| x.id != id);
            g.calls.push(Call::DeleteScheduled(id));
        })
    }

    fn reminders(&self) -> BoxFuture<'_, Result<Vec<Reminder>, ProviderError>> {
        self.m3(self.caps.reminders, Op::Reminders, |g| g.reminders.clone())
    }

    fn add_reminder(
        &self,
        text: &str,
        when: &str,
        due: Option<&crate::Due>,
        user: Option<&UserId>,
    ) -> BoxFuture<'_, Result<Reminder, ProviderError>> {
        let (text, when, user) = (text.to_owned(), when.to_owned(), user.cloned());
        let due = due.copied();
        self.m3(self.caps.reminders, Op::AddReminder, move |g| {
            g.next_id += 1;
            let r = Reminder {
                id: ReminderId(Arc::from(format!("rem-{}", g.next_id))),
                text: Arc::from(text.as_str()),
                due: None,
                recurring: false,
                completed: false,
                fired: false,
                interval_secs: 0,
                for_user: user
                    .clone()
                    .or_else(|| g.self_user.clone())
                    .expect("self user"),
                link: None,
                snoozed_until: None,
            };
            g.reminders.push(r.clone());
            g.calls.push(Call::AddReminder {
                text,
                when,
                due,
                user,
            });
            r
        })
    }

    fn snooze_reminder(
        &self,
        id: &ReminderId,
        until: i64,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        self.m3(self.caps.reminder_snooze, Op::SnoozeReminder, move |g| {
            for r in g.reminders.iter_mut().filter(|r| r.id == id) {
                r.due = Some(until);
                r.completed = false;
            }
            g.calls.push(Call::SnoozeReminder { id, until });
        })
    }

    fn remind_message(
        &self,
        id: &MessageId,
        due: i64,
    ) -> BoxFuture<'_, Result<Reminder, ProviderError>> {
        let id = id.clone();
        self.m3(self.caps.message_reminders, Op::RemindMessage, move |g| {
            g.next_id += 1;
            let r = Reminder {
                id: ReminderId(Arc::from(format!("rem-{}", g.next_id))),
                text: Arc::from(""),
                due: Some(due),
                recurring: false,
                completed: false,
                fired: false,
                interval_secs: 0,
                for_user: g.self_user.clone().expect("self user"),
                link: Some(crate::ReminderLink {
                    message: id.clone(),
                    author: None,
                    excerpt: Arc::from(""),
                }),
                snoozed_until: None,
            };
            g.reminders.push(r.clone());
            g.calls.push(Call::RemindMessage { id, due });
            r
        })
    }

    fn complete_reminder(&self, id: &ReminderId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        self.m3(self.caps.reminders, Op::CompleteReminder, move |g| {
            for r in g.reminders.iter_mut().filter(|r| r.id == id) {
                r.completed = true;
            }
            g.calls.push(Call::CompleteReminder(id));
        })
    }

    fn delete_reminder(&self, id: &ReminderId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        self.m3(self.caps.reminders, Op::DeleteReminder, move |g| {
            g.reminders.retain(|r| r.id != id);
            g.calls.push(Call::DeleteReminder(id));
        })
    }

    fn members(&self, ids: &[UserId]) -> BoxFuture<'_, Result<Vec<Member>, ProviderError>> {
        let ids = ids.to_vec();
        self.m3(self.caps.member_lookup, Op::Members, move |g| {
            g.calls.push(Call::Members(ids.clone()));
            ids.iter()
                .filter_map(|u| {
                    g.members
                        .iter()
                        .chain(g.lookup_members.iter())
                        .find(|m| m.id == *u)
                        .cloned()
                })
                .collect()
        })
    }

    fn profile(&self, u: &UserId) -> BoxFuture<'_, Result<Profile, ProviderError>> {
        let u = u.clone();
        let r = self.m3(self.caps.status, Op::Profile, move |g| {
            g.profiles
                .get(&u)
                .cloned()
                .ok_or_else(|| ProviderError::Other("not found".into()))
        });
        Box::pin(async move { r.await? })
    }

    fn set_status(&self, s: Option<Status>) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.m3(self.caps.status, Op::SetStatus, move |g| {
            g.calls.push(Call::SetStatus(s));
        })
    }

    fn profile_fields(&self) -> BoxFuture<'_, Result<Vec<crate::ProfileFieldDef>, ProviderError>> {
        self.m3(self.caps.profile_edit, Op::ProfileFields, |_| {
            ["Team", "Office"]
                .into_iter()
                .map(|l| crate::ProfileFieldDef {
                    id: Arc::from(format!("Xf_{}", l.to_lowercase())),
                    label: Arc::from(l),
                    hint: Arc::from(if l == "Office" {
                        "Where you work from"
                    } else {
                        ""
                    }),
                })
                .collect()
        })
    }

    fn set_profile(&self, e: crate::ProfileEdit) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.m3(self.caps.profile_edit, Op::SetProfile, move |g| {
            g.calls.push(Call::SetProfile(e));
        })
    }

    fn set_photo(&self, path: std::path::PathBuf) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.m3(self.caps.profile_photo, Op::SetPhoto, move |g| {
            g.calls.push(Call::SetPhoto(path));
        })
    }

    fn remove_photo(&self) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.m3(self.caps.profile_photo, Op::RemovePhoto, |g| {
            g.calls.push(Call::RemovePhoto);
        })
    }

    fn set_presence(&self, p: PresenceSetting) -> BoxFuture<'_, Result<(), ProviderError>> {
        self.m3(self.caps.presence, Op::SetPresence, move |g| {
            g.calls.push(Call::SetPresence(p));
        })
    }

    fn watch_presence(&self, users: &[UserId]) -> BoxFuture<'_, Result<(), ProviderError>> {
        let users = users.to_vec();
        self.m3(self.caps.presence_watch, Op::WatchPresence, move |g| {
            g.calls.push(Call::WatchPresence(users));
        })
    }

    /// Creates the one-to-one conversation (id `dm-<user>`) unless one exists.
    fn open_direct(&self, user: &UserId) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        let user = user.clone();
        self.m3(self.caps.open_direct, Op::OpenDirect, move |g| {
            g.calls.push(Call::OpenDirect(user.clone()));
            let existing = g
                .conversations
                .iter()
                .find(|c| c.kind == ConversationKind::Direct && c.peer.as_ref() == Some(&user))
                .cloned();
            let mut c = existing.unwrap_or_else(|| {
                let mut c = conv(&format!("dm-{}", user.0), "");
                c.kind = ConversationKind::Direct;
                c.peer = Some(user.clone());
                g.conversations.push(c.clone());
                c
            });
            if g.direct_not_member {
                c.is_member = false;
            }
            c
        })
    }

    /// Creates the group conversation (id `grp-<users joined by ->`, members
    /// the other people and the signed-in user) unless one exists.
    fn open_group(&self, users: &[UserId]) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        let users = users.to_vec();
        self.m3(self.caps.group_direct, Op::OpenGroup, move |g| {
            g.calls.push(Call::OpenGroup(users.clone()));
            let mut sorted = users.clone();
            sorted.sort();
            let id = format!(
                "grp-{}",
                sorted.iter().map(|u| &*u.0).collect::<Vec<_>>().join("-")
            );
            let existing = g.conversations.iter().find(|c| *c.id.0 == *id).cloned();
            existing.unwrap_or_else(|| {
                let mut c = conv(&id, "");
                c.kind = ConversationKind::Group;
                let mut ids = sorted.clone();
                ids.extend(g.self_user.clone());
                c.member_ids = ids.into();
                g.conversations.push(c.clone());
                c
            })
        })
    }

    fn close_conversation(&self, c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        self.m3(self.caps.close_direct, Op::CloseConversation, move |g| {
            g.calls.push(Call::CloseConversation(c.clone()));
            if let Some(x) = g.conversations.iter_mut().find(|x| x.id == c) {
                x.is_open = false;
            }
        })
    }

    fn create_channel(
        &self,
        name: &str,
        private: bool,
    ) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        let name: Arc<str> = Arc::from(name);
        self.m3(self.caps.channel_admin, Op::Admin, move |g| {
            g.calls.push(Call::Admin(crate::AdminCall::Create {
                name: name.clone(),
                private,
            }));
            g.next_id += 1;
            let mut c = conv(&format!("new-{}", g.next_id), &name);
            if private {
                c.kind = ConversationKind::PrivateChannel;
            }
            c.member_count = Some(1);
            g.conversations.push(c.clone());
            c
        })
    }

    fn browse_channels(
        &self,
        query: &str,
        _cursor: Option<Arc<str>>,
        limit: u32,
        archived: bool,
    ) -> BoxFuture<'_, Result<crate::search::Page<Conversation>, ProviderError>> {
        let needle = query.trim().to_lowercase();
        let typed = query.to_string();
        self.m3(self.caps.channel_admin, Op::BrowseChannels, move |g| {
            g.calls.push(Call::BrowseChannels(typed));
            crate::search::Page {
                items: g
                    .conversations
                    .iter()
                    .filter(|c| {
                        matches!(
                            c.kind,
                            ConversationKind::Channel | ConversationKind::PrivateChannel
                        ) && c.is_archived == archived
                            && (c.kind == ConversationKind::Channel || c.is_member)
                            && c.name.to_lowercase().contains(&needle)
                    })
                    .take(limit as usize)
                    .cloned()
                    .collect(),
                next: None,
            }
        })
    }

    fn join_conversation(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        let id = c.clone();
        self.m3(self.caps.channel_admin, Op::Admin, move |g| {
            g.calls
                .push(Call::Admin(crate::AdminCall::Join(id.clone())));
            let found = g.conversations.iter_mut().find(|c| c.id == id);
            match found {
                Some(c) => {
                    c.is_member = true;
                    c.clone()
                }
                None => {
                    let c = conv(&id.0, &id.0);
                    g.conversations.push(c.clone());
                    c
                }
            }
        })
    }

    fn send_me(&self, c: &ConversationId, text: &str) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (conversation, text) = (c.clone(), Arc::<str>::from(text));
        self.m3(self.caps.me_messages, Op::SendMe, move |g| {
            g.calls.push(Call::SendMe { conversation, text });
        })
    }

    fn press_control(
        &self,
        msg: &MessageId,
        control: &crate::ControlRef,
        input: &crate::ControlInput,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (message, control, input) = (
            msg.clone(),
            Box::new(control.clone()),
            Box::new(input.clone()),
        );
        self.m3(self.caps.interactive_controls, Op::PressControl, move |g| {
            g.calls.push(Call::PressControl {
                message,
                control,
                input,
            });
        })
    }

    fn submit_form(
        &self,
        form: &crate::FormId,
        values: &[crate::FormValue],
    ) -> BoxFuture<'_, Result<crate::FormOutcome, ProviderError>> {
        let (form, values) = (form.clone(), values.to_vec());
        self.m3(self.caps.interactive_controls, Op::SubmitForm, move |g| {
            g.calls.push(Call::SubmitForm { form, values });
            g.form_outcome.clone().unwrap_or(crate::FormOutcome::Closed)
        })
    }

    fn app_shortcuts(&self) -> BoxFuture<'_, Result<Vec<crate::AppShortcut>, ProviderError>> {
        self.m3(self.caps.app_shortcuts, Op::AppShortcuts, |g| {
            g.app_shortcuts.clone()
        })
    }

    fn run_shortcut(
        &self,
        shortcut: &crate::AppShortcut,
        conversation: &ConversationId,
        message: Option<&MessageId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (shortcut, conversation, message) = (
            Box::new(shortcut.clone()),
            conversation.clone(),
            message.cloned(),
        );
        self.m3(self.caps.app_shortcuts, Op::RunShortcut, move |g| {
            g.calls.push(Call::RunShortcut {
                shortcut,
                conversation,
                message,
            });
        })
    }

    fn delete_file(&self, file: &FileId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let file = file.clone();
        self.m3(self.caps.delete_files, Op::DeleteFile, move |g| {
            g.calls.push(Call::DeleteFile(file));
        })
    }

    fn forward(
        &self,
        m: &MessageId,
        to: &ConversationId,
        note: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (message, to, note) = (m.clone(), to.clone(), Arc::<str>::from(note));
        self.m3(self.caps.forward, Op::Forward, move |g| {
            g.calls.push(Call::Forward { message, to, note });
        })
    }

    fn leave_conversation(&self, c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = c.clone();
        self.m3(self.caps.channel_admin, Op::Admin, move |g| {
            g.calls
                .push(Call::Admin(crate::AdminCall::Leave(id.clone())));
            if let Some(c) = g.conversations.iter_mut().find(|c| c.id == id) {
                c.is_member = false;
            }
        })
    }

    fn archive_conversation(&self, c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = c.clone();
        self.m3(self.caps.channel_admin, Op::Admin, move |g| {
            g.calls
                .push(Call::Admin(crate::AdminCall::Archive(id.clone())));
            if let Some(c) = g.conversations.iter_mut().find(|c| c.id == id) {
                c.is_archived = true;
            }
        })
    }

    fn unarchive_conversation(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = c.clone();
        self.m3(self.caps.channel_admin, Op::Admin, move |g| {
            g.calls
                .push(Call::Admin(crate::AdminCall::Unarchive(id.clone())));
            if let Some(c) = g.conversations.iter_mut().find(|c| c.id == id) {
                c.is_archived = false;
            }
        })
    }

    fn rename_conversation(
        &self,
        c: &ConversationId,
        name: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, name): (_, Arc<str>) = (c.clone(), Arc::from(name));
        self.m3(self.caps.channel_admin, Op::Admin, move |g| {
            g.calls.push(Call::Admin(crate::AdminCall::Rename {
                conversation: id.clone(),
                name: name.clone(),
            }));
            if let Some(c) = g.conversations.iter_mut().find(|c| c.id == id) {
                c.name = name;
            }
        })
    }

    fn set_topic(
        &self,
        c: &ConversationId,
        topic: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, topic): (_, Arc<str>) = (c.clone(), Arc::from(topic));
        self.m3(self.caps.channel_admin, Op::Admin, move |g| {
            g.calls.push(Call::Admin(crate::AdminCall::SetTopic {
                conversation: id.clone(),
                topic: topic.clone(),
            }));
            if let Some(c) = g.conversations.iter_mut().find(|c| c.id == id) {
                c.topic = topic;
            }
        })
    }

    fn set_purpose(
        &self,
        c: &ConversationId,
        purpose: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, purpose): (_, Arc<str>) = (c.clone(), Arc::from(purpose));
        self.m3(self.caps.channel_admin, Op::Admin, move |g| {
            g.calls.push(Call::Admin(crate::AdminCall::SetPurpose {
                conversation: id.clone(),
                purpose: purpose.clone(),
            }));
            if let Some(c) = g.conversations.iter_mut().find(|c| c.id == id) {
                c.purpose = purpose;
            }
        })
    }

    fn invite(
        &self,
        c: &ConversationId,
        users: &[UserId],
    ) -> BoxFuture<'_, Result<crate::InviteReport, ProviderError>> {
        let (id, users) = (c.clone(), users.to_vec());
        self.m3(self.caps.channel_admin, Op::Admin, move |g| {
            g.calls.push(Call::Admin(crate::AdminCall::Invite {
                conversation: id.clone(),
                users: users.clone(),
            }));
            let mut r = crate::InviteReport::default();
            let inside = g.channel_members.entry(id.clone()).or_default();
            for u in users {
                if inside.contains(&u) {
                    r.failed
                        .push((u, ProviderError::NotAllowed("already_in_channel".into())));
                } else {
                    inside.push(u.clone());
                    r.added.push(u);
                }
            }
            let added = r.added.len() as u32;
            if let Some(c) = g.conversations.iter_mut().find(|c| c.id == id) {
                c.member_count = Some(c.member_count.unwrap_or(0) + added);
            }
            r
        })
    }

    fn remove_member(
        &self,
        c: &ConversationId,
        user: &UserId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, user) = (c.clone(), user.clone());
        self.m3(self.caps.remove_member, Op::Admin, move |g| {
            g.calls.push(Call::Admin(crate::AdminCall::Remove {
                conversation: id.clone(),
                user: user.clone(),
            }));
            if let Some(m) = g.channel_members.get_mut(&id) {
                m.retain(|u| *u != user);
            }
            if let Some(c) = g.conversations.iter_mut().find(|c| c.id == id) {
                c.member_count = c.member_count.map(|n| n.saturating_sub(1));
            }
        })
    }

    fn conversation_members(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Vec<UserId>, ProviderError>> {
        let id = c.clone();
        self.m3(self.caps.channel_admin, Op::Admin, move |g| {
            g.channel_members.get(&id).cloned().unwrap_or_default()
        })
    }

    /// Simple rules: lowercase, spaces as hyphens; letters, digits, `-`, `_`.
    fn check_channel_name(&self, typed: &str) -> crate::ChannelName {
        fake_channel_name(typed)
    }

    fn set_conversation_starred(
        &self,
        c: &ConversationId,
        starred: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let conversation = c.clone();
        self.m3(self.caps.conversation_stars, Op::Admin, move |g| {
            g.starred.retain(|c| *c != conversation);
            if starred {
                g.starred.push(conversation.clone());
            }
            g.calls.push(Call::SetConversationStarred {
                conversation,
                starred,
            });
        })
    }

    fn starred_conversations(&self) -> BoxFuture<'_, Result<Vec<ConversationId>, ProviderError>> {
        self.m3(self.caps.conversation_stars, Op::Starred, |g| {
            g.starred.clone()
        })
    }

    fn drafts(&self) -> BoxFuture<'_, Result<Vec<crate::RemoteDraft>, ProviderError>> {
        self.m3(self.caps.drafts_sync, Op::Drafts, |g| {
            g.calls.push(Call::ListDrafts);
            g.remote_drafts.clone()
        })
    }

    fn put_draft(
        &self,
        key: &crate::DraftKey,
        text: Option<&str>,
        edited: i64,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (key, text) = (key.clone(), text.map(str::to_string));
        self.m3(self.caps.drafts_sync, Op::PutDraft, move |g| {
            // The provider keeps what it was sent, as a real one does.
            g.remote_drafts.retain(|d| d.key != key);
            if let Some(t) = &text {
                g.remote_drafts.push(crate::RemoteDraft {
                    key: key.clone(),
                    text: Arc::from(t.as_str()),
                    updated: edited,
                });
            }
            g.calls.push(Call::PutDraft { key, text, edited });
        })
    }

    fn sidebar_sections(&self) -> BoxFuture<'_, Result<Vec<crate::RemoteSection>, ProviderError>> {
        self.lock().section_attempts += 1;
        self.m3(self.caps.sidebar_sections, Op::Sections, |g| {
            g.sections.clone()
        })
    }

    fn create_section(
        &self,
        name: &str,
        before: Option<&crate::RemoteSectionId>,
    ) -> BoxFuture<'_, Result<crate::RemoteSectionId, ProviderError>> {
        let (name, before) = (name.to_string(), before.cloned());
        self.lock().section_attempts += 1;
        self.m3_held_by(
            self.caps.sidebar_sections,
            Op::Sections,
            Op::SectionCreate,
            move |g| {
                g.next_section += 1;
                let id = crate::RemoteSectionId(format!("S{}", g.next_section));
                let at = before
                    .as_ref()
                    .and_then(|b| g.sections.iter().position(|s| s.id == *b))
                    .unwrap_or(g.sections.len());
                g.sections.insert(
                    at,
                    crate::RemoteSection {
                        id: id.clone(),
                        name: name.clone(),
                        conversations: Vec::new(),
                    },
                );
                g.calls.push(Call::CreateSection { name, before });
                Self::echo_upsert(g, &id);
                id
            },
        )
    }

    fn rename_section(
        &self,
        id: &crate::RemoteSectionId,
        name: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, name) = (id.clone(), name.to_string());
        self.lock().section_attempts += 1;
        Self::rejecting(self.m3(self.caps.sidebar_sections, Op::Sections, move |g| {
            let Some(s) = g.sections.iter_mut().find(|s| s.id == id) else {
                return Err(unknown_section(&id));
            };
            s.name = name.clone();
            g.calls.push(Call::RenameSection {
                id: id.clone(),
                name,
            });
            Self::echo_upsert(g, &id);
            Ok(())
        }))
    }

    fn move_section(
        &self,
        id: &crate::RemoteSectionId,
        before: Option<&crate::RemoteSectionId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, before) = (id.clone(), before.cloned());
        self.lock().section_attempts += 1;
        Self::rejecting(self.m3(self.caps.sidebar_sections, Op::Sections, move |g| {
            let Some(from) = g.sections.iter().position(|s| s.id == id) else {
                return Err(unknown_section(&id));
            };
            let s = g.sections.remove(from);
            let at = before
                .as_ref()
                .and_then(|b| g.sections.iter().position(|s| s.id == *b))
                .unwrap_or(g.sections.len());
            g.sections.insert(at, s);
            g.calls.push(Call::MoveSection {
                id: id.clone(),
                before,
            });
            Self::echo_upsert(g, &id);
            Ok(())
        }))
    }

    fn delete_section(
        &self,
        id: &crate::RemoteSectionId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        self.lock().section_attempts += 1;
        Self::rejecting(self.m3(self.caps.sidebar_sections, Op::Sections, move |g| {
            let n = g.sections.len();
            g.sections.retain(|s| s.id != id);
            if g.sections.len() == n {
                return Err(unknown_section(&id));
            }
            g.calls.push(Call::DeleteSection(id.clone()));
            if g.section_echo {
                let ev = crate::SectionChange::Deleted { id };
                Self::emit_locked(g, ProviderEvent::SectionChanged(ev));
            }
            Ok(())
        }))
    }

    fn move_section_conversation(
        &self,
        c: &ConversationId,
        from: Option<&crate::RemoteSectionId>,
        to: Option<&crate::RemoteSectionId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (conversation, from, to) = (c.clone(), from.cloned(), to.cloned());
        self.lock().section_attempts += 1;
        Self::rejecting(self.m3(self.caps.sidebar_sections, Op::Sections, move |g| {
            if let Some(id) = [&from, &to]
                .into_iter()
                .flatten()
                .find(|id| !g.sections.iter().any(|s| s.id == **id))
            {
                return Err(unknown_section(id));
            }
            if let Some(s) = g.sections.iter_mut().find(|s| Some(&s.id) == from.as_ref()) {
                s.conversations.retain(|x| *x != conversation);
            }
            if let Some(s) = g.sections.iter_mut().find(|s| Some(&s.id) == to.as_ref())
                && !s.conversations.contains(&conversation)
            {
                s.conversations.push(conversation.clone());
            }
            if g.section_echo {
                if let Some(from) = from.clone() {
                    let ev = crate::SectionChange::ConversationsRemoved {
                        id: from,
                        conversations: vec![conversation.clone()],
                    };
                    Self::emit_locked(g, ProviderEvent::SectionChanged(ev));
                }
                if let Some(to) = to.clone() {
                    let ev = crate::SectionChange::ConversationsAdded {
                        id: to,
                        conversations: vec![conversation.clone()],
                    };
                    Self::emit_locked(g, ProviderEvent::SectionChanged(ev));
                }
            }
            g.calls.push(Call::MoveSectionConversation {
                conversation,
                from,
                to,
            });
            Ok(())
        }))
    }

    fn dnd(&self) -> BoxFuture<'_, Result<DndStatus, ProviderError>> {
        self.m3(self.caps.dnd, Op::Dnd, |g| g.dnd.clone())
    }

    fn dnd_users(
        &self,
        users: &[UserId],
    ) -> BoxFuture<'_, Result<HashMap<UserId, DndStatus>, ProviderError>> {
        let users = users.to_vec();
        self.m3(self.caps.dnd, Op::DndUsers, move |g| {
            users
                .iter()
                .filter_map(|u| g.dnd_users.get(u).map(|d| (u.clone(), d.clone())))
                .collect()
        })
    }

    /// The fake has no clock: `snooze_until` is `minutes * 60`.
    fn snooze(&self, minutes: u32) -> BoxFuture<'_, Result<DndStatus, ProviderError>> {
        self.m3(self.caps.dnd, Op::Snooze, move |g| {
            g.dnd.snooze_until = Some(i64::from(minutes) * 60);
            g.calls.push(Call::Snooze(minutes));
            g.dnd.clone()
        })
    }

    fn end_snooze(&self) -> BoxFuture<'_, Result<DndStatus, ProviderError>> {
        self.m3(self.caps.dnd, Op::EndSnooze, |g| {
            g.dnd.snooze_until = None;
            g.calls.push(Call::EndSnooze);
            g.dnd.clone()
        })
    }

    fn notify_prefs(
        &self,
    ) -> BoxFuture<'_, Result<HashMap<ConversationId, ConversationPrefs>, ProviderError>> {
        self.m3(self.caps.notify_prefs, Op::NotifyPrefs, |g| {
            g.notify_prefs.clone()
        })
    }

    fn set_notify_prefs(
        &self,
        c: &ConversationId,
        p: ConversationPrefs,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        self.m3(self.caps.notify_prefs, Op::SetNotifyPrefs, move |g| {
            g.notify_prefs.insert(c.clone(), p);
            g.calls.push(Call::SetNotifyPrefs {
                conversation: c,
                prefs: p,
            });
        })
    }

    fn live_calls(&self) -> BoxFuture<'_, Result<Vec<LiveCall>, ProviderError>> {
        self.m3(self.caps.live_calls, Op::LiveCalls, |g| {
            g.live_calls.clone()
        })
    }

    fn decline_live_call(
        &self,
        c: &ConversationId,
        id: &LiveCallId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (conversation, id) = (c.clone(), id.clone());
        self.m3(self.caps.live_calls, Op::DeclineLiveCall, move |g| {
            g.calls.push(Call::DeclineLiveCall { conversation, id });
        })
    }

    fn invite_to_live_call(
        &self,
        c: &ConversationId,
        id: &LiveCallId,
        users: &[UserId],
    ) -> BoxFuture<'_, Result<crate::InviteReport, ProviderError>> {
        let (conversation, id, users) = (c.clone(), id.clone(), users.to_vec());
        self.m3(self.caps.live_call_invite, Op::InviteToLiveCall, move |g| {
            g.calls.push(Call::InviteToLiveCall {
                conversation: conversation.clone(),
                id: id.clone(),
                users: users.clone(),
            });
            let mut r = crate::InviteReport::default();
            let Some(l) = g
                .live_calls
                .iter_mut()
                .find(|l| l.conversation == conversation && l.id == id)
            else {
                for u in users {
                    r.failed
                        .push((u, ProviderError::NotAllowed("call_not_found".into())));
                }
                return r;
            };
            for u in users {
                if l.participants.contains(&u) {
                    r.failed
                        .push((u, ProviderError::NotAllowed("already_in_call".into())));
                } else {
                    r.added.push(u);
                }
            }
            let mut all = l.invited.to_vec();
            for u in &r.added {
                if !all.contains(u) {
                    all.push(u.clone());
                }
            }
            l.invited = all.into();
            r
        })
    }

    fn call_surface(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<CallSurface, ProviderError>> {
        let c = c.clone();
        let r = self.m3(self.caps.call_surface, Op::CallSurface, move |g| {
            g.calls.push(Call::CallSurface(c));
            match &g.surface {
                Some(f) => f(),
                None => Err(ProviderError::Unsupported),
            }
        });
        Box::pin(async move { r.await? })
    }

    fn native_call_join(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<NativeCallJoin, ProviderError>> {
        let c = c.clone();
        let me = self.lock().self_user.clone();
        let r = self.m3(self.caps.native_calls, Op::NativeCallJoin, move |g| {
            g.calls.push(Call::NativeCallJoin(c.clone()));
            Ok(fake_native_join(g, &c, me))
        });
        Box::pin(async move { r.await? })
    }

    fn native_call_start(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<NativeCallJoin, ProviderError>> {
        let c = c.clone();
        let me = self.lock().self_user.clone();
        let r = self.m3(self.caps.native_calls, Op::NativeCallStart, move |g| {
            g.calls.push(Call::NativeCallStart(c.clone()));
            Ok(fake_native_join(g, &c, me))
        });
        Box::pin(async move { r.await? })
    }

    fn relay_call_join(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<RelayCallJoin, ProviderError>> {
        let c = c.clone();
        let me = self.lock().self_user.clone();
        let r = self.m3(self.caps.relay_calls, Op::RelayCallJoin, move |g| {
            g.calls.push(Call::RelayCallJoin(c.clone()));
            // Fresh tickets on each join: numbered per relay join.
            let n = g
                .calls
                .iter()
                .filter(|k| matches!(k, Call::RelayCallJoin(_)))
                .count();
            let id = c.0.to_string();
            Ok(RelayCallJoin {
                call_id: format!("call-{id}").into(),
                user_id: me.map(|u| u.0.to_string()).unwrap_or_default().into(),
                transports: vec![RelayTransport {
                    kind: RelayTransportKind::WebSocket,
                    url: format!("wss://relay.example.test/v1/media/call-{id}").into(),
                    ticket: SecretText::new(format!("ticket-{id}-{n}")),
                }],
                max_bitrate_kbps: 2_500,
                // Which closes mean "come back" is the provider's protocol;
                // the fake has none.
                reconnect_close_codes: Vec::new(),
                e2ee: None,
                role: g.relay_role,
                // A role other than a meeting's is a webinar's: it has signals.
                signals: (g.relay_role != crate::CallRole::Panelist).then(|| g.signals()),
            })
        });
        Box::pin(async move { r.await? })
    }

    fn set_call_media(
        &self,
        c: &ConversationId,
        call: &str,
        media: crate::CallMedia,
        on: bool,
    ) -> BoxFuture<'_, Result<crate::CallMediaAnswer, ProviderError>> {
        let (c, call) = (c.clone(), call.to_owned());
        self.m3(self.caps.relay_calls, Op::SetCallMedia, move |g| {
            g.calls.push(Call::SetCallMedia {
                conversation: c,
                call,
                media,
                on,
            });
            if on && g.call_media_full.contains(&media) {
                crate::CallMediaAnswer::Full
            } else {
                crate::CallMediaAnswer::Allowed
            }
        })
    }

    fn start_webinar(
        &self,
        c: &ConversationId,
        w: &crate::WebinarStart,
    ) -> BoxFuture<'_, Result<RelayCallJoin, ProviderError>> {
        let (c, w) = (c.clone(), w.clone());
        let me = self.lock().self_user.clone();
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            g.calls.push(Call::StartWebinar {
                conversation: c.clone(),
                start: w,
            });
            let id = c.0.to_string();
            RelayCallJoin {
                call_id: format!("call-{id}").into(),
                user_id: me.map(|u| u.0.to_string()).unwrap_or_default().into(),
                transports: vec![RelayTransport {
                    kind: RelayTransportKind::WebSocket,
                    url: format!("wss://relay.example.test/v1/media/call-{id}").into(),
                    ticket: SecretText::new(format!("ticket-{id}-webinar")),
                }],
                max_bitrate_kbps: 2_500,
                reconnect_close_codes: Vec::new(),
                e2ee: None,
                role: crate::CallRole::Host,
                signals: Some(g.signals()),
            }
        })
    }

    fn set_call_role(
        &self,
        _c: &ConversationId,
        call: &str,
        user: &str,
        role: crate::CallRole,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (call, user) = (call.to_owned(), user.to_owned());
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            g.calls.push(Call::SetCallRole { call, user, role });
        })
    }

    fn call_attendees(
        &self,
        _c: &ConversationId,
        call: &str,
        cursor: Option<&str>,
    ) -> BoxFuture<'_, Result<crate::CallAttendeePage, ProviderError>> {
        let (call, cursor) = (call.to_owned(), cursor.map(str::to_owned));
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            let n = cursor
                .as_deref()
                .and_then(|c| c.strip_prefix('p'))
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0);
            g.calls.push(Call::CallAttendees { call, cursor });
            g.attendee_pages.get(n).cloned().unwrap_or_default()
        })
    }

    fn set_call_hand(
        &self,
        _c: &ConversationId,
        call: &str,
        up: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let call = call.to_owned();
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            g.calls.push(Call::SetCallHand { call, up });
        })
    }

    fn send_call_reaction(
        &self,
        _c: &ConversationId,
        call: &str,
        emoji: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (call, emoji) = (call.to_owned(), emoji.to_owned());
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            g.calls.push(Call::CallReaction { call, emoji });
        })
    }

    fn post_call_question(
        &self,
        _c: &ConversationId,
        call: &str,
        text: &str,
        anonymous: bool,
    ) -> BoxFuture<'_, Result<crate::CallQuestion, ProviderError>> {
        let (call, text) = (call.to_owned(), text.to_owned());
        let me = self.lock().self_user.clone();
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            g.next_id += 1;
            let q = crate::CallQuestion {
                id: format!("asked-{}", g.next_id),
                text: text.clone(),
                author: (!anonymous).then(|| me.map(|u| u.0.to_string()).unwrap_or_default()),
                anonymous,
                ts: g.next_id,
                mine: true,
                ..Default::default()
            };
            g.calls.push(Call::PostCallQuestion {
                call,
                text,
                anonymous,
            });
            q
        })
    }

    fn call_questions(
        &self,
        _c: &ConversationId,
        call: &str,
    ) -> BoxFuture<'_, Result<Vec<crate::CallQuestion>, ProviderError>> {
        let call = call.to_owned();
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            g.calls.push(Call::CallQuestions(call));
            g.questions.clone()
        })
    }

    fn vote_call_question(
        &self,
        _c: &ConversationId,
        call: &str,
        question: &str,
        on: bool,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (call, question) = (call.to_owned(), question.to_owned());
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            g.calls.push(Call::VoteCallQuestion { call, question, on });
        })
    }

    fn set_call_question_state(
        &self,
        _c: &ConversationId,
        call: &str,
        question: &str,
        state: crate::CallQuestionState,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (call, question) = (call.to_owned(), question.to_owned());
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            g.calls.push(Call::SetCallQuestionState {
                call,
                question,
                state,
            });
        })
    }

    fn delete_call_question(
        &self,
        _c: &ConversationId,
        call: &str,
        question: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (call, question) = (call.to_owned(), question.to_owned());
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            g.calls.push(Call::DeleteCallQuestion { call, question });
        })
    }

    fn remove_call_participant(
        &self,
        _c: &ConversationId,
        call: &str,
        user: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (call, user) = (call.to_owned(), user.to_owned());
        self.m3(self.caps.call_webinars, Op::Webinar, move |g| {
            g.calls.push(Call::RemoveCallParticipant { call, user });
        })
    }

    fn call_guest_link(
        &self,
        _c: &ConversationId,
        call: &str,
    ) -> BoxFuture<'_, Result<String, ProviderError>> {
        let call = call.to_owned();
        self.m3(self.caps.call_guests, Op::Webinar, move |g| {
            let url = format!("https://chat.example.test/call/{call}-guest");
            g.calls.push(Call::CallGuestLink(call));
            url
        })
    }

    fn leave_live_call(&self, c: &ConversationId) -> BoxFuture<'_, Result<(), ProviderError>> {
        let c = c.clone();
        self.m3(true, Op::LeaveLiveCall, move |g| {
            g.calls.push(Call::LeaveLiveCall(c));
        })
    }

    fn message(&self, id: &MessageId) -> BoxFuture<'_, Result<Message, ProviderError>> {
        let id = id.clone();
        let r = self.m3(true, Op::Message, move |g| {
            g.messages
                .get(&id.conversation)
                .and_then(|v| v.iter().find(|m| m.id == id).cloned())
                .ok_or_else(|| ProviderError::Other("not found".into()))
        });
        Box::pin(async move { r.await? })
    }

    fn conversation(
        &self,
        c: &ConversationId,
    ) -> BoxFuture<'_, Result<Conversation, ProviderError>> {
        let id = c.clone();
        let r = self.m3(self.caps.conversation_lookup, Op::Conversation, move |g| {
            g.conversations
                .iter()
                .find(|c| c.id == id)
                .cloned()
                .ok_or_else(|| ProviderError::Other("not found".into()))
        });
        Box::pin(async move { r.await? })
    }

    fn conversation_gone(&self, c: &Conversation) -> BoxFuture<'_, Result<bool, ProviderError>> {
        let id = c.id.clone();
        self.m3(self.caps.conversation_lookup, Op::Conversation, move |g| {
            !g.conversations.iter().any(|c| c.id == id && c.is_member)
        })
    }

    fn pins(&self, c: &ConversationId) -> BoxFuture<'_, Result<Vec<Pin>, ProviderError>> {
        let c = c.clone();
        self.m3(self.caps.pins, Op::Pins, move |g| {
            g.pins.get(&c).cloned().unwrap_or_default()
        })
    }

    fn set_pinned(&self, id: &MessageId, pinned: bool) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        self.m3(self.caps.pins, Op::SetPinned, move |g| {
            let by = g.self_user.clone();
            let list = g.pins.entry(id.conversation.clone()).or_default();
            list.retain(|p| p.message != id);
            if pinned {
                list.push(Pin {
                    message: id.clone(),
                    by,
                    at: 0,
                });
            }
            if let Some(m) = g
                .messages
                .get_mut(&id.conversation)
                .and_then(|v| v.iter_mut().find(|m| m.id == id))
            {
                m.pinned = pinned;
            }
            g.calls.push(Call::SetPinned { id, pinned });
        })
    }

    fn bookmarks(&self, c: &ConversationId) -> BoxFuture<'_, Result<Vec<Bookmark>, ProviderError>> {
        let c = c.clone();
        self.m3(self.caps.bookmarks, Op::Bookmarks, move |g| {
            g.bookmarks.get(&c).cloned().unwrap_or_default()
        })
    }

    fn add_bookmark(
        &self,
        c: &ConversationId,
        title: &str,
        link: &str,
    ) -> BoxFuture<'_, Result<Bookmark, ProviderError>> {
        let (c, title, link) = (c.clone(), title.to_owned(), link.to_owned());
        self.m3(self.caps.bookmarks, Op::AddBookmark, move |g| {
            g.next_id += 1;
            let b = Bookmark {
                id: BookmarkId(Arc::from(format!("bm-{}", g.next_id))),
                conversation: c.clone(),
                title: Arc::from(title.as_str()),
                link: Arc::from(link.as_str()),
                emoji: None,
            };
            g.bookmarks.entry(c.clone()).or_default().push(b.clone());
            g.calls.push(Call::AddBookmark {
                conversation: c,
                title,
                link,
            });
            b
        })
    }

    fn edit_bookmark(
        &self,
        c: &ConversationId,
        id: &BookmarkId,
        title: &str,
        link: &str,
    ) -> BoxFuture<'_, Result<Bookmark, ProviderError>> {
        let (c, id, title, link) = (c.clone(), id.clone(), title.to_owned(), link.to_owned());
        self.m3(self.caps.bookmarks, Op::EditBookmark, move |g| {
            let mut b = Bookmark {
                id: id.clone(),
                conversation: c.clone(),
                title: Arc::from(title.as_str()),
                link: Arc::from(link.as_str()),
                emoji: None,
            };
            if let Some(x) = g
                .bookmarks
                .get_mut(&c)
                .and_then(|v| v.iter_mut().find(|x| x.id == id))
            {
                x.title = b.title.clone();
                x.link = b.link.clone();
                b.emoji = x.emoji.clone();
            }
            g.calls.push(Call::EditBookmark {
                conversation: c,
                id,
                title,
                link,
            });
            b
        })
    }

    fn remove_bookmark(
        &self,
        c: &ConversationId,
        id: &BookmarkId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, id) = (c.clone(), id.clone());
        self.m3(self.caps.bookmarks, Op::RemoveBookmark, move |g| {
            if let Some(v) = g.bookmarks.get_mut(&c) {
                v.retain(|b| b.id != id);
            }
            g.calls.push(Call::RemoveBookmark {
                conversation: c,
                id,
            });
        })
    }

    fn saved(
        &self,
        filter: SavedFilter,
        _cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<SavedItem>, ProviderError>> {
        self.m3(self.caps.saved, Op::Saved, move |g| Page {
            items: g
                .saved
                .iter()
                .filter(|i| filter.admits(i))
                .cloned()
                .collect(),
            next: None,
        })
    }

    fn activity(
        &self,
        _cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<ActivityItem>, ProviderError>> {
        self.m3(self.caps.activity, Op::Activity, |g| {
            let mut items = g.activity.clone();
            items.sort_by(|a, b| b.at.cmp(&a.at));
            Page { items, next: None }
        })
    }

    fn mark_activity_read(&self, item: &ActivityItem) -> BoxFuture<'_, Result<(), ProviderError>> {
        let key = item.key.clone();
        self.m3(self.caps.activity, Op::MarkActivityRead, move |g| {
            if let Some(i) = g.activity.iter_mut().find(|i| i.key == key) {
                i.unread = false;
            }
            g.calls.push(Call::MarkActivityRead { key });
        })
    }

    fn update_saved(
        &self,
        id: &MessageId,
        change: SavedChange,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        self.m3(self.caps.saved_manage, Op::UpdateSaved, move |g| {
            if let Some(i) = g.saved.iter_mut().find(|s| s.message == id) {
                change.apply(i);
            }
            g.calls.push(Call::UpdateSaved { id, change });
        })
    }

    fn set_thread_followed(
        &self,
        root: &MessageId,
        follow: bool,
        _last_read: Option<&MessageTs>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let root = root.clone();
        self.m3(self.caps.thread_follow, Op::SetThreadFollowed, move |g| {
            g.calls.push(Call::SetThreadFollowed { root, follow });
        })
    }

    fn set_saved(&self, id: &MessageId, saved: bool) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        self.m3(self.caps.saved, Op::SetSaved, move |g| {
            g.saved.retain(|s| s.message != id);
            if saved {
                g.saved.push(SavedItem {
                    message: id.clone(),
                    saved_at: 0,
                    due: None,
                    done: false,
                    archived: false,
                });
            }
            if let Some(m) = g
                .messages
                .get_mut(&id.conversation)
                .and_then(|v| v.iter_mut().find(|m| m.id == id))
            {
                m.saved = saved;
            }
            g.calls.push(Call::SetSaved { id, saved });
        })
    }

    fn thread_inbox(
        &self,
        _cursor: Option<Arc<str>>,
    ) -> BoxFuture<'_, Result<Page<InboxThread>, ProviderError>> {
        self.m3(self.caps.thread_inbox, Op::ThreadInbox, |g| Page {
            items: g.inbox.clone(),
            next: None,
        })
    }

    fn live_call_url(&self, c: &ConversationId) -> Option<String> {
        self.caps
            .live_calls
            .then(|| format!("https://fake.example.test/live-call/{}", c.0))
    }

    fn app_url(&self, c: &ConversationId) -> Option<String> {
        self.caps
            .live_calls
            .then(|| format!("fake-app://open/{}", c.0))
    }

    fn conversation_web_url(&self, c: &ConversationId) -> Option<String> {
        let origin = self
            .lock()
            .web_origin
            .clone()
            .unwrap_or_else(|| "https://fake.example.test".into());
        Some(format!("{}/{}", origin.trim_end_matches('/'), c.0))
    }

    fn web_url(&self, id: &MessageId) -> Option<String> {
        let origin = self
            .lock()
            .web_origin
            .clone()
            .unwrap_or_else(|| "https://fake.example.test".into());
        Some(format!(
            "{}/{}/p{}",
            origin.trim_end_matches('/'),
            id.conversation.0,
            id.ts.0
        ))
    }

    fn web_origin(&self) -> Option<String> {
        self.lock().web_origin.clone()
    }

    fn reconnect_now(&self) {
        self.lock().calls.push(Call::ReconnectNow);
    }

    fn suspend(&self) {
        self.lock().calls.push(Call::Suspend);
    }

    fn typing(&self, conversation: &ConversationId, thread: Option<&MessageTs>) {
        if self.caps.typing {
            self.lock().calls.push(Call::Typing {
                conversation: conversation.clone(),
                thread: thread.cloned(),
            });
        }
    }

    fn events(&self) -> BoxStream<'static, ProviderEvent> {
        let (tx, rx) = mpsc::unbounded();
        let mut g = self.lock();
        for ev in g.backlog.drain(..) {
            let _ = tx.unbounded_send(ev);
        }
        g.subscribers.push(tx);
        rx.boxed()
    }
}

/// [`ProviderFactory`] for the fake: display name `"Fake"` (or the one set with
/// [`with_display_name`](Self::with_display_name)), no ext codec,
/// plain-text parser. `start` hands out the provider set with
/// [`with_provider`](Self::with_provider).
pub struct FakeFactory {
    id: ProviderId,
    display_name: &'static str,
    /// One per account; `with_provider` may be called several times.
    providers: Vec<Arc<FakeProvider>>,
    /// Message markup parser (plain text by default).
    parser: Option<Arc<dyn ContentParser>>,
    /// Scripted accounts; when set they replace the provider's own.
    accounts: Mutex<Option<Vec<AccountInfo>>>,
    removed: Mutex<Vec<WorkspaceKey>>,
    refusals: DeleteRefusals,
    permalink: Option<PermalinkParser>,
    link_schemes: &'static [&'static str],
    /// Accounts whose credential is reported missing.
    missing_credentials: Mutex<Vec<WorkspaceKey>>,
    /// Saved web origins by account (`account_web_origin`).
    account_origins: Vec<(WorkspaceKey, String)>,
    /// Accounts whose `start` fails, with the error it answers.
    start_errors: Mutex<Vec<(WorkspaceKey, ProviderError)>>,
    /// Accounts whose next `start` alone fails.
    first_start_errors: Mutex<Vec<(WorkspaceKey, ProviderError)>>,
}

/// Workspaces whose stored sign-in a [`FakeFactory`] refuses to delete. Clones
/// share it, so a test changes it after the factory moved into a registry.
#[derive(Clone, Default)]
pub struct DeleteRefusals(Arc<Mutex<Vec<WorkspaceKey>>>);

impl DeleteRefusals {
    pub fn refuse(&self, ws: WorkspaceKey) {
        self.0.lock().expect("fake factory lock").push(ws);
    }

    /// Deletes the sign-in of `ws` again from now on.
    pub fn allow(&self, ws: &WorkspaceKey) {
        self.0
            .lock()
            .expect("fake factory lock")
            .retain(|k| k != ws);
    }

    fn check(&self, ws: &WorkspaceKey) -> Result<(), ProviderError> {
        if self.0.lock().expect("fake factory lock").contains(ws) {
            return Err(ProviderError::Other("keychain refused".into()));
        }
        Ok(())
    }
}

type PermalinkParser = Arc<dyn Fn(&url::Url) -> Option<crate::ParsedPermalink> + Send + Sync>;

impl Default for FakeFactory {
    fn default() -> Self {
        Self {
            id: ProviderId("fake".into()),
            display_name: "Fake",
            providers: Vec::new(),
            parser: None,
            accounts: Mutex::new(None),
            removed: Mutex::new(Vec::new()),
            refusals: DeleteRefusals::default(),
            permalink: None,
            link_schemes: &[],
            missing_credentials: Mutex::new(Vec::new()),
            account_origins: Vec::new(),
            start_errors: Mutex::new(Vec::new()),
            first_start_errors: Mutex::new(Vec::new()),
        }
    }
}

impl FakeFactory {
    /// The provider's name as the app shows it.
    pub fn with_display_name(mut self, name: &'static str) -> Self {
        self.display_name = name;
        self
    }

    /// The saved web origin of `ws` (`account_web_origin`).
    pub fn with_account_origin(mut self, ws: WorkspaceKey, origin: &str) -> Self {
        self.account_origins.push((ws, origin.to_string()));
        self
    }

    /// Makes `start` of `ws` fail with `error`.
    pub fn with_start_error(self, ws: WorkspaceKey, error: ProviderError) -> Self {
        self.start_errors
            .lock()
            .expect("fake factory lock")
            .push((ws, error));
        self
    }

    /// Makes the first `start` of `ws` fail with `error`; the next one works.
    pub fn with_first_start_error(self, ws: WorkspaceKey, error: ProviderError) -> Self {
        self.first_start_errors
            .lock()
            .expect("fake factory lock")
            .push((ws, error));
        self
    }

    /// Reports the stored credential of `ws` as missing (`has_credential`).
    pub fn with_missing_credential(self, ws: WorkspaceKey) -> Self {
        self.remove_credential(ws);
        self
    }

    /// Drops the stored credential of `ws` from now on (`has_credential`).
    pub fn remove_credential(&self, ws: WorkspaceKey) {
        self.missing_credentials
            .lock()
            .expect("fake factory lock")
            .push(ws);
    }

    pub fn with_provider(mut self, p: Arc<FakeProvider>) -> Self {
        self.providers.push(p);
        self
    }

    /// Parse message text with `parser` instead of as plain text.
    pub fn with_parser(mut self, parser: Arc<dyn ContentParser>) -> Self {
        self.parser = Some(parser);
        self
    }

    pub fn with_permalink_parser(
        mut self,
        f: impl Fn(&url::Url) -> Option<crate::ParsedPermalink> + Send + Sync + 'static,
    ) -> Self {
        self.permalink = Some(Arc::new(f));
        self
    }

    /// Claims `schemes` as the provider's own link schemes.
    pub fn with_link_schemes(mut self, schemes: &'static [&'static str]) -> Self {
        self.link_schemes = schemes;
        self
    }

    /// Script the accounts (replaces the provider's own).
    pub fn set_accounts(&self, all: Vec<AccountInfo>) {
        *self.accounts.lock().expect("fake factory lock") = Some(all);
    }

    /// Which stored sign-ins this factory refuses to delete.
    pub fn delete_refusals(&self) -> DeleteRefusals {
        self.refusals.clone()
    }

    /// Workspaces `remove` deleted, in order.
    pub fn removed(&self) -> Vec<WorkspaceKey> {
        self.removed.lock().expect("fake factory lock").clone()
    }
}

impl ProviderFactory for FakeFactory {
    fn id(&self) -> &ProviderId {
        &self.id
    }

    fn display_name(&self) -> &str {
        self.display_name
    }

    fn accounts(&self) -> Vec<WorkspaceKey> {
        if let Some(a) = &*self.accounts.lock().expect("fake factory lock") {
            return a.iter().map(|i| i.key.clone()).collect();
        }
        self.providers
            .iter()
            .map(|p| p.workspace().clone())
            .collect()
    }

    fn account_info(&self) -> Vec<AccountInfo> {
        if let Some(a) = &*self.accounts.lock().expect("fake factory lock") {
            return a.clone();
        }
        self.accounts()
            .into_iter()
            .map(|key| AccountInfo {
                name: Arc::from(key.id.0.as_str()),
                key,
                org: None,
                icon: None,
            })
            .collect()
    }

    fn account_web_origin(&self, ws: &WorkspaceKey) -> Option<String> {
        self.account_origins
            .iter()
            .find(|(k, _)| k == ws)
            .map(|(_, o)| o.clone())
    }

    fn delete_sign_in(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), ProviderError>> {
        Box::pin(ready(self.refusals.check(ws)))
    }

    fn remove(&self, ws: &WorkspaceKey) -> BoxFuture<'_, Result<(), ProviderError>> {
        if let Err(e) = self.refusals.check(ws) {
            return Box::pin(ready(Err(e)));
        }
        if let Some(a) = &mut *self.accounts.lock().expect("fake factory lock") {
            a.retain(|i| &i.key != ws);
        }
        self.removed
            .lock()
            .expect("fake factory lock")
            .push(ws.clone());
        Box::pin(ready(Ok(())))
    }

    fn encoder(&self) -> Arc<dyn ContentEncoder> {
        Arc::new(PlainEncoder)
    }

    fn start(
        &self,
        ws: &WorkspaceKey,
    ) -> BoxFuture<'_, Result<Arc<dyn ChatProvider>, ProviderError>> {
        let failure = self
            .start_errors
            .lock()
            .expect("fake factory lock")
            .iter()
            .find(|(k, _)| k == ws)
            .map(|(_, e)| e.clone());
        if let Some(e) = failure {
            return Box::pin(ready(Err(e)));
        }
        {
            let mut first = self.first_start_errors.lock().expect("fake factory lock");
            if let Some(i) = first.iter().position(|(k, _)| k == ws) {
                return Box::pin(ready(Err(first.swap_remove(i).1)));
            }
        }
        let r = match self.providers.iter().find(|p| p.workspace() == ws) {
            Some(p) => Ok(p.clone() as Arc<dyn ChatProvider>),
            None => Err(ProviderError::Other("unknown workspace".into())),
        };
        Box::pin(ready(r))
    }

    fn ext_codec(&self) -> Arc<dyn ExtCodec> {
        Arc::new(NoExtCodec)
    }

    fn content_parser(&self) -> Arc<dyn ContentParser> {
        self.parser.clone().unwrap_or_else(|| Arc::new(PlainParser))
    }

    fn catalog(&self) -> &'static i18n::Catalog {
        fake_catalog()
    }

    fn parse_permalink(&self, url: &url::Url) -> Option<crate::ParsedPermalink> {
        self.permalink.as_ref().and_then(|f| f(url))
    }

    fn link_schemes(&self) -> &'static [&'static str] {
        self.link_schemes
    }

    fn has_credential(&self, ws: &WorkspaceKey) -> bool {
        !self
            .missing_credentials
            .lock()
            .expect("fake factory lock")
            .contains(ws)
    }
}
