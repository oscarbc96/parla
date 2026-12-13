//! The Threads view and single-message fetch. The view is recorded live from the web client
//! (2026-12-13, docs/providers/slack/web-client/threads.md): `subscriptions.thread.getTimestamps`
//! plus `conversations.replies` hydration. `message_get` uses the history and replies methods.

use serde::Deserialize;

use crate::types::Message;
use crate::{ApiError, Priority, WebClient, method};

/// One thread of the Threads view.
#[derive(Debug, Clone)]
pub struct InboxRaw {
    pub channel: String,
    pub root_ts: String,
    /// The subscription's `latest`: the newest reply the user can see.
    pub latest: String,
    /// The replies newer than `last_read`, as far as the hydration page of 50 reaches.
    pub unread_replies: Vec<Message>,
}

#[derive(Debug, Clone, Default)]
pub struct InboxPage {
    pub threads: Vec<InboxRaw>,
    pub next: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Subscription {
    channel_id: String,
    timestamp: String,
    last_read: String,
    latest: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Timestamps {
    subscriptions: Vec<Subscription>,
    response_metadata: Option<crate::ResponseMetadata>,
}

/// Slack timestamps (`seconds.micros`) compared as numbers; an unparseable side is oldest.
fn ts_key(ts: &str) -> (u64, u64) {
    let (s, u) = ts.split_once('.').unwrap_or((ts, "0"));
    (s.parse().unwrap_or(0), u.parse().unwrap_or(0))
}

fn gone(e: &ApiError) -> bool {
    matches!(e, ApiError::Slack { error, .. } if matches!(
        error.as_str(),
        "thread_not_found" | "message_not_found" | "channel_not_found"
    ))
}

impl WebClient {
    /// One page of the Threads view, built as the web client does: the read cursors from
    /// `subscriptions.thread.getTimestamps`, then `conversations.replies` for each thread whose
    /// `latest` is newer than its `last_read` (concurrently; a page is at most 20). A thread
    /// with nothing unread makes no further call, and one that is gone is dropped. The unread
    /// replies are those of the first 50 returned, so a long backlog is capped.
    pub async fn inbox_list(&self, cursor: Option<&str>) -> Result<InboxPage, ApiError> {
        let mut params = vec![
            ("mode", "all_subscriptions"),
            ("limit", "20"),
            ("priority_mode", "all"),
            ("fetch_threads_state", "false"),
        ];
        if let Some(c) = cursor {
            params.push(("cursor", c));
        }
        let r: Timestamps = self
            .call(
                method::SUBSCRIPTIONS_THREAD_GET_TIMESTAMPS,
                &params,
                Priority::Visible,
            )
            .await?;
        let hydrated = futures::future::join_all(
            r.subscriptions
                .into_iter()
                .filter(|s| !s.channel_id.is_empty() && !s.timestamp.is_empty())
                .map(|s| self.hydrate(s)),
        )
        .await;
        let mut threads = Vec::with_capacity(hydrated.len());
        for t in hydrated {
            if let Some(t) = t? {
                threads.push(t);
            }
        }
        Ok(InboxPage {
            threads,
            next: r
                .response_metadata
                .and_then(|m| m.next_cursor)
                .filter(|c| !c.is_empty()),
        })
    }

    async fn hydrate(&self, s: Subscription) -> Result<Option<InboxRaw>, ApiError> {
        let mut unread_replies = Vec::new();
        if ts_key(&s.latest) > ts_key(&s.last_read) {
            let page: crate::types::HistoryPage = match self
                .call(
                    method::CONVERSATIONS_REPLIES,
                    &[
                        ("channel", s.channel_id.as_str()),
                        ("ts", s.timestamp.as_str()),
                        ("inclusive", "true"),
                        ("limit", "50"),
                        ("latest", s.latest.as_str()),
                        ("cached_latest_updates", "{}"),
                    ],
                    Priority::Visible,
                )
                .await
            {
                Ok(p) => p,
                Err(e) if gone(&e) => return Ok(None),
                Err(e) => return Err(e),
            };
            let read = ts_key(&s.last_read);
            unread_replies = page
                .messages
                .into_iter()
                .filter(|m| m.ts != s.timestamp && ts_key(&m.ts) > read)
                .collect();
        }
        Ok(Some(InboxRaw {
            channel: s.channel_id,
            root_ts: s.timestamp,
            latest: s.latest,
            unread_replies,
        }))
    }

    /// One message by timestamp: `conversations.history` with `latest=ts`, `inclusive=true`,
    /// `limit=1` answers a root; anything else (a reply is not in history, so an older root
    /// comes back) goes to `conversations.replies`. `None` when the message is gone or not
    /// visible (`message_not_found`, `thread_not_found`, `channel_not_found`).
    pub async fn message_get(&self, channel: &str, ts: &str) -> Result<Option<Message>, ApiError> {
        let hist: crate::types::HistoryPage = match self
            .call(
                method::CONVERSATIONS_HISTORY,
                &[
                    ("channel", channel),
                    ("latest", ts),
                    ("inclusive", "true"),
                    ("limit", "1"),
                ],
                Priority::Visible,
            )
            .await
        {
            Ok(h) => h,
            Err(e) if gone(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        if let Some(m) = hist.messages.into_iter().find(|m| m.ts == ts) {
            return Ok(Some(m));
        }
        match self
            .call::<crate::types::HistoryPage>(
                method::CONVERSATIONS_REPLIES,
                &[
                    ("channel", channel),
                    ("ts", ts),
                    ("inclusive", "true"),
                    ("limit", "1"),
                ],
                Priority::Visible,
            )
            .await
        {
            Ok(p) => Ok(p.messages.into_iter().find(|m| m.ts == ts)),
            Err(e) if gone(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }
}
