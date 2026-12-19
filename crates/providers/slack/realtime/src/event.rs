//! Typed frames of the session websocket
//! (`docs/providers/slack/web-client/realtime.md`).
//!
//! Parsing is total: a frame is a known variant, `Unknown` (kept byte-for-byte)
//! or a `FrameError`. It never panics. Message and user payloads are typed
//! with `slack_api`'s `Message` and `User`.

use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use slack_api::{DndRaw, Message, ThreadCounts, User};

use crate::huddle::HuddleEvent;

/// Most ids a single `presence_sub` frame carries.
pub const PRESENCE_SUB_MAX_IDS: usize = 750;

/// Preference names whose change means the notification prefs changed.
pub const NOTIFY_PREF_NAMES: [&str; 3] = [
    "all_notifications_prefs",
    "muted_channels",
    "highlight_words",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Active,
    Away,
}

#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    #[error("frame is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("frame is not a JSON object with a string `type`")]
    NoType,
    #[error("`{kind}` frame lacks or mistypes `{field}`")]
    Field { kind: String, field: &'static str },
}

#[derive(Debug, Clone)]
pub enum SlackEvent {
    Hello,
    /// A new message; `message` is the whole frame (message fields at top level).
    Message {
        channel: String,
        message: Box<Message>,
    },
    /// `message` is the edited message (the frame's inner `message`).
    MessageChanged {
        channel: String,
        message: Box<Message>,
    },
    /// Subtype `message_replied`: the thread root with updated reply fields.
    MessageReplied {
        channel: String,
        message: Box<Message>,
    },
    MessageDeleted {
        channel: String,
        deleted_ts: String,
    },
    /// `channel_marked`, `im_marked`, `group_marked` and `mpim_marked`.
    ChannelMarked {
        channel: String,
        ts: String,
    },
    /// `im_open`, `im_close`, `mpim_open`, `mpim_close` and `mpim_joined`: a
    /// direct or group conversation was opened (`open`) or closed (hidden) for
    /// the signed-in user. `member` is set by `mpim_joined` (the user was
    /// added to a group).
    ConversationOpen {
        channel: String,
        open: bool,
        member: bool,
    },
    /// A thread's read position moved (`ts` is the last read reply).
    ThreadMarked {
        channel: String,
        thread_ts: String,
        ts: String,
    },
    /// `reaction` may carry a `::skin-tone-N` suffix.
    ReactionAdded {
        user: String,
        reaction: String,
        channel: String,
        ts: String,
    },
    ReactionRemoved {
        user: String,
        reaction: String,
        channel: String,
        ts: String,
    },
    FileShared {
        file_id: String,
    },
    FileChange {
        file_id: String,
    },
    FileDeleted {
        file_id: String,
    },
    EmojiChanged,
    /// `apps_changed`, `app_actions_updated`, `apps_installed`, `apps_uninstalled`
    /// (2026-12-15 capture, fixtures/app-commands): an app was added, removed
    /// or changed what it offers, so the slash command list is stale.
    AppsChanged,
    /// `subteam_created` / `subteam_updated` (UNVERIFIED, synthetic): a user group
    /// was created, renamed or deleted (`deleted`: `date_delete` is set). `users`
    /// is `None` when the frame leaves the member ids out.
    UserGroupUpserted {
        id: String,
        handle: String,
        name: String,
        description: String,
        deleted: bool,
        user_count: u32,
        users: Option<Vec<String>>,
        /// `subteam_created` (a new group) rather than an update.
        created: bool,
    },
    /// `subteam_members_changed` (UNVERIFIED, synthetic).
    UserGroupMembersChanged {
        id: String,
        added: Vec<String>,
        removed: Vec<String>,
    },
    /// `subteam_self_added` / `subteam_self_removed` (UNVERIFIED, synthetic): the
    /// signed-in user joined or left the group.
    UserGroupSelf {
        id: String,
        joined: bool,
    },
    /// `activity` with subtype `activity_updated` (captured 2026-12-15): one activity feed
    /// item, new or changed. Other subtypes stay `Unknown`.
    ActivityUpdated {
        entry: Box<slack_api::ActivityRaw>,
    },
    /// `activity` with subtype `activity_deleted` and its `key`: the item is gone.
    ActivityDeleted {
        key: String,
    },
    /// A message was pinned (`pin_added`).
    PinAdded {
        channel: String,
        ts: String,
    },
    PinRemoved {
        channel: String,
        ts: String,
    },
    /// `bookmark_added`, `bookmark_updated` and `bookmark_removed` (captured 2026-12-13;
    /// `bookmark_added` and `bookmark_updated` carry `title` and `link`, but a client
    /// still reads the bar again). `bookmark_changed`
    /// is also accepted.
    BookmarksChanged {
        channel: String,
    },
    /// A message star (`star_added`, `star_removed`; UNVERIFIED).
    SavedChanged,
    /// A conversation was starred or unstarred (`star_added`, `star_removed`
    /// with a `channel`, `im` or `group` item; captured 2026-12-13).
    ConversationStarred {
        channel: String,
        starred: bool,
    },
    /// `saved_added`, `saved_updated` (captured 2026-12) and `saved_deleted` (assumed): a Later
    /// item, so a reminder, changed on some device. The frame carries the item and counts, but
    /// the provider re-reads the list.
    SavedItemChanged,
    /// `channel_section_upserted` (captured 2026-12-11): a sidebar section was
    /// created, renamed or moved. `next` is the section below it in the whole
    /// list, system sections included; `kind` is `standard` for the user's own.
    SectionUpserted {
        id: String,
        name: String,
        emoji: String,
        kind: String,
        next: Option<String>,
    },
    SectionDeleted {
        id: String,
    },
    /// `channel_sections_channels_upserted`: conversations put in a section.
    SectionChannelsAdded {
        id: String,
        channels: Vec<String>,
    },
    /// `channel_sections_channels_removed`.
    SectionChannelsRemoved {
        id: String,
        channels: Vec<String>,
    },
    /// `draft_create` or `draft_update` (captured 2026-12-15): the whole draft.
    /// `event_ts` is the server time of the change.
    DraftUpserted {
        draft: Box<slack_api::DraftRaw>,
        event_ts: String,
    },
    /// `draft_delete`: the draft is gone (the frame carries only its id).
    DraftDeleted {
        id: String,
        event_ts: String,
    },
    /// `draft_send`: the draft was sent as a message (its id only).
    DraftSent {
        id: String,
        event_ts: String,
    },
    /// A `thread_subscribed` without its subscription: the Threads view is stale.
    ThreadInboxChanged,
    /// `update_global_thread_state` (captured): the whole unread thread state, per
    /// conversation. Also makes the Threads view stale.
    ThreadState(Box<ThreadCounts>),
    /// `thread_subscribed` (captured): the thread's subscription, `active` when the user
    /// follows it. Also makes the Threads view stale.
    ThreadSubscribed {
        channel: String,
        thread_ts: String,
        active: bool,
    },
    /// Team renamed (UNVERIFIED: public docs shape, synthetic fixture).
    TeamRename {
        name: String,
    },
    UserTyping {
        channel: String,
        user: String,
        thread_ts: Option<String>,
    },
    PresenceChange {
        users: Vec<String>,
        presence: Presence,
    },
    /// `channel_rename` / `group_rename`: the channel object with its new name.
    ChannelRenamed {
        channel: String,
        name: String,
    },
    /// `channel_archive` / `group_archive` (`archived`) and the `unarchive` pair.
    ChannelArchived {
        channel: String,
        archived: bool,
    },
    /// `channel_left` / `group_left`: the signed-in user left (here or elsewhere).
    ChannelLeft {
        channel: String,
    },
    MemberJoined {
        channel: String,
        user: String,
    },
    MemberLeft {
        channel: String,
        user: String,
    },
    UserChange {
        user: Box<User>,
    },
    /// Own DND changed (`dnd_updated`). `user` is empty when the frame lacks it: the
    /// provider fills in the signed-in user.
    DndUpdated {
        user: String,
        dnd: DndRaw,
    },
    /// Another user's DND changed.
    DndUpdatedUser {
        user: String,
        dnd: DndRaw,
    },
    /// A user preference changed; `value` is the frame's raw value.
    PrefChange {
        name: String,
        value: Box<RawValue>,
    },
    /// `sh_room_*`, `ended_huddle_update`, `user_huddle_changed`, `huddle_invite_cancel`.
    Huddle {
        event: Box<HuddleEvent>,
    },
    /// An app opened a dialog; `view` is the frame's `view` object.
    ViewOpened {
        view: Box<RawValue>,
        /// The `client_token` of the request that opened it, when the frame has one.
        client_token: Option<String>,
    },
    /// An open dialog was replaced; same shape as `ViewOpened`.
    ViewUpdated {
        view: Box<RawValue>,
    },
    Pong {
        reply_to: u64,
    },
    /// The URL is a credential: never log it.
    ReconnectUrl {
        url: String,
    },
    Goodbye,
    Error {
        msg: String,
    },
    Unknown {
        kind: String,
        raw: Box<RawValue>,
    },
}

fn field<'a>(kind: &'a str, name: &'static str) -> impl FnOnce() -> FrameError + 'a {
    move || FrameError::Field {
        kind: kind.to_string(),
        field: name,
    }
}

fn str_of(v: &Value, kind: &str, name: &'static str) -> Result<String, FrameError> {
    v.get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(field(kind, name))
}

/// A JSON array of strings (other entries dropped); `None` for anything else.
fn strings_of(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    })
}

/// A number or numeric string, else 0.
fn number_of(v: Option<&Value>) -> u64 {
    v.and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    })
    .unwrap_or(0)
}

/// A channel given as `"C1"` or `{"id":"C1"}`.
fn channel_of(v: &Value, kind: &str) -> Result<String, FrameError> {
    match v.get("channel") {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(o) => o
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(field(kind, "channel")),
        None => Err(field(kind, "channel")()),
    }
}

fn typed_of<T: serde::de::DeserializeOwned>(
    v: &Value,
    kind: &str,
    name: &'static str,
) -> Result<Box<T>, FrameError> {
    let inner = v.get(name).ok_or_else(field(kind, name))?;
    Ok(Box::new(T::deserialize(inner)?))
}

/// A frame's `item` when it is a message (not a file or other item).
fn message_item(v: &Value) -> Option<&Value> {
    let item = v.get("item")?;
    (item.get("type").and_then(Value::as_str) == Some("message")).then_some(item)
}

/// A reaction frame's target; `None` for non-message items (files).
fn reaction_target(v: &Value) -> Option<(String, String)> {
    let item = message_item(v)?;
    Some((
        item.get("channel")?.as_str()?.to_string(),
        item.get("ts")?.as_str()?.to_string(),
    ))
}

/// The conversation a star frame's `item` points at (a channel, direct or group item).
fn conversation_item(v: &Value) -> Option<String> {
    let item = v.get("item")?;
    matches!(
        item.get("type").and_then(Value::as_str),
        Some("channel" | "im" | "group")
    )
    .then(|| item.get("channel")?.as_str().map(str::to_string))?
}

/// The message a pin or star frame's `item` points at; `None` for files and other items.
fn item_message(v: &Value) -> Option<(String, String)> {
    let item = message_item(v)?;
    let channel = item
        .get("channel")
        .or_else(|| v.get("channel_id"))?
        .as_str()?
        .to_string();
    let ts = item.get("message")?.get("ts")?.as_str()?.to_string();
    Some((channel, ts))
}

pub fn parse_frame(text: &str) -> Result<SlackEvent, FrameError> {
    let v: Value = serde_json::from_str(text)?;
    let kind = v
        .get("type")
        .and_then(Value::as_str)
        .ok_or(FrameError::NoType)?;
    let whole = || RawValue::from_string(text.to_string());
    let unknown = || -> Result<SlackEvent, FrameError> {
        Ok(SlackEvent::Unknown {
            kind: kind.to_string(),
            raw: whole()?,
        })
    };
    Ok(match kind {
        "hello" => SlackEvent::Hello,
        "goodbye" => SlackEvent::Goodbye,
        "pong" => SlackEvent::Pong {
            reply_to: v
                .get("reply_to")
                .and_then(Value::as_u64)
                .ok_or_else(field(kind, "reply_to"))?,
        },
        "reconnect_url" => SlackEvent::ReconnectUrl {
            url: str_of(&v, kind, "url")?,
        },
        "error" => {
            let e = v.get("error").unwrap_or(&v);
            SlackEvent::Error {
                msg: e
                    .get("msg")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            }
        }
        "message" => {
            let channel = str_of(&v, kind, "channel")?;
            match v.get("subtype").and_then(Value::as_str) {
                Some("message_changed") => SlackEvent::MessageChanged {
                    channel,
                    message: typed_of(&v, kind, "message")?,
                },
                Some("message_replied") => SlackEvent::MessageReplied {
                    channel,
                    message: typed_of(&v, kind, "message")?,
                },
                Some("message_deleted") => SlackEvent::MessageDeleted {
                    channel,
                    deleted_ts: str_of(&v, kind, "deleted_ts")?,
                },
                _ => SlackEvent::Message {
                    channel,
                    message: Box::new(Message::deserialize(&v)?),
                },
            }
        }
        "channel_marked" | "im_marked" | "group_marked" | "mpim_marked" => {
            SlackEvent::ChannelMarked {
                channel: str_of(&v, kind, "channel")?,
                ts: str_of(&v, kind, "ts")?,
            }
        }
        "im_open" | "im_close" | "mpim_open" | "mpim_close" | "mpim_joined" => {
            SlackEvent::ConversationOpen {
                channel: channel_of(&v, kind)?,
                open: !kind.ends_with("_close"),
                member: kind == "mpim_joined",
            }
        }
        "thread_marked" => {
            let sub = v
                .get("subscription")
                .ok_or_else(field(kind, "subscription"))?;
            SlackEvent::ThreadMarked {
                channel: str_of(sub, kind, "channel")?,
                thread_ts: str_of(sub, kind, "thread_ts")?,
                ts: str_of(sub, kind, "last_read")?,
            }
        }
        "reaction_added" | "reaction_removed" => match reaction_target(&v) {
            Some((channel, ts)) => {
                let user = str_of(&v, kind, "user")?;
                let reaction = str_of(&v, kind, "reaction")?;
                if kind == "reaction_added" {
                    SlackEvent::ReactionAdded {
                        user,
                        reaction,
                        channel,
                        ts,
                    }
                } else {
                    SlackEvent::ReactionRemoved {
                        user,
                        reaction,
                        channel,
                        ts,
                    }
                }
            }
            None => unknown()?,
        },
        "file_shared" => SlackEvent::FileShared {
            file_id: str_of(&v, kind, "file_id")?,
        },
        "file_change" => SlackEvent::FileChange {
            file_id: str_of(&v, kind, "file_id")?,
        },
        "file_deleted" => SlackEvent::FileDeleted {
            file_id: str_of(&v, kind, "file_id")?,
        },
        "emoji_changed" => SlackEvent::EmojiChanged,
        "apps_changed" | "app_actions_updated" | "apps_installed" | "apps_uninstalled" => {
            SlackEvent::AppsChanged
        }
        "subteam_created" | "subteam_updated" => {
            let g = v.get("subteam").ok_or_else(field(kind, "subteam"))?;
            let text = |k: &str| {
                g.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            SlackEvent::UserGroupUpserted {
                id: text("id"),
                handle: text("handle"),
                name: text("name"),
                description: text("description"),
                deleted: number_of(g.get("date_delete")) != 0,
                user_count: u32::try_from(number_of(g.get("user_count"))).unwrap_or(u32::MAX),
                users: g.get("users").and_then(strings_of),
                created: kind == "subteam_created",
            }
        }
        "subteam_members_changed" => SlackEvent::UserGroupMembersChanged {
            id: v
                .get("subteam_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            added: v
                .get("added_users")
                .and_then(strings_of)
                .unwrap_or_default(),
            removed: v
                .get("removed_users")
                .and_then(strings_of)
                .unwrap_or_default(),
        },
        "subteam_self_added" | "subteam_self_removed" => SlackEvent::UserGroupSelf {
            id: v
                .get("subteam_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            joined: kind == "subteam_self_added",
        },
        "activity" => match v.get("subtype").and_then(Value::as_str) {
            Some("activity_updated") => {
                match v.get("entry").and_then(slack_api::ActivityRaw::from_json) {
                    Some(entry) => SlackEvent::ActivityUpdated {
                        entry: Box::new(entry),
                    },
                    None => unknown()?,
                }
            }
            Some("activity_deleted") => match v
                .get("key")
                .and_then(Value::as_str)
                .filter(|k| !k.is_empty())
            {
                Some(key) => SlackEvent::ActivityDeleted {
                    key: key.to_string(),
                },
                None => unknown()?,
            },
            _ => unknown()?,
        },
        "pin_added" | "pin_removed" => match item_message(&v) {
            Some((channel, ts)) => {
                if kind == "pin_added" {
                    SlackEvent::PinAdded { channel, ts }
                } else {
                    SlackEvent::PinRemoved { channel, ts }
                }
            }
            None => unknown()?,
        },
        "bookmark_added" | "bookmark_updated" | "bookmark_changed" | "bookmark_removed" => {
            SlackEvent::BookmarksChanged {
                // The capture carries `channel`; the older synthetic frames `channel_id`.
                channel: str_of(&v, kind, "channel").or_else(|_| str_of(&v, kind, "channel_id"))?,
            }
        }
        "saved_added" | "saved_updated" | "saved_deleted" => SlackEvent::SavedItemChanged,
        "star_added" | "star_removed" => match item_message(&v) {
            Some(_) => SlackEvent::SavedChanged,
            None => match conversation_item(&v) {
                Some(channel) => SlackEvent::ConversationStarred {
                    channel,
                    starred: kind == "star_added",
                },
                None => unknown()?,
            },
        },
        "channel_section_upserted" => SlackEvent::SectionUpserted {
            id: str_of(&v, kind, "channel_section_id")?,
            name: str_of(&v, kind, "name")?,
            emoji: v
                .get("emoji")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            kind: str_of(&v, kind, "channel_section_type")?,
            next: v
                .get("next_channel_section_id")
                .and_then(Value::as_str)
                .filter(|n| !n.is_empty())
                .map(str::to_string),
        },
        "channel_section_deleted" => SlackEvent::SectionDeleted {
            id: str_of(&v, kind, "channel_section_id")?,
        },
        "channel_sections_channels_upserted" | "channel_sections_channels_removed" => {
            let id = str_of(&v, kind, "channel_section_id")?;
            let channels = v
                .get("channel_ids")
                .and_then(Value::as_array)
                .ok_or_else(field(kind, "channel_ids"))?
                .iter()
                .filter_map(|c| c.as_str().map(str::to_string))
                .collect();
            if kind == "channel_sections_channels_upserted" {
                SlackEvent::SectionChannelsAdded { id, channels }
            } else {
                SlackEvent::SectionChannelsRemoved { id, channels }
            }
        }
        "draft_create" | "draft_update" => match v
            .get("draft")
            .and_then(|d| serde_json::from_value::<slack_api::DraftRaw>(d.clone()).ok())
        {
            Some(draft) => SlackEvent::DraftUpserted {
                draft: Box::new(draft),
                event_ts: str_of(&v, kind, "event_ts")?,
            },
            None => return Err(field(kind, "draft")()),
        },
        "draft_delete" => SlackEvent::DraftDeleted {
            id: str_of(&v, kind, "draft_id")?,
            event_ts: str_of(&v, kind, "event_ts")?,
        },
        "draft_send" => SlackEvent::DraftSent {
            id: str_of(&v, kind, "draft_id")?,
            event_ts: str_of(&v, kind, "event_ts")?,
        },
        "thread_subscribed" => match v.get("subscription") {
            Some(sub) => SlackEvent::ThreadSubscribed {
                channel: str_of(sub, kind, "channel")?,
                thread_ts: str_of(sub, kind, "thread_ts")?,
                // The captured frame carries `active: true`; a missing flag reads as followed.
                active: sub
                    .get("active")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(true),
            },
            None => SlackEvent::ThreadInboxChanged,
        },
        "update_global_thread_state" => {
            SlackEvent::ThreadState(Box::new(ThreadCounts::deserialize(&v)?))
        }
        "team_rename" => SlackEvent::TeamRename {
            name: str_of(&v, kind, "name")?,
        },
        "user_typing" => SlackEvent::UserTyping {
            channel: str_of(&v, kind, "channel")?,
            user: str_of(&v, kind, "user")?,
            thread_ts: v
                .get("thread_ts")
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        "presence_change" => {
            let presence = match v.get("presence").and_then(Value::as_str) {
                Some("active") => Presence::Active,
                Some("away") => Presence::Away,
                _ => return Err(field(kind, "presence")()),
            };
            let users = match (v.get("users"), v.get("user")) {
                (Some(Value::Array(a)), _) => a
                    .iter()
                    .map(|u| {
                        u.as_str()
                            .map(str::to_string)
                            .ok_or_else(field(kind, "users"))
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                (_, Some(Value::String(u))) => vec![u.clone()],
                _ => return Err(field(kind, "users")()),
            };
            SlackEvent::PresenceChange { users, presence }
        }
        "channel_rename" | "group_rename" => SlackEvent::ChannelRenamed {
            channel: channel_of(&v, kind)?,
            name: v
                .get("channel")
                .and_then(|c| c.get("name"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(field(kind, "channel.name"))?,
        },
        "channel_archive" | "group_archive" | "channel_unarchive" | "group_unarchive" => {
            SlackEvent::ChannelArchived {
                channel: channel_of(&v, kind)?,
                archived: kind.ends_with("_archive"),
            }
        }
        "channel_left" | "group_left" => SlackEvent::ChannelLeft {
            channel: channel_of(&v, kind)?,
        },
        "member_joined_channel" => SlackEvent::MemberJoined {
            channel: str_of(&v, kind, "channel")?,
            user: str_of(&v, kind, "user")?,
        },
        "member_left_channel" => SlackEvent::MemberLeft {
            channel: str_of(&v, kind, "channel")?,
            user: str_of(&v, kind, "user")?,
        },
        "user_change" => SlackEvent::UserChange {
            user: typed_of(&v, kind, "user")?,
        },
        "dnd_updated" | "dnd_updated_user" => {
            let user = v
                .get("user")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let status = v.get("dnd_status").or_else(|| v.get("dnd"));
            let dnd = match status {
                Some(Value::Null) | None => DndRaw::default(),
                Some(d) => DndRaw::deserialize(d)?,
            };
            if kind == "dnd_updated" {
                SlackEvent::DndUpdated { user, dnd }
            } else {
                SlackEvent::DndUpdatedUser { user, dnd }
            }
        }
        "pref_change" => SlackEvent::PrefChange {
            name: str_of(&v, kind, "name")?,
            value: RawValue::from_string(
                v.get("value")
                    .map_or_else(|| "null".to_string(), Value::to_string),
            )?,
        },
        "view_opened" | "view_updated" => {
            let view = RawValue::from_string(
                v.get("view")
                    .filter(|x| x.is_object())
                    .ok_or_else(field(kind, "view"))?
                    .to_string(),
            )?;
            if kind == "view_opened" {
                SlackEvent::ViewOpened {
                    view,
                    client_token: v
                        .get("client_token")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                }
            } else {
                SlackEvent::ViewUpdated { view }
            }
        }
        "sh_room_join"
        | "sh_room_update"
        | "sh_room_leave"
        | "ended_huddle_update"
        | "user_huddle_changed"
        | "huddle_invite_cancel" => match crate::huddle::parse(kind, &v) {
            Some(event) => SlackEvent::Huddle {
                event: Box::new(event),
            },
            None => unknown()?,
        },
        _ => SlackEvent::Unknown {
            kind: kind.to_string(),
            raw: whole()?,
        },
    })
}

/// Frames the client sends. Ids come from one counter shared across all client frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    Ping {
        id: u64,
    },
    PresenceSub {
        id: u64,
        ids: Vec<String>,
    },
    PresenceQuery {
        id: u64,
        ids: Vec<String>,
    },
    Typing {
        id: u64,
        channel: String,
        thread_ts: Option<String>,
    },
}

impl Outgoing {
    /// The frame text; id lists are capped at [`PRESENCE_SUB_MAX_IDS`] (use
    /// [`Outgoing::to_frames`] to send every id).
    pub fn to_frame(&self) -> String {
        self.to_frames().into_iter().next().unwrap_or_default()
    }

    /// One frame, or several when a presence id list exceeds the cap.
    pub fn to_frames(&self) -> Vec<String> {
        use serde_json::json;
        match self {
            Outgoing::Ping { id } => vec![json!({"id": id, "type": "ping"}).to_string()],
            Outgoing::PresenceSub { id, ids } => chunked("presence_sub", *id, ids),
            Outgoing::PresenceQuery { id, ids } => chunked("presence_query", *id, ids),
            Outgoing::Typing {
                id,
                channel,
                thread_ts,
            } => {
                let mut v = json!({"id": id, "type": "user_typing", "channel": channel});
                if let Some(t) = thread_ts {
                    v["thread_ts"] = json!(t);
                }
                vec![v.to_string()]
            }
        }
    }
}

fn chunked(kind: &str, id: u64, ids: &[String]) -> Vec<String> {
    let frame = |c: &[String]| serde_json::json!({"id": id, "type": kind, "ids": c}).to_string();
    if ids.is_empty() {
        return vec![frame(&[])];
    }
    ids.chunks(PRESENCE_SUB_MAX_IDS).map(frame).collect()
}
