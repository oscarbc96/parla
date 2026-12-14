//! Per-conversation notification preferences and highlight keywords. Read from
//! `users.prefs.get` (`all_notifications_prefs` JSON string, `muted_channels`,
//! `highlight_words`); written with `users.prefs.setNotifications` like the web client
//! (captured, docs/providers/slack/web-client/channel-settings.md). Channel entries are read
//! under `channels` or, unverified, at the top level.

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::people::null_default;
use crate::{ApiError, Priority, WebClient, method};

/// One conversation's stored preference.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelPrefRaw {
    pub id: String,
    /// `everything`, `mentions`, `nothing`, or `None` when unset.
    pub desktop: Option<String>,
    pub muted: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotifyPrefsRaw {
    pub channels: Vec<ChannelPrefRaw>,
    /// Highlight keywords: `global.global_keywords` of `all_notifications_prefs` and the
    /// `highlight_words` pref, trimmed, non-empty, deduplicated (first spelling kept).
    pub keywords: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PrefsEnvelope {
    #[serde(deserialize_with = "null_default")]
    prefs: PrefsBody,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PrefsBody {
    all_notifications_prefs: Option<String>,
    muted_channels: Option<String>,
    highlight_words: Option<String>,
}

/// A reply without the prefs still means the write was applied: it decodes to empty prefs.
#[derive(Deserialize, Default)]
#[serde(default)]
struct SetNotificationsReply {
    all_notifications_prefs: Value,
}

/// What was stored. `all` is `None` when the string is absent, null, empty or not a JSON
/// object, and `muted` is `None` when the list is absent or null: reading treats both as empty.
struct Stored {
    all: Option<Map<String, Value>>,
    muted: Option<Vec<String>>,
    highlight_words: Option<String>,
}

fn stored(b: PrefsBody) -> Stored {
    let all = match b
        .all_notifications_prefs
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
    {
        Some(Value::Object(o)) => Some(o),
        _ => None,
    };
    let muted = b.muted_channels.map(|m| split_muted(&m));
    Stored {
        all,
        muted,
        highlight_words: b.highlight_words,
    }
}

fn split_muted(list: &str) -> Vec<String> {
    let mut muted: Vec<String> = Vec::new();
    push_split(&mut muted, list);
    muted
}

/// Appends the trimmed, non-empty, not yet present items of a comma list.
fn push_split(out: &mut Vec<String>, list: &str) {
    for item in list.split(',') {
        let item = item.trim();
        if !item.is_empty() && !out.iter().any(|m| m == item) {
            out.push(item.to_string());
        }
    }
}

/// Where channel entries live: `channels` when present as an object, else the top level.
fn entries(all: &Map<String, Value>) -> impl Iterator<Item = (&String, &Value)> {
    let nested = all.get("channels").and_then(Value::as_object);
    nested.into_iter().flatten().chain(
        all.iter()
            .filter(move |(k, _)| nested.is_none() && *k != "global" && *k != "channels"),
    )
}

fn parse(s: Stored) -> NotifyPrefsRaw {
    let all = s.all.unwrap_or_default();
    let mut channels: Vec<ChannelPrefRaw> = Vec::new();
    // Entries with their own `muted` flag: that flag wins over the older `muted_channels` list,
    // which a write through `users.prefs.setNotifications` does not keep in step.
    let mut explicit: Vec<String> = Vec::new();
    for (id, v) in entries(&all) {
        let Some(o) = v.as_object() else { continue };
        if id.is_empty() {
            continue;
        }
        if o.get("muted").and_then(Value::as_bool).is_some() {
            explicit.push(id.clone());
        }
        channels.push(ChannelPrefRaw {
            id: id.clone(),
            desktop: o
                .get("desktop")
                .and_then(Value::as_str)
                .filter(|d| !d.is_empty())
                .map(str::to_string),
            muted: o.get("muted").and_then(Value::as_bool).unwrap_or(false),
        });
    }
    for id in s.muted.unwrap_or_default() {
        if explicit.contains(&id) {
            continue;
        }
        match channels.iter_mut().find(|c| c.id == id) {
            Some(c) => c.muted = true,
            None => channels.push(ChannelPrefRaw {
                id,
                desktop: None,
                muted: true,
            }),
        }
    }
    channels.sort_by(|a, b| a.id.cmp(&b.id));
    let mut keywords = Vec::new();
    if let Some(k) = all
        .get("global")
        .and_then(|g| g.get("global_keywords"))
        .and_then(Value::as_str)
    {
        push_split(&mut keywords, k);
    }
    if let Some(k) = &s.highlight_words {
        push_split(&mut keywords, k);
    }
    NotifyPrefsRaw { channels, keywords }
}

impl WebClient {
    async fn prefs_stored(&self) -> Result<Stored, ApiError> {
        let r: PrefsEnvelope = self
            .call(method::USERS_PREFS_GET, &[], Priority::Visible)
            .await?;
        Ok(stored(r.prefs))
    }

    /// [`prefs_get`](Self::prefs_get) for a background refresh: one attempt, background priority.
    pub async fn prefs_get_once(&self) -> Result<NotifyPrefsRaw, ApiError> {
        let r: PrefsEnvelope = self
            .call_once(method::USERS_PREFS_GET, &[], Priority::Background)
            .await?;
        Ok(parse(stored(r.prefs)))
    }

    /// The notification prefs, parsed. Empty ids and non-object entries are dropped.
    pub async fn prefs_get(&self) -> Result<NotifyPrefsRaw, ApiError> {
        Ok(parse(self.prefs_stored().await?))
    }

    /// Sets one conversation's `desktop` level (`everything`, `mentions_dms`; `nothing` and
    /// `default` are unverified) and mute in one `users.prefs.setNotifications` call, as the
    /// web client does. The level is sent with `sync: true` (the server applies it to mobile
    /// as well, like the web client); the mute with `sync: false`. Returns the workspace's
    /// prefs from the reply.
    pub async fn prefs_set_notifications(
        &self,
        channel: &str,
        desktop: &str,
        muted: bool,
    ) -> Result<NotifyPrefsRaw, ApiError> {
        let prefs = serde_json::json!([
            {"name": "desktop", "value": desktop, "sync": true},
            {"name": "muted", "value": if muted { "true" } else { "false" }, "sync": false},
        ])
        .to_string();
        let r: SetNotificationsReply = self
            .call_write(
                method::USERS_PREFS_SET_NOTIFICATIONS,
                &[
                    ("global", "false"),
                    ("channel_ids", channel),
                    ("prefs", &prefs),
                    ("sync", "true"),
                    (
                        "_x_reason",
                        "prefs-store/setMultiChannelNotificationOverride",
                    ),
                ],
                Priority::User,
            )
            .await?;
        let all = match r.all_notifications_prefs {
            Value::Object(o) => Some(o),
            _ => None,
        };
        Ok(parse(Stored {
            all,
            muted: None,
            highlight_words: None,
        }))
    }
}
