use serde::Deserialize;

use crate::page::{Paged, ResponseMetadata};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Conversation {
    pub id: String,
    pub name: Option<String>,
    pub is_channel: bool,
    pub is_group: bool,
    pub is_im: bool,
    pub is_mpim: bool,
    pub is_private: bool,
    pub is_archived: bool,
    pub is_member: bool,
    /// Shared with another workspace or organisation (Slack Connect, Grid).
    /// `None`: the payload did not say.
    pub is_shared: Option<bool>,
    pub is_ext_shared: Option<bool>,
    pub is_org_shared: Option<bool>,
    /// Direct and group conversations only: whether the user has it open in
    /// the sidebar. Absent means open (not verified against a capture).
    pub is_open: Option<bool>,
    pub user: Option<String>,
    /// Group conversations only: the members' ids (carried by `client.userBoot`).
    pub members: Option<Vec<String>>,
    pub updated: Option<i64>,
    pub topic: Option<Topic>,
    /// The description (`{value, creator, last_set}`, like the topic).
    pub purpose: Option<Topic>,
    /// `member_count` in `search.modules.channels` items.
    #[serde(alias = "member_count")]
    pub num_members: Option<u32>,
    /// `conversations.info` only: the channel's tabs and meeting notes. An
    /// odd shape reads as absent rather than failing the whole conversation.
    #[serde(deserialize_with = "lenient")]
    pub properties: Option<Properties>,
}

impl Conversation {
    /// File id of the channel canvas: the first `canvas` tab that names a
    /// file, else the meeting notes.
    pub fn canvas_file_id(&self) -> Option<String> {
        let p = self.properties.as_ref()?;
        p.tabs
            .iter()
            .filter(|t| t.kind == "canvas")
            .find_map(|t| t.data.as_ref()?.file_id.clone())
            .or_else(|| p.meeting_notes.as_ref()?.file_id.clone())
            .filter(|f| !f.is_empty())
    }
}

/// `channel.properties`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Properties {
    #[serde(deserialize_with = "lenient_vec")]
    pub tabs: Vec<Tab>,
    pub meeting_notes: Option<TabData>,
}

/// One channel tab (`canvas`, `list`, `bookmarks`, `folder`, ...).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Tab {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub label: Option<String>,
    pub data: Option<TabData>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TabData {
    pub file_id: Option<String>,
    pub shared_ts: Option<String>,
}

fn lenient<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).ok())
}

fn lenient_vec<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Topic {
    pub value: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ConversationsPage {
    pub channels: Vec<Conversation>,
    pub response_metadata: Option<ResponseMetadata>,
}

impl Paged for ConversationsPage {
    fn next_cursor(&self) -> Option<&str> {
        self.response_metadata.as_ref()?.next_cursor.as_deref()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ConversationInfo {
    pub channel: Conversation,
}

/// What `conversations.info` says about whether the user still has a channel.
/// Unlike [`Conversation`], a missing `is_member` stays `None`: only an
/// explicit `false` is an answer.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ConversationStatus {
    pub is_member: Option<bool>,
    pub is_archived: bool,
    pub is_private: bool,
    pub is_group: bool,
    pub is_shared: bool,
    pub is_ext_shared: bool,
    pub is_org_shared: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ConversationStatusInfo {
    pub channel: ConversationStatus,
}
