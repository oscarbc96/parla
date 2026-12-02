use std::collections::HashMap;

use serde::Deserialize;

use super::Conversation;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct BootSelf {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct BootTeam {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub url: String,
    pub enterprise_id: Option<String>,
}

/// `client.userBoot` reduced to what the app needs.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Boot {
    #[serde(rename = "self")]
    pub self_user: BootSelf,
    pub team: BootTeam,
    pub channels: Vec<Conversation>,
    pub ims: Vec<Conversation>,
    pub is_europe: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ChannelCount {
    pub id: String,
    pub last_read: String,
    pub latest: String,
    pub mention_count: u32,
    pub has_unreads: bool,
}

/// `client.counts`' `threads` (with `thread_counts_by_channel=true`), and the
/// same fields of the `update_global_thread_state` socket event: the unread
/// thread replies and thread mentions per conversation. A conversation missing
/// from a map has none.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ThreadCounts {
    pub has_unreads: bool,
    pub mention_count: u32,
    pub mention_count_by_channel: HashMap<String, u32>,
    pub unread_count_by_channel: HashMap<String, u32>,
}

/// `client.counts`: per-conversation unread state.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Counts {
    pub channels: Vec<ChannelCount>,
    pub mpims: Vec<ChannelCount>,
    pub ims: Vec<ChannelCount>,
    pub threads: ThreadCounts,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ShouldReload {
    pub recommended_version: Option<String>,
}
