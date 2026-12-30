//! Provider-neutral chat model, capabilities and the `ChatProvider` trait.
//!
//! Nothing provider-specific may appear here (see the boundary tests).

mod accounts;
mod activity;
mod aggregate;
mod app_commands;
mod avatar;
mod call_keys;
mod call_surface;
mod calls;
mod canvas;
mod caps;
mod channel_admin;
mod chart;
pub mod clock;
pub mod code_fence;
mod collections;
mod compose;
mod content;
mod dnd_logic;
mod drafts;
pub mod error_text;
mod ext;
mod files;
pub mod first_sync;
mod flight;
mod held;
mod ids;
mod initials;
mod interact;
mod jump;
mod lean;
pub mod links;
mod list_doc;
mod live_call;
mod live_calls_logic;
mod mark_read_queue;
mod members_logic;
mod message_events;
mod model;
pub mod notify;
mod outbox;
mod outbox_logic;
mod people;
mod person_search;
mod presence_logic;
mod profiles;
mod provider;
pub mod reactions;
mod reactions_logic;
mod reduce;
mod registry;
mod remind_when;
mod reminder;
mod reminders_logic;
mod rich;
pub mod rich_view;
mod saved;
mod schedule;
mod scheduling;
mod search;
mod search_query;
mod secret;
mod sections;
pub mod sidebar;
mod slash;
mod stars_logic;
mod state;
pub mod sync;
mod sync_types;
#[cfg(feature = "test-support")]
pub mod test_support;
mod thread_follow;
pub mod threads;
pub mod timeline;
mod typing;
pub mod unread;
mod user_groups;
mod webinar;
mod when_parse;
mod window;

pub use accounts::{AccountInfo, OrgInfo, launch_key};
pub use activity::{ACTIVITY_KEEP, ActivityItem, ActivityKind};
pub use aggregate::{
    AggregateRow, AggregateScheduled, HeldUnread, WorkspaceRef, all_mentions, all_scheduled,
    all_unreads, held_unread, unread_previews,
};
pub use app_commands::{AppCommand, AppCommandError, MAX_APP_COMMANDS};
pub use avatar::{
    AVATAR_LIGHTNESS, AVATAR_LIGHTNESS_HIGH_CONTRAST, AVATAR_SATURATION, avatar_argb, avatar_hue,
};
pub use call_keys::{
    CallE2eeJoin, CallKeyDelivery, CallKeyEvent, CallKeyPin, CallRosterDevice, CommitAnswer,
    CommitsAfter, GroupClaim, KeyFailure, OutgoingCommit,
};
pub use call_surface::{
    CALL_REACTIONS, CallData, CallGesture, CallGestureCodec, CallMedia, CallMediaAnswer,
    CallSurface, MediaCapability, NativeCallJoin, RelayCallJoin, RelayTransport,
    RelayTransportKind, SurfaceCookie,
};
pub use calls::{CallOutput, Load, Loaded, ProviderCall};
pub use canvas::Canvas;
pub use caps::Capabilities;
pub use channel_admin::{AdminCall, ChannelName, InviteReport, NameProblem};
pub use chart::{Chart, ChartKind, ChartSeries};
#[cfg(feature = "test-support")]
pub use clock::FixedNow;
pub use clock::{Now, SystemNow};
pub use compose::{
    ComposedSpan, ComposedText, ContentEncoder, PlainEncoder, UNDERLINE_MARK, spans_from_json,
    spans_to_json,
};
pub use content::{ContentParser, ExtCodec, ExtKind, NoExtCodec, PlainParser};
pub use dnd_logic::{DndDay, DndEnds, dnd_ends, dnd_starts};
pub use dnd_logic::{NotifyOverride, next_mute_deadline, notify_overrides};
pub use drafts::{
    DraftWrite, SHRUG, SHRUG_TEXT, can_send, draft_write, expand_shrug, placeholder_conversation,
    words_after,
};
pub use ext::ProviderExt;
pub use files::{
    ClipKind, FileKind, FileRef, Rendition, Upload, UploadSource, VideoInfo,
    tombstone as tombstone_file,
};
pub use ids::{ClientMsgId, ConversationId, FileId, MessageId, MessageTs, RemoteUrl, UserId};
pub use initials::initials;
pub use interact::{
    AppShortcut, ControlInput, Form, FormField, FormFieldKind, FormFieldValue, FormId, FormOutcome,
    FormValue, InteractBook, InteractFailure, PickKind, ShortcutScope, TextFormat,
    custom_emoji_inlines,
};
pub use list_doc::{
    ChoiceTone, ColumnKind, ColumnRole, ListCell, ListColumn, ListDoc, ListRow, MAX_LIST_ROWS,
    SortDir,
};
pub use live_call::{LiveCall, LiveCallId, LiveCallWebinar};
pub use live_calls_logic::{RING_TIMEOUT, Ring, RingEnd};
pub use mark_read_queue::MarkReadQueue;
#[cfg(feature = "test-support")]
pub use members_logic::MAX_BATCH as MEMBER_LOOKUP_BATCH;
pub use model::{
    AVATAR_LARGE_FROM_PX, Avatar, Bootstrap, Conversation, ConversationKind, ConversationMeta,
    DIRECT_MESSAGES_SHOWN, DeliveryState, HistoryPage, Member, Message, PersistOp, ProviderError,
    ProviderEvent,
};
pub use outbox::{DraftKey, OutboxItem, OutboxState, RemoteDraft};
pub use outbox_logic::{MAX_IN_FLIGHT, OutboxOp, RESTART_REASON};
pub use people::{
    ConversationPrefs, DndStatus, MAX_PROFILE_FIELD_DEFS, NotifyExtras, NotifyLevel,
    PresenceSetting, Profile, ProfileEdit, ProfileField, ProfileFieldDef, ProfileWriteKind, Status,
};
#[cfg(feature = "test-support")]
pub use person_search::people_tried;
pub use person_search::{PersonHit, PersonQuery, PersonTier, fold_into, found_person, person_text};
pub use presence_logic::{PRESENCE_DEBOUNCE, direct_peers};
#[cfg(feature = "test-support")]
pub use profiles::PROFILE_CACHE;
pub use profiles::{local_time, local_time_line, status_visible, zone_place};
pub use provider::{AROUND_MAX_PAGES, ChatProvider, ParsedPermalink, ProviderFactory};
pub use reactions::{CustomEmoji, Reaction};
pub use reduce::{Changed, Effect, Input, reduce};
pub use registry::ProviderRegistry;
pub use remind_when::{Due, RemindPreset, is_repeating_when, is_when, parse_when, split_when};
pub use reminder::{
    LinkText, REMINDER_EXCERPT_CHARS, Reminder, ReminderId, ReminderLink, ReminderRepeat, excerpt,
};
pub use reminders_logic::next_reminder_due;
pub use rich::{
    Block, Broadcast, CallCard, CallKind, Card, CellControl, CodeLink, Column, ColumnAlign,
    Columns, ContextItem, Control, ControlConfirm, ControlKind, ControlOption, ControlRef,
    ControlStyle, EmojiRef, GridLines, ImageRef, Inline, ListStyle, Mention, Picture, RichText,
    Style, Tile,
};
pub use saved::{Bookmark, BookmarkId, InboxThread, Pin, SavedChange, SavedFilter, SavedItem};
pub use schedule::{LocalSchedule, LocalScheduleState, ScheduleId, ScheduledMessage};
#[cfg(feature = "test-support")]
pub use scheduling::LATE_AFTER_SECS;
pub use scheduling::{
    MAX_AHEAD_DAYS, ScheduleError, parse_preset, schedule_zone, state_schedule_zone, validate,
};
pub use search::{
    AroundPage, FileHit, FileListQuery, Has, HitSource, MessageHit, Page, SearchQuery, SearchSort,
};
pub use search_query::{
    ParsedQuery, fold_diacritics, local_query, merge_hits, parse_query, query_tokens, resolve_query,
};
pub use secret::SecretText;
pub use sections::{RemoteSection, RemoteSectionId, SectionChange};
pub use slash::{
    MessageTarget, MsgTo, REMIND_USAGE, RemindTarget, SlashAction, SlashCommand, SlashError,
    parse_slash, slash_to_input,
};
/// Messages asked for per history page.
pub const HISTORY_PAGE: u32 = 50;

pub use held::MAX_HELD_WINDOWS;
pub use state::{Connection, SESSION_EXPIRY_LEAD_SECS, Session, WorkspaceState};
pub use sync_types::{Above, ConversationCounts, Gap, SearchHit};
pub use thread_follow::MAX_THREAD_FOLLOW;
pub use threads::ThreadWindow;
pub use typing::{TYPERS_MAX, TYPING_PLACES_MAX, TYPING_SEND_EVERY, TYPING_TTL, Typer};
pub use unread::{UnreadTotals, mentions_self};
pub use user_groups::{
    GroupMembers, MAX_GROUP_MEMBERS, MAX_USER_GROUPS, UserGroup, UserGroups, resolve_group_text,
};
pub use webinar::{
    CallAttendee, CallAttendeePage, CallQuestion, CallQuestionState, CallRole, CallSignal,
    CallSignals, WebinarStart,
};
pub use window::MessageWindow;
