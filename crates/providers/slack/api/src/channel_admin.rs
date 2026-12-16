//! Channel admin: create, join, leave, archive, rename, topic, purpose,
//! invite and stars, as the web client sends them (2026-11-24 capture, see
//! docs/providers/slack/web-client/conversations.md "Channel admin"). All run
//! at `Priority::User` and are never retried blindly (`call_write`).

use futures::StreamExt;
use serde::Deserialize;

use crate::types::Conversation;
use crate::{ApiError, Paged, Priority, WebClient, method};

#[derive(Deserialize)]
struct ChannelResp {
    #[serde(default)]
    channel: Conversation,
}

#[derive(Deserialize)]
struct Done {}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MembersResp {
    members: Vec<String>,
    response_metadata: Option<crate::ResponseMetadata>,
}

impl Paged for MembersResp {
    fn next_cursor(&self) -> Option<&str> {
        self.response_metadata.as_ref()?.next_cursor.as_deref()
    }
}

impl WebClient {
    /// `conversations.create`; `validate_name=true` makes the server refuse a
    /// taken or invalid name (`name_taken`, `invalid_name_*`).
    pub async fn create_channel(
        &self,
        name: &str,
        private: bool,
    ) -> Result<Conversation, ApiError> {
        let mut params = vec![("name", name), ("validate_name", "true")];
        if private {
            params.push(("is_private", "true"));
        }
        let r: ChannelResp = self
            .call_write(method::CONVERSATIONS_CREATE, &params, Priority::User)
            .await?;
        Ok(r.channel)
    }

    /// `conversations.validateName`: whether `name` could be used now.
    pub async fn validate_channel_name(&self, name: &str) -> Result<(), ApiError> {
        let _: Done = self
            .call(
                method::CONVERSATIONS_VALIDATE_NAME,
                &[("name", name)],
                Priority::User,
            )
            .await?;
        Ok(())
    }

    /// `conversations.join` as the web client sends it.
    pub async fn join_channel(&self, channel: &str) -> Result<Conversation, ApiError> {
        let r: ChannelResp = self
            .call_write(
                method::CONVERSATIONS_JOIN,
                &[("channel", channel), ("request_in_background", "true")],
                Priority::User,
            )
            .await?;
        Ok(r.channel)
    }

    pub async fn leave_channel(&self, channel: &str) -> Result<(), ApiError> {
        self.channel_write(method::CONVERSATIONS_LEAVE, &[("channel", channel)])
            .await
    }

    /// `conversations.close`: hides a direct or group conversation. A repeat
    /// answers `already_closed` with ok true, so it is not an error.
    pub async fn close_conversation(&self, channel: &str) -> Result<(), ApiError> {
        self.channel_write(method::CONVERSATIONS_CLOSE, &[("channel", channel)])
            .await
    }

    pub async fn archive_channel(&self, channel: &str) -> Result<(), ApiError> {
        self.channel_write(method::CONVERSATIONS_ARCHIVE, &[("channel", channel)])
            .await
    }

    pub async fn unarchive_channel(&self, channel: &str) -> Result<(), ApiError> {
        self.channel_write(method::CONVERSATIONS_UNARCHIVE, &[("channel", channel)])
            .await
    }

    pub async fn rename_channel(&self, channel: &str, name: &str) -> Result<(), ApiError> {
        self.channel_write(
            method::CONVERSATIONS_RENAME,
            &[("channel", channel), ("name", name), ("validate", "true")],
        )
        .await
    }

    pub async fn set_channel_topic(&self, channel: &str, topic: &str) -> Result<(), ApiError> {
        self.channel_write(
            method::CONVERSATIONS_SET_TOPIC,
            &[("channel", channel), ("topic", topic)],
        )
        .await
    }

    /// The description; `name_tagging=true` as the web client sends it.
    pub async fn set_channel_purpose(&self, channel: &str, purpose: &str) -> Result<(), ApiError> {
        self.channel_write(
            method::CONVERSATIONS_SET_PURPOSE,
            &[
                ("channel", channel),
                ("purpose", purpose),
                ("name_tagging", "true"),
            ],
        )
        .await
    }

    /// `conversations.invite` with comma-separated user ids (public Web API
    /// shape; not captured).
    pub async fn invite_to_channel(&self, channel: &str, users: &[&str]) -> Result<(), ApiError> {
        let users = users.join(",");
        self.channel_write(
            method::CONVERSATIONS_INVITE,
            &[("channel", channel), ("users", &users)],
        )
        .await
    }

    /// `conversations.kick`: removes one member, with the reason the web
    /// client sends (captured 2026-12-13, conversations.md "Removing a member").
    pub async fn kick_from_channel(&self, channel: &str, user: &str) -> Result<(), ApiError> {
        self.channel_write(
            method::CONVERSATIONS_KICK,
            &[
                ("channel", channel),
                ("user", user),
                ("_x_reason", "submitKickFromChannel"),
            ],
        )
        .await
    }

    /// `stars.add` / `stars.remove` for a whole channel; a star that is
    /// already there (or already gone) counts as done.
    pub async fn star_channel(&self, channel: &str, starred: bool) -> Result<(), ApiError> {
        let m = if starred {
            method::STARS_ADD
        } else {
            method::STARS_REMOVE
        };
        match self.channel_write(m, &[("channel", channel)]).await {
            Err(ApiError::Slack { error, .. })
                if error == "already_starred" || error == "not_starred" =>
            {
                Ok(())
            }
            r => r,
        }
    }

    /// `conversations.members`, every page (public Web API shape; not
    /// captured).
    pub async fn channel_members(&self, channel: &str) -> Result<Vec<String>, ApiError> {
        let params = vec![
            ("channel".to_string(), channel.to_string()),
            ("limit".to_string(), "1000".to_string()),
        ];
        let mut pages = std::pin::pin!(self.pages::<MembersResp>(
            method::CONVERSATIONS_MEMBERS,
            params,
            Priority::User
        ));
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        while let Some(page) = pages.next().await {
            for id in page?.members {
                if seen.insert(id.clone()) {
                    out.push(id);
                }
            }
        }
        Ok(out)
    }

    async fn channel_write(
        &self,
        m: crate::Method,
        params: &[(&str, &str)],
    ) -> Result<(), ApiError> {
        let _: Done = self.call_write(m, params, Priority::User).await?;
        Ok(())
    }
}
