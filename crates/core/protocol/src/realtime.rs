//! Realtime frames and events (§10).

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::{ActivityItem, ListRowComment, NotificationSettings, TrackerList};
use crate::{
    AppliedOp, Call, Content, Conversation, ConversationPrefs, Dnd, DocumentComment,
    DocumentSummary, Draft, EmailPrefs, Group, Id, Member, Message, Micros, Policies, Reaction,
    Reminder, Section, SidebarPrefs, WorkspaceInfo,
};

pub const CLOSE_TOKEN_EXPIRED: u16 = 4001;
pub const CLOSE_TOKEN_REVOKED: u16 = 4003;
pub const CLOSE_SLOW_CONSUMER: u16 = 4008;
pub const CLOSE_GOING_AWAY: u16 = 4010;
/// The media route refused the ticket (unknown, spent, expired, or its holder
/// is no longer in the call).
pub const CLOSE_MEDIA_TICKET: u16 = 4020;
/// The call or the person is at a media limit (people, sessions).
pub const CLOSE_MEDIA_LIMIT: u16 = 4021;
/// A media packet was over the size limit.
pub const CLOSE_MEDIA_PACKET: u16 = 4022;
/// The person left or was removed from the call, or the call ended.
pub const CLOSE_MEDIA_ENDED: u16 = 4023;

open_enum!(
    /// A durable event (§10.6). Unknown types are ignored by clients, not
    /// errors (R5): they arrive as `Unknown` with the raw frame.
    Event / KnownEvent {
    MessagePosted { message: Message } = "message_posted",
    MessageUpdated { message: Message } = "message_updated",
    MessageDeleted { conversation: Id, ts: Micros } = "message_deleted",
    ReactionChanged {
        conversation: Id, ts: Micros, reaction: Reaction, user: Id, added: bool
    } = "reaction_changed",
    ThreadUpdated {
        conversation: Id, root_ts: Micros, reply_count: u32,
        #[serde(default)] latest_reply: Option<Micros>,
        #[serde(default)] reply_users: Vec<Id>
    } = "thread_updated",
    ReadMarker { conversation: Id, ts: Micros, unread: bool, mentions: u32 } = "read_marker",
    MentionsChanged { conversation: Id, mentions: u32, ts: Micros } = "mentions_changed",
    ThreadInboxChanged {} = "thread_inbox_changed",
    ThreadReadMarker { conversation: Id, root_ts: Micros, ts: Micros } = "thread_read_marker",
    ConversationUpdated { conversation: Conversation } = "conversation_updated",
    ConversationRemoved { conversation: Id } = "conversation_removed",
    WorkspaceUpdated { workspace: WorkspaceInfo } = "workspace_updated",
    MemberUpdated { member: Member } = "member_updated",
    GroupUpdated { group: Group } = "group_updated",
    GroupRemoved { group: Id } = "group_removed",
    PrefsChanged { conversation: Id, prefs: ConversationPrefs } = "prefs_changed",
    DndChanged { user: Id, dnd: Dnd } = "dnd_changed",
    EmojiChanged {} = "emoji_changed",
    UserGroupsChanged {} = "user_groups_changed",
    FileDeleted { file: Id } = "file_deleted",
    PinsChanged { conversation: Id } = "pins_changed",
    BookmarksChanged { conversation: Id } = "bookmarks_changed",
    SavedChanged {} = "saved_changed",
    ScheduledChanged {} = "scheduled_changed",
    RemindersChanged {} = "reminders_changed",
    ReminderDue { reminder: Reminder } = "reminder_due",
    CallStarted { call: Call } = "call_started",
    CallUpdated { call: Call } = "call_updated",
    CallEnded {
        conversation: Id, call_id: Id,
        #[serde(default)] ended: Option<Micros>
    } = "call_ended",
    CallRing { conversation: Id, call_id: Id, from: Id } = "call_ring",
    CallRingCancelled { conversation: Id, call_id: Id, from: Id } = "call_ring_cancelled",
    /// A participant was removed from the call (`by`).
    CallParticipantRemoved { conversation: Id, call_id: Id, user: Id, by: Id } = "call_participant_removed",
    /// A guest is in a call's queue (§9.5.2).
    CallGuestWaiting { call: Id, guest: Id, display_name: String } = "call_guest_waiting",
    /// A member admitted a waiting guest.
    CallGuestAdmitted { call: Id, guest: Id } = "call_guest_admitted",
    /// A guest was denied, removed, left or the call ended under it.
    CallGuestLeft { call: Id, guest: Id } = "call_guest_left",
    DraftChanged {
        conversation: Id,
        #[serde(default)] thread_root: Option<Micros>,
        #[serde(default)] draft: Option<Draft>
    } = "draft_changed",
    StarsChanged { starred: Vec<Id> } = "stars_changed",
    SectionsChanged { sections: Vec<Section> } = "sections_changed",
    SidebarPrefsChanged { sidebar: SidebarPrefs } = "sidebar_prefs_changed",
    KeywordsChanged { keywords: Vec<String> } = "keywords_changed",
    EmailPrefsChanged { email: EmailPrefs } = "email_prefs_changed",
    PoliciesChanged { policies: Policies } = "policies_changed",
    CapabilitiesChanged { capabilities: Vec<String> } = "capabilities_changed",
    CommandsChanged {} = "commands_changed",
    SubscriptionDisabled {
        subscription: Id, bot: Id,
        #[serde(default)] reason: String
    } = "subscription_disabled",
    DocumentUpdated { document: DocumentSummary } = "document_updated",
    DocumentRemoved { document: Id } = "document_removed",
    DocumentOps {
        document: DocumentSummary,
        /// The revision this batch made.
        revision: u64,
        author: Id,
        ops: Vec<AppliedOp>
    } = "document_ops",
    DocumentCommentChanged {
        document: Id,
        /// `created`, `edited`, `resolved`, `reopened` or `deleted`.
        action: String,
        comment: DocumentComment
    } = "document_comment",
    ActivityAdded { item: Box<ActivityItem>, unread: u32 } = "activity_added",
    ActivityRead {
        #[serde(default)] ids: Vec<Id>,
        #[serde(default)] all: bool,
        unread: u32
    } = "activity_read",
    SavedDue {
        conversation: Id, ts: Micros,
        #[serde(default)] due: Option<Micros>
    } = "saved_due",
    NotificationSettingsChanged { settings: NotificationSettings } = "notification_settings_changed",
    FileUpdated { file: Id } = "file_updated",
    PreferencesChanged { preferences: serde_json::Map<String, Value> } = "preferences_changed",
    ShortcutsChanged {} = "shortcuts_changed",
    WorkflowChanged { workflow: Id } = "workflow_changed",
    InviteRequestAdded { id: Id } = "invite_request_added",
    InviteRequestDecided { id: Id, state: String } = "invite_request_decided",
    TemplatesChanged {} = "templates_changed",
    ListUpdated { list: TrackerList } = "list_updated",
    ListRemoved { list: Id } = "list_removed",
    ListRowCommentChanged {
        list: Id, row: Id,
        /// `created`, `edited` or `deleted`.
        action: String,
        comment: ListRowComment,
        comment_count: u32
    } = "list_row_comment",
});

open_enum!(
    /// An ephemeral event: never replayed, no `seq`.
    Ephemeral / KnownEphemeral {
    Typing {
        conversation: Id, user: Id,
        #[serde(default)] thread_root: Option<Micros>
    } = "typing",
    Presence { user: Id, active: bool } = "presence",
    CallState {
        call: Id, conversation: Id, user: Id,
        #[serde(default)] muted: bool,
        #[serde(default)] camera: bool,
        #[serde(default)] screen: bool,
        #[serde(default)] hand: bool
    } = "call_state",
    CallReaction { call: Id, user: Id, emoji: String, ts: Micros } = "call_reaction",
    /// A device's key package reached the call's group (P§9.5.3). Never
    /// replayed: an offline device fetches the group another way.
    CallE2eeKeyPackage {
        call: Id, device: Id, user: Id, key_package: String,
        /// The sender's identity key, for a webinar attendee (not on the
        /// call's roster, P§9.5.5).
        #[serde(default, skip_serializing_if = "Option::is_none")] identity_key: Option<String>
    } = "call_e2ee_key_package",
    /// A webinar's audience size changed (P§9.5.5), at most once a second.
    CallAudience { call: Id, conversation: Id, attendees: u32, hands: u32 } = "call_audience",
    /// Someone's role in a webinar changed, to that person's sockets.
    CallRole { call: Id, user: Id, role: String, by: Id } = "call_role",
    /// An attendee raised or lowered a hand, to the stage only.
    CallHand { call: Id, user: Id, hand: bool, ts: Micros } = "call_hand",
    /// A question was asked, changed or deleted.
    CallQuestion { call: Id, question: crate::CallQuestion } = "call_question",
    /// Vote counts that changed, at most once a second.
    CallQuestionVotes { call: Id, votes: std::collections::BTreeMap<Id, u32> } = "call_question_votes",
    /// The audience's reactions summed per emoji, at most once a second.
    CallReactions { call: Id, counts: std::collections::BTreeMap<String, u32>, ts: Micros } = "call_reactions",
    /// An accepted commit, to the group's devices except its author.
    CallE2eeCommit { call: Id, epoch: u64, commit: String } = "call_e2ee_commit",
    /// The call's group was replaced by a fresh one (P§9.5.3): every device
    /// but the claimant rejoins it. Never replayed.
    CallE2eeGroupReset { call: Id, group_id: String } = "call_e2ee_group",
    /// The Welcome for the named new devices.
    CallE2eeWelcome { call: Id, epoch: u64, welcome: String } = "call_e2ee_welcome",
    DocumentPresence {
        document: Id, user: Id, state: String,
        #[serde(default)] block: Option<Id>
    } = "document_presence",
    EphemeralMessage {
        conversation: Id,
        #[serde(default)] thread_ts: Option<Micros>,
        bot: Id,
        #[serde(default)] text: String,
        #[serde(default)] content: Option<Content>
    } = "ephemeral_message",
    CommandInvoked {
        invocation: Id, command: String,
        #[serde(default)] text: String,
        conversation: Id,
        #[serde(default)] thread_ts: Option<Micros>,
        user: Id, response: String, deadline: Micros
    } = "command_invoked",
    InteractionReceived {
        interaction: Id, user: Id, conversation: Id,
        message: crate::InteractionMessage, action: crate::InteractionAction,
        response: String, deadline: Micros
    } = "interaction",
    FormOpened {
        form: Id, title: String,
        #[serde(default)] fields: Value,
        #[serde(default)] submit_label: String,
        expires: Micros,
        #[serde(default)] source: Option<Value>,
        #[serde(default, skip_serializing_if = "Value::is_null")] blocks: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")] view: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")] hash: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] depth: Option<u32>
    } = "form_opened",
    FormErrors {
        form: Id,
        #[serde(default)] errors: Value,
        title: String,
        #[serde(default)] fields: Value,
        #[serde(default)] submit_label: String,
        expires: Micros,
        #[serde(default, skip_serializing_if = "Value::is_null")] blocks: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")] view: Option<Id>,
        #[serde(default, skip_serializing_if = "Option::is_none")] hash: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")] depth: Option<u32>
    } = "form_errors",
    /// A bot replaced the contents of a view (9.12, modal views); `form` is
    /// set only when the view has a new handle.
    FormUpdated {
        #[serde(default, skip_serializing_if = "Option::is_none")] form: Option<Id>,
        view: Id, hash: String, depth: u32, title: String,
        #[serde(default)] fields: Value,
        #[serde(default)] submit_label: String,
        #[serde(default, skip_serializing_if = "Value::is_null")] blocks: Value,
        expires: Micros
    } = "form_updated",
    /// A view left the stack (`reason` is `cancelled`).
    FormClosed {
        view: Id, reason: String,
        #[serde(default)] depth: u32
    } = "form_closed",
});

open_enum!(
    /// Frames a client sends (§10.4).
    ClientFrame / KnownClientFrame {
    PresenceSubscribe { users: Vec<Id> } = "presence_subscribe",
    Ping {} = "ping",
    /// The person is using this device (§9.60.3): the server keeps one
    /// last-active time per device, so a push to their phone can wait for the
    /// desktop to go idle.
    Active {} = "active",
});

/// A durable frame: an event with its log position.
#[derive(Clone, Debug, PartialEq)]
pub struct DurableEvent {
    pub seq: u64,
    pub event: Event,
}

impl Serialize for DurableEvent {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut v = serde_json::to_value(&self.event).map_err(serde::ser::Error::custom)?;
        match v.as_object_mut() {
            Some(o) => o.insert("seq".into(), self.seq.into()),
            None => return Err(serde::ser::Error::custom("event is not an object")),
        };
        v.serialize(s)
    }
}

impl<'de> Deserialize<'de> for DurableEvent {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let seq = v
            .get("seq")
            .and_then(Value::as_u64)
            .ok_or_else(|| D::Error::custom("missing seq"))?;
        let event = Event::deserialize(&v).map_err(D::Error::custom)?;
        Ok(Self { seq, event })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type")]
enum Control {
    #[serde(rename = "hello")]
    Hello { seq: u64, epoch: String },
    #[serde(rename = "reset")]
    Reset { reason: String },
    #[serde(rename = "pong")]
    Pong {},
}

/// Any frame the server sends.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum ServerFrame {
    Hello { seq: u64, epoch: String },
    Reset { reason: String },
    Pong,
    Event(DurableEvent),
    Ephemeral(Ephemeral),
}

impl Serialize for ServerFrame {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Hello { seq, epoch } => Control::Hello {
                seq: *seq,
                epoch: epoch.clone(),
            }
            .serialize(s),
            Self::Reset { reason } => Control::Reset {
                reason: reason.clone(),
            }
            .serialize(s),
            Self::Pong => Control::Pong {}.serialize(s),
            Self::Event(e) => e.serialize(s),
            Self::Ephemeral(e) => e.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for ServerFrame {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let ty = v.get("type").and_then(Value::as_str);
        if matches!(ty, Some("hello" | "reset" | "pong")) {
            return Ok(match Control::deserialize(&v).map_err(D::Error::custom)? {
                Control::Hello { seq, epoch } => Self::Hello { seq, epoch },
                Control::Reset { reason } => Self::Reset { reason },
                Control::Pong {} => Self::Pong,
            });
        }
        if v.get("seq").is_some() {
            Ok(Self::Event(
                DurableEvent::deserialize(&v).map_err(D::Error::custom)?,
            ))
        } else {
            Ok(Self::Ephemeral(
                Ephemeral::deserialize(&v).map_err(D::Error::custom)?,
            ))
        }
    }
}
