//! The activity feed (`activity.feed`, `activity.markRead`), after the 2026-12-15 web-client
//! capture (docs/providers/slack/web-client/activity.md).

use serde::Deserialize;
use serde_json::Value;

use crate::client::Retry;
use crate::{ApiError, Priority, WebClient, method};

/// The All tab's `types`, as the web client sends them (duplicates included).
const ALL_TYPES: &str = "at_user,at_user_group,at_channel,at_everyone,keyword,list_record_assigned,list_user_mentioned,list_todo_notification,list_approval_request,list_approval_reviewed,unjoined_channel_mention,code_review_requested,at_user,unjoined_channel_mention,code_review_requested,at_channel,at_everyone,at_user_group,keyword,thread_v2,message_reaction,bot_dm_bundle,dm,prejoin_dm_welcome_party_alert,internal_channel_invite,external_channel_invite,external_dm_invite,quietly_added_to_channel,channel,saved_reminder,list_record_edited";

/// The message a mention, reaction or invitation item points at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityMessage {
    pub channel: String,
    pub ts: String,
    pub thread_ts: Option<String>,
    pub author: Option<String>,
}

/// The reaction of a `message_reaction` item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityReaction {
    pub user: String,
    pub name: String,
}

/// A thread bundle (`thread_v2`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityThread {
    pub channel: String,
    pub thread_ts: String,
    pub latest_ts: String,
    pub unread: u32,
}

/// The newest message of a direct message or channel bundle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityLatest {
    pub channel: String,
    pub ts: String,
    pub unread: u32,
}

/// One feed item, as `activity.feed` lists it and the `activity_updated` frame carries it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityRaw {
    pub key: String,
    pub feed_ts: String,
    pub unread: bool,
    pub archived: bool,
    /// `item.type` (`at_user`, `thread_v2`, `message_reaction`, ...).
    pub kind: String,
    pub message: Option<ActivityMessage>,
    pub reaction: Option<ActivityReaction>,
    pub thread: Option<ActivityThread>,
    /// `dm_entry.latest_message`.
    pub dm: Option<ActivityLatest>,
    /// `channel_entry.latest_message`.
    pub channel: Option<ActivityLatest>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WireMessage {
    channel: String,
    ts: String,
    thread_ts: Option<String>,
    author_user_id: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WireReaction {
    user: String,
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WireThread {
    channel_id: String,
    thread_ts: String,
    latest_ts: String,
    unread_msg_count: u32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WireLatest {
    channel: String,
    ts: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WireEntry {
    latest_message: Option<WireLatest>,
    unread_msg_count: u32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WirePayload {
    thread_entry: Option<WireThread>,
    dm_entry: Option<WireEntry>,
    channel_entry: Option<WireEntry>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WireBundle {
    payload: Option<WirePayload>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WireBody {
    r#type: String,
    message: Option<WireMessage>,
    reaction: Option<WireReaction>,
    bundle_info: Option<WireBundle>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Wire {
    key: String,
    feed_ts: String,
    is_unread: bool,
    is_archived: bool,
    item: WireBody,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Listed {
    items: Vec<Value>,
}

fn latest(e: Option<WireEntry>) -> Option<ActivityLatest> {
    let e = e?;
    let l = e.latest_message?;
    Some(ActivityLatest {
        channel: l.channel,
        ts: l.ts,
        unread: e.unread_msg_count,
    })
}

impl ActivityRaw {
    /// One feed item from its JSON (an `items[]` element or a frame's `entry`); `None`
    /// when it is not an object with a key and a feed time. Unknown fields are ignored.
    pub fn from_json(v: &Value) -> Option<ActivityRaw> {
        let w: Wire = Wire::deserialize(v).ok()?;
        if w.key.is_empty() || w.feed_ts.is_empty() {
            return None;
        }
        let payload = w.item.bundle_info.and_then(|b| b.payload);
        let (thread, dm, channel) = match payload {
            Some(p) => (p.thread_entry, latest(p.dm_entry), latest(p.channel_entry)),
            None => (None, None, None),
        };
        Some(ActivityRaw {
            key: w.key,
            feed_ts: w.feed_ts,
            unread: w.is_unread,
            archived: w.is_archived,
            kind: w.item.r#type,
            message: w.item.message.map(|m| ActivityMessage {
                channel: m.channel,
                ts: m.ts,
                thread_ts: m.thread_ts.filter(|t| !t.is_empty()),
                author: m.author_user_id.filter(|a| !a.is_empty()),
            }),
            reaction: w.item.reaction.map(|r| ActivityReaction {
                user: r.user,
                name: r.name,
            }),
            thread: thread.map(|t| ActivityThread {
                channel: t.channel_id,
                thread_ts: t.thread_ts,
                latest_ts: t.latest_ts,
                unread: t.unread_msg_count,
            }),
            dm,
            channel,
        })
    }
}

impl WebClient {
    /// The first page of the All tab of the activity feed, newest first (`limit=20`, as the
    /// web client asks; it was not seen to page).
    pub async fn activity_feed(&self) -> Result<Vec<ActivityRaw>, ApiError> {
        let r: Listed = self
            .call(
                method::ACTIVITY_FEED,
                &[
                    ("limit", "20"),
                    ("types", ALL_TYPES),
                    ("mode", "chrono_v1"),
                    ("archive_only", "false"),
                    ("unread_only", "false"),
                    ("priority_only", "false"),
                    ("only_salesforce_channels", "false"),
                    ("exclude_automations", "false"),
                    ("automations_only", "false"),
                    ("is_activity_inbox", "true"),
                    ("_x_reason", "fetchActivityFeed"),
                ],
                Priority::Visible,
            )
            .await?;
        Ok(r.items.iter().filter_map(ActivityRaw::from_json).collect())
    }

    /// Mark one feed item read: `key`, its `item.type` and its `feed_ts`.
    pub async fn activity_mark_read(
        &self,
        key: &str,
        kind: &str,
        feed_ts: &str,
    ) -> Result<(), ApiError> {
        self.call_ok(
            method::ACTIVITY_MARK_READ,
            &[
                ("key", key),
                ("type", kind),
                ("feed_ts", feed_ts),
                ("_x_reason", "mark-as-read-v2"),
            ],
            Priority::User,
            Retry::Write,
        )
        .await
    }
}
