//! The user's drafts (`drafts.*`), as the web client sends them (2026-12-15
//! capture, see docs/providers/slack/web-client/drafts.md). Writes run at
//! `Priority::User` and are never retried blindly (`call_write`). Blocks cross
//! this layer as the JSON text the web client posts.

use serde::Deserialize;
use serde_json::Value;

use crate::{ApiError, Priority, WebClient, method};

/// Drafts one `drafts.list` read follows to at most, whatever the server says.
const MAX_DRAFTS: usize = 1000;
/// The page size the web client asks for at boot.
const PAGE: &str = "25";
/// Pages followed at most, so a cursor that never ends cannot loop.
const MAX_PAGES: usize = 40;

/// The `_x_*` params every call of the web client carries after its own.
const TAIL: [(&str, &str); 3] = [
    ("_x_mode", "online"),
    ("_x_app_name", "client"),
    ("_x_sonic", "true"),
];

/// One destination of a draft: a channel, plus a parent for a thread reply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct DraftDestination {
    pub channel_id: String,
    pub thread_ts: Option<String>,
    pub broadcast: bool,
    /// Only on direct-message drafts (the server adds them).
    pub user_ids: Vec<String>,
}

/// A draft as the server reports it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct DraftRaw {
    pub id: String,
    pub blocks: Vec<Value>,
    pub destinations: Vec<DraftDestination>,
    pub file_ids: Vec<String>,
    /// 0 when the draft is not scheduled.
    pub date_scheduled: f64,
    /// Server time of the last edit, `"1794526042.797451"`.
    pub last_updated_ts: String,
    pub is_sent: bool,
    pub is_deleted: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ListResp {
    drafts: Vec<DraftRaw>,
    has_more: bool,
    response_metadata: crate::ResponseMetadata,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Written {
    draft: DraftRaw,
}

#[derive(Deserialize)]
struct Done {}

/// The `destinations` param: a channel, or a thread reply that is not also
/// sent to the channel.
fn destinations(channel: &str, thread_ts: Option<&str>) -> String {
    match thread_ts {
        Some(t) => serde_json::json!([{
            "broadcast": false,
            "channel_id": channel,
            "thread_ts": t
        }]),
        None => serde_json::json!([{ "channel_id": channel }]),
    }
    .to_string()
}

impl WebClient {
    /// `drafts.list` for the active drafts, following a cursor while the server
    /// says there are more (none was seen), at most 1000 drafts.
    pub async fn list_drafts(&self) -> Result<Vec<DraftRaw>, ApiError> {
        let mut out: Vec<DraftRaw> = Vec::new();
        let mut cursor = String::new();
        for _ in 0..MAX_PAGES {
            let mut params = vec![
                ("is_active", "true"),
                ("limit", PAGE),
                ("_x_reason", "client-v2-boot-team"),
            ];
            params.extend(TAIL);
            if !cursor.is_empty() {
                params.push(("cursor", cursor.as_str()));
            }
            let r: ListResp = self
                .call(method::DRAFTS_LIST, &params, Priority::User)
                .await?;
            out.extend(r.drafts);
            let next = r.response_metadata.next_cursor.unwrap_or_default();
            if !r.has_more || next.is_empty() || next == cursor || out.len() >= MAX_DRAFTS {
                break;
            }
            cursor = next;
        }
        out.truncate(MAX_DRAFTS);
        Ok(out)
    }

    /// `drafts.create`: a new draft for a channel or a thread; `blocks` is the
    /// JSON array text, `client_msg_id` a fresh uuid.
    pub async fn create_draft(
        &self,
        blocks: &str,
        channel: &str,
        thread_ts: Option<&str>,
        client_msg_id: &str,
    ) -> Result<DraftRaw, ApiError> {
        let dest = destinations(channel, thread_ts);
        let mut params = vec![
            ("blocks", blocks),
            ("client_msg_id", client_msg_id),
            ("attachments", "[]"),
            ("destinations", dest.as_str()),
            ("file_ids", "[]"),
            ("is_from_composer", "false"),
            ("_x_reason", "MessageInput:updateDraft"),
        ];
        params.extend(TAIL);
        let r: Written = self
            .call_write(method::DRAFTS_CREATE, &params, Priority::User)
            .await?;
        Ok(r.draft)
    }

    /// `drafts.update`: the whole new content; `edited_ms` is the client clock
    /// of this edit and `file_ids` the draft's own, sent back as they came.
    pub async fn update_draft(
        &self,
        draft_id: &str,
        blocks: &str,
        channel: &str,
        thread_ts: Option<&str>,
        edited_ms: i64,
        file_ids: &[String],
    ) -> Result<DraftRaw, ApiError> {
        let dest = destinations(channel, thread_ts);
        let edited = edited_ms.to_string();
        let files = serde_json::to_string(file_ids).unwrap_or_else(|_| "[]".into());
        let mut params = vec![
            ("blocks", blocks),
            ("client_last_updated_ts", edited.as_str()),
            ("attachments", "[]"),
            ("destinations", dest.as_str()),
            ("draft_id", draft_id),
            ("file_ids", files.as_str()),
            ("is_from_composer", "false"),
            ("_x_reason", "MessageInput:updateDraft"),
        ];
        params.extend(TAIL);
        let r: Written = self
            .call_write(method::DRAFTS_UPDATE, &params, Priority::User)
            .await?;
        Ok(r.draft)
    }

    /// `drafts.delete`; `edited_ms` is the draft's last client edit time. The
    /// draft's files are kept (`skip_file_deletion`), as the composer does.
    pub async fn delete_draft(&self, draft_id: &str, edited_ms: i64) -> Result<(), ApiError> {
        let edited = edited_ms.to_string();
        let mut params = vec![
            ("client_last_updated_ts", edited.as_str()),
            ("draft_id", draft_id),
            ("skip_file_deletion", "true"),
            ("_x_reason", "MessageInput:updateDraft"),
        ];
        params.extend(TAIL);
        let _: Done = self
            .call_write(method::DRAFTS_DELETE, &params, Priority::User)
            .await?;
        Ok(())
    }
}
