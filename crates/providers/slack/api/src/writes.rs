//! Write endpoints: post, edit, delete and mark read. All run at `Priority::User`.

use serde::Deserialize;

use crate::client::Retry;
use crate::types::Message;
use crate::{ApiError, Priority, WebClient, method};

/// The server's answer to `chat.postMessage`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PostedMessage {
    pub channel: String,
    pub ts: String,
    pub message: Message,
}

impl WebClient {
    /// Posts a message; `client_msg_id` lets the caller match the echo and makes retries safe.
    pub async fn post_message(
        &self,
        channel: &str,
        text: &str,
        blocks: Option<&str>,
        thread_ts: Option<&str>,
        client_msg_id: &str,
    ) -> Result<PostedMessage, ApiError> {
        let mut params = vec![
            ("channel", channel),
            ("text", text),
            ("client_msg_id", client_msg_id),
        ];
        if let Some(b) = blocks {
            params.push(("blocks", b));
        }
        if let Some(t) = thread_ts {
            params.push(("thread_ts", t));
        }
        self.call_write(method::CHAT_POST_MESSAGE, &params, Priority::User)
            .await
    }

    /// `/me <text>` as the web client runs it: `chat.command` with the internal
    /// command name `/yo`, what was typed in `disp`, and the text as a
    /// `rich_text` block (no `text` field): `blocks` when the caller encoded
    /// one, else `text` as a single text element. No message comes back: it
    /// arrives on the socket as `subtype=me_message`. Never retried blindly, a
    /// repeat would post twice.
    pub async fn me_command(
        &self,
        channel: &str,
        team_id: &str,
        text: &str,
        blocks: Option<&str>,
        client_token: &str,
    ) -> Result<(), ApiError> {
        let plain;
        let blocks = match blocks {
            Some(b) => b,
            None => {
                plain = serde_json::json!([{
                    "type": "rich_text",
                    "elements": [{
                        "type": "rich_text_section",
                        "elements": [{ "type": "text", "text": text }],
                    }],
                }])
                .to_string();
                &plain
            }
        };
        self.call_ok(
            method::CHAT_COMMAND,
            &[
                ("command", "/yo"),
                ("disp", "/me"),
                ("blocks", blocks),
                ("channel", channel),
                ("client_token", client_token),
                ("team_id", team_id),
                ("_x_reason", "executeCommand"),
            ],
            Priority::User,
            Retry::Write,
        )
        .await
    }

    /// Forwards message `ts` of `channel` to `share_channel` as the web client
    /// does (`chat.shareMessage`, 2026-12-15 capture): the note travels as
    /// `blocks` only (`text` stays empty), and with no note neither is
    /// `blocks` sent. The shared message arrives on the socket. Never retried
    /// blindly, a repeat would post twice.
    pub async fn share_message(
        &self,
        channel: &str,
        ts: &str,
        share_channel: &str,
        note_blocks: Option<&str>,
        client_msg_id: &str,
    ) -> Result<(), ApiError> {
        let mut params = vec![
            ("channel", channel),
            ("timestamp", ts),
            ("share_channel", share_channel),
            ("client_msg_id", client_msg_id),
            ("text", ""),
            ("pending_slug_urls", "[]"),
            ("skip_dlp_user_warning", "false"),
            ("_x_reason", "sendShareMessage"),
        ];
        if let Some(b) = note_blocks {
            params.push(("blocks", b));
        }
        self.call_ok(
            method::CHAT_SHARE_MESSAGE,
            &params,
            Priority::User,
            Retry::Write,
        )
        .await
    }

    /// `blocks` is the JSON array of Slack blocks the text is also sent as, if any.
    pub async fn update_message(
        &self,
        channel: &str,
        ts: &str,
        text: &str,
        blocks: Option<&str>,
    ) -> Result<(), ApiError> {
        let mut params = vec![("channel", channel), ("ts", ts), ("text", text)];
        if let Some(b) = blocks {
            params.push(("blocks", b));
        }
        self.call_ok(
            method::CHAT_UPDATE,
            &params,
            Priority::User,
            Retry::Idempotent,
        )
        .await
    }

    /// `message_not_found` counts as success, always: the goal "message gone"
    /// holds either way, and a retry after a lost reply (timeout, 5xx) sees
    /// exactly that error for a delete that worked.
    pub async fn delete_message(&self, channel: &str, ts: &str) -> Result<(), ApiError> {
        let r = self
            .call_ok(
                method::CHAT_DELETE,
                &[("channel", channel), ("ts", ts)],
                Priority::User,
                Retry::Idempotent,
            )
            .await;
        match r {
            Err(ApiError::Slack { error, .. }) if error == "message_not_found" => Ok(()),
            other => other,
        }
    }

    /// `conversations.mark`: moves the read cursor to `ts`.
    pub async fn mark_read(&self, channel: &str, ts: &str) -> Result<(), ApiError> {
        self.call_ok(
            method::CONVERSATIONS_MARK,
            &[("channel", channel), ("ts", ts)],
            Priority::User,
            Retry::Idempotent,
        )
        .await
    }
}
