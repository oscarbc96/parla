//! The user's sidebar sections (`users.channelSections.*`), as the web client
//! sends them (2026-12-11 capture, see
//! docs/providers/slack/web-client/sections.md). The list call was not
//! captured: its response shape is hand-built and unverified. Writes run at
//! `Priority::User` and are never retried blindly (`call_write`).

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::json;

use crate::{ApiError, Priority, WebClient, method};

/// The `_x_*` params every call of the web client carries after its own.
const TAIL: [(&str, &str); 3] = [
    ("_x_mode", "online"),
    ("_x_app_name", "client"),
    ("_x_sonic", "true"),
];

/// One section of the sidebar list: a user's own (`standard`) or a system one
/// (channels, direct messages, stars, ...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelSection {
    pub id: String,
    pub name: String,
    pub emoji: String,
    /// `standard` for the user's own sections; any other value is a system one.
    pub kind: String,
    /// The section below this one in the list, `None` for the last.
    pub next: Option<String>,
    pub channel_ids: Vec<String>,
}

impl ChannelSection {
    pub fn is_standard(&self) -> bool {
        self.kind == "standard"
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ListResp {
    channel_sections: Vec<RawSection>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawSection {
    channel_section_id: String,
    #[serde(alias = "type")]
    channel_section_type: String,
    name: String,
    emoji: String,
    /// Empty, null or missing on the last section.
    next_channel_section_id: Option<String>,
    channel_ids: Vec<String>,
    channel_ids_page: Option<Page>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Page {
    channel_ids: Vec<String>,
    /// How many channels the section holds in all (UNVERIFIED name).
    count: Option<usize>,
    /// A continuation token (UNVERIFIED), under either name; each may be
    /// null, empty, or both present.
    cursor: Option<String>,
    next_cursor: Option<String>,
}

impl Page {
    /// Whether channels are missing from `channel_ids`: a non-empty cursor
    /// under either name, or a `count` above the ids that came.
    fn is_partial(&self) -> bool {
        let more = |c: &Option<String>| c.as_deref().is_some_and(|c| !c.is_empty());
        more(&self.cursor)
            || more(&self.next_cursor)
            || self.count.is_some_and(|c| c > self.channel_ids.len())
    }
}

#[derive(Deserialize)]
struct Created {
    channel_section_id: String,
}

#[derive(Deserialize)]
struct Done {}

/// Puts the sections in the order of their `next` links: the head is the one no
/// other points at. Anything the walk cannot reach (a broken link, a cycle)
/// follows in the order given, so no section is lost.
fn linked_order(raw: Vec<RawSection>) -> Vec<ChannelSection> {
    let mut all: Vec<ChannelSection> = raw
        .into_iter()
        .map(|r| ChannelSection {
            id: r.channel_section_id,
            name: r.name,
            emoji: r.emoji,
            kind: r.channel_section_type,
            next: r.next_channel_section_id.filter(|n| !n.is_empty()),
            channel_ids: r
                .channel_ids_page
                .map(|p| p.channel_ids)
                .filter(|_| r.channel_ids.is_empty())
                .unwrap_or(r.channel_ids),
        })
        .collect();
    let index: HashMap<String, usize> = all
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.clone(), i))
        .collect();
    let pointed: std::collections::HashSet<&str> =
        all.iter().filter_map(|s| s.next.as_deref()).collect();
    let mut taken = vec![false; all.len()];
    let mut order = Vec::with_capacity(all.len());
    let heads: Vec<usize> = (0..all.len())
        .filter(|&i| !pointed.contains(all[i].id.as_str()))
        .collect();
    for head in heads {
        let mut at = Some(head);
        while let Some(i) = at.filter(|&i| !taken[i]) {
            taken[i] = true;
            order.push(i);
            at = all[i].next.as_deref().and_then(|n| index.get(n).copied());
        }
    }
    order.extend((0..all.len()).filter(|&i| !taken[i]));
    let mut out: Vec<Option<ChannelSection>> = all.drain(..).map(Some).collect();
    order.into_iter().filter_map(|i| out[i].take()).collect()
}

impl WebClient {
    /// `users.channelSections.list`, in list order (UNVERIFIED shape).
    pub async fn channel_sections(&self) -> Result<Vec<ChannelSection>, ApiError> {
        let mut params = vec![("_x_reason", "channel-sections-list")];
        params.extend(TAIL);
        let r: ListResp = self
            .call(method::CHANNEL_SECTIONS_LIST, &params, Priority::User)
            .await?;
        // The paging call is unknown, so a truncated section fails the whole
        // read: the core never merges a list it cannot trust (a truncated one
        // would drop conversations from the section).
        if r.channel_sections
            .iter()
            .any(|s| s.channel_ids_page.as_ref().is_some_and(Page::is_partial))
        {
            return Err(ApiError::Slack {
                method: method::CHANNEL_SECTIONS_LIST.name,
                error: "channel_ids_truncated".into(),
                needed: None,
            });
        }
        Ok(linked_order(r.channel_sections))
    }

    /// `users.channelSections.create` above the section `next` (last when
    /// `None`, the field is then left out); answers the new id.
    pub async fn create_channel_section(
        &self,
        name: &str,
        next: Option<&str>,
    ) -> Result<String, ApiError> {
        let mut params = vec![("name", name), ("emoji", "")];
        params.extend(next.map(|n| ("next_channel_section_id", n)));
        params.push(("_x_reason", "channel-section-modal-submit"));
        params.extend(TAIL);
        let r: Created = self
            .call_write(method::CHANNEL_SECTIONS_CREATE, &params, Priority::User)
            .await?;
        Ok(r.channel_section_id)
    }

    /// `users.channelSections.set` as the rename modal sends it: the whole
    /// section (name, emoji and where it sits).
    pub async fn rename_channel_section(
        &self,
        id: &str,
        name: &str,
        emoji: &str,
        next: Option<&str>,
    ) -> Result<(), ApiError> {
        let mut params = vec![("channel_section_id", id), ("name", name), ("emoji", emoji)];
        params.extend(next.map(|n| ("next_channel_section_id", n)));
        params.push(("_x_reason", "channel-section-modal-submit"));
        params.extend(TAIL);
        self.section_write(method::CHANNEL_SECTIONS_SET, &params)
            .await
    }

    /// `users.channelSections.set` as a drop sends it: only the id and the
    /// section it now sits above.
    pub async fn move_channel_section(&self, id: &str, next: Option<&str>) -> Result<(), ApiError> {
        let mut params = vec![("channel_section_id", id)];
        params.extend(next.map(|n| ("next_channel_section_id", n)));
        params.push(("_x_reason", "channel-sidebar-section-drop"));
        params.extend(TAIL);
        self.section_write(method::CHANNEL_SECTIONS_SET, &params)
            .await
    }

    pub async fn delete_channel_section(&self, id: &str) -> Result<(), ApiError> {
        let mut params = vec![
            ("channel_section_id", id),
            ("_x_reason", "section-heading-delete"),
        ];
        params.extend(TAIL);
        self.section_write(method::CHANNEL_SECTIONS_DELETE, &params)
            .await
    }

    /// `users.channelSections.channels.bulkUpdate`: takes `channels` out of the
    /// section `from` and puts them in `to` (`None` leaves that side empty).
    /// Both fields are always sent, as the web client does. The `_x_reason` is
    /// always `channel-sidebar-channel-drop`: the web client's other value
    /// (`add-conversations-to-newly-created-channel-section`) is a telemetry tag.
    pub async fn update_section_channels(
        &self,
        channels: &[&str],
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<(), ApiError> {
        let side = |s: Option<&str>| match s {
            Some(id) => json!([{ "channel_ids": channels, "channel_section_id": id }]),
            None => json!([]),
        };
        let (remove, insert) = (side(from).to_string(), side(to).to_string());
        let mut params = vec![
            ("remove", remove.as_str()),
            ("insert", insert.as_str()),
            ("_x_reason", "channel-sidebar-channel-drop"),
        ];
        params.extend(TAIL);
        self.section_write(method::CHANNEL_SECTIONS_CHANNELS_BULK_UPDATE, &params)
            .await
    }

    async fn section_write(
        &self,
        m: method::Method,
        params: &[(&str, &str)],
    ) -> Result<(), ApiError> {
        let _: Done = self.call_write(m, params, Priority::User).await?;
        Ok(())
    }
}
