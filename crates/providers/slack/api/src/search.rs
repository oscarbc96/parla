//! Search: messages, files, people and channels (what is verified is in
//! docs/providers/slack/web-client/search.md). The `search.modules.*` family
//! takes a `module` name and a cursor.

use serde::Deserialize;

use crate::people::null_default;
use crate::types::{Conversation, EnterpriseUser, File, Message, Profile, User};
use crate::{ApiError, Method, Priority, WebClient, method};

/// One page of search results and the cursor for the next, when there is one.
#[derive(Debug, Clone)]
pub struct SearchResults<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

/// A matching message with the channel it was found in.
#[derive(Debug, Clone)]
pub struct SearchMessage {
    pub channel: String,
    /// `text` carries the match between U+E000 and U+E001 when `highlight` is on.
    pub message: Message,
}

/// A matching file with where and by whom it was shared, when known.
#[derive(Debug, Clone)]
pub struct SearchFile {
    pub file: File,
    pub channel: Option<String>,
    pub user: Option<String>,
    pub ts: Option<String>,
    /// When the file was uploaded, in epoch seconds (`created`).
    pub created: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Pagination {
    next_cursor: Option<String>,
    /// The web client pages by number (1-based) and reports where it is.
    page: Option<u32>,
    page_count: Option<u32>,
}

impl Pagination {
    /// The next page: a cursor when the server gives one, else the next page
    /// number as a string (see [`WebClient::search`]).
    fn next(self) -> Option<String> {
        if let Some(c) = self.next_cursor.filter(|c| !c.is_empty()) {
            return Some(c);
        }
        let (page, count) = (self.page?, self.page_count?);
        (page < count).then(|| (page + 1).to_string())
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ChannelRef {
    id: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MessageGroup {
    channel: ChannelRef,
    messages: Vec<Message>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct MessagesResp {
    items: Vec<MessageGroup>,
    pagination: Pagination,
}

/// One `search.modules.files` item. The web client's Files browser answers
/// flat file objects (no `file` wrapper, channel or ts); the older synthetic
/// shape wraps the file next to `channel`, `user` and `ts`. Both are read.
struct FileItem {
    file: File,
    channel: Option<ChannelRef>,
    user: Option<String>,
    ts: Option<String>,
    created: Option<i64>,
}

impl<'de> Deserialize<'de> for FileItem {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let v = serde_json::Value::deserialize(d)?;
        let text =
            |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_owned);
        let created = |v: &serde_json::Value| v.get("created").and_then(|x| x.as_i64());
        if let Some(inner) = v.get("file").filter(|f| f.is_object()) {
            let file = File::deserialize(inner).map_err(D::Error::custom)?;
            let channel = v
                .get("channel")
                .filter(|c| c.is_object())
                .and_then(|c| text(c, "id"))
                .map(|id| ChannelRef { id });
            return Ok(FileItem {
                file,
                channel,
                user: text(&v, "user").or_else(|| text(inner, "user")),
                ts: text(&v, "ts"),
                created: created(&v).or_else(|| created(inner)),
            });
        }
        Ok(FileItem {
            file: File::deserialize(&v).map_err(D::Error::custom)?,
            channel: None,
            user: text(&v, "user"),
            ts: None,
            created: created(&v),
        })
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FilesResp {
    items: Vec<FileItem>,
    pagination: Pagination,
}

impl FilesResp {
    fn into_results(self) -> SearchResults<SearchFile> {
        SearchResults {
            items: self
                .items
                .into_iter()
                .map(|i| SearchFile {
                    file: i.file,
                    channel: i.channel.map(|c| c.id).filter(|c| !c.is_empty()),
                    user: i.user,
                    ts: i.ts,
                    created: i.created,
                })
                .collect(),
            next_cursor: self.pagination.next(),
        }
    }
}

/// `items` is required: an answer in another shape is an error, not "nobody".
#[derive(Deserialize)]
struct PeopleResp {
    items: Vec<PersonItem>,
}

/// A person as `search.modules.people` gives them: the username is `username`,
/// the phone may be next to the profile, and there is no `deleted`, `is_bot`
/// or `tz`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct PersonItem {
    #[serde(deserialize_with = "null_default")]
    id: String,
    #[serde(deserialize_with = "null_default")]
    username: String,
    #[serde(deserialize_with = "null_default")]
    phone: String,
    #[serde(deserialize_with = "null_default")]
    team_id: String,
    enterprise_user: Option<EnterpriseUser>,
    #[serde(deserialize_with = "null_default")]
    profile: Profile,
}

impl From<PersonItem> for User {
    fn from(p: PersonItem) -> Self {
        let mut profile = p.profile;
        if profile.phone.is_empty() {
            profile.phone = p.phone;
        }
        User {
            id: p.id,
            name: p.username,
            team_id: p.team_id,
            enterprise_user: p.enterprise_user,
            profile,
            ..User::default()
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ChannelsResp {
    items: Vec<Conversation>,
    pagination: Pagination,
}

/// Most results the server returns per call; larger requests are clamped.
pub const MAX_COUNT: u32 = 100;

/// The `channel_type` the browser sends for the archived channels. A best
/// guess, awaiting a live capture of the web client's archived filter.
const BROWSE_ARCHIVED: &str = "archived";

impl WebClient {
    async fn search<R: serde::de::DeserializeOwned>(
        &self,
        m: Method,
        module: &str,
        query: &str,
        cursor: Option<&str>,
        count: u32,
        extra: &[(&str, &str)],
    ) -> Result<R, ApiError> {
        let count = count.clamp(1, MAX_COUNT).to_string();
        let mut params = vec![
            ("module", module),
            ("query", query),
            ("count", count.as_str()),
        ];
        params.extend_from_slice(extra);
        // A number is a page of the web client's numbered paging; anything
        // else is an opaque cursor.
        if let Some(c) = cursor {
            let numbered = !c.is_empty() && c.chars().all(|ch| ch.is_ascii_digit());
            params.push((if numbered { "page" } else { "cursor" }, c));
        }
        self.call(m, &params, Priority::User).await
    }

    /// Message search, newest first, with match highlights.
    pub async fn search_messages(
        &self,
        query: &str,
        cursor: Option<&str>,
        count: u32,
    ) -> Result<SearchResults<SearchMessage>, ApiError> {
        let r: MessagesResp = self
            .search(
                method::SEARCH_MODULES_MESSAGES,
                "messages",
                query,
                cursor,
                count,
                &[
                    ("highlight", "true"),
                    ("sort", "timestamp"),
                    ("sort_dir", "desc"),
                ],
            )
            .await?;
        let items = r
            .items
            .into_iter()
            .filter(|g| !g.channel.id.is_empty())
            .flat_map(|g| {
                let channel = g.channel.id;
                g.messages
                    .into_iter()
                    .filter(|m| !m.ts.is_empty())
                    .map(move |message| SearchMessage {
                        channel: channel.clone(),
                        message,
                    })
            })
            .collect();
        Ok(SearchResults {
            items,
            next_cursor: r.pagination.next(),
        })
    }

    pub async fn search_files(
        &self,
        query: &str,
        cursor: Option<&str>,
        count: u32,
    ) -> Result<SearchResults<SearchFile>, ApiError> {
        let r: FilesResp = self
            .search(
                method::SEARCH_MODULES_FILES,
                "files",
                query,
                cursor,
                count,
                &[],
            )
            .await?;
        Ok(r.into_results())
    }

    /// The workspace Files page: every file, newest first. `query` is only
    /// `type:` and `creator:` operators (an empty query fails with
    /// `no_query`). Pages are numbered from 1 (`cursor` "2", "3", ...);
    /// sends the params the web client's Files browser sends (2026-12-15).
    pub async fn list_files(
        &self,
        query: &str,
        cursor: Option<&str>,
        count: u32,
    ) -> Result<SearchResults<SearchFile>, ApiError> {
        let r: FilesResp = self
            .search(
                method::SEARCH_MODULES_FILES,
                "files",
                query,
                cursor,
                count,
                &[
                    ("sort", "timestamp"),
                    ("sort_dir", "desc"),
                    ("search_context", "desktop_files_browser"),
                ],
            )
            .await?;
        Ok(r.into_results())
    }

    /// The people the server finds. The answer is partial: `deleted`, `is_bot`,
    /// `tz` and custom fields are unknown, not false or absent.
    pub async fn search_people(&self, query: &str, count: u32) -> Result<Vec<User>, ApiError> {
        let r: PeopleResp = self
            .search(
                method::SEARCH_MODULES_PEOPLE,
                "people",
                query,
                None,
                count,
                &[],
            )
            .await?;
        if let Some(i) = r.items.iter().position(|u| u.id.is_empty()) {
            return Err(ApiError::Decode {
                method: method::SEARCH_MODULES_PEOPLE.name,
                pointer: format!("items[{i}].id"),
                message: "a person without an id".into(),
            });
        }
        Ok(r.items.into_iter().map(User::from).collect())
    }

    pub async fn search_channels(
        &self,
        query: &str,
        count: u32,
    ) -> Result<Vec<Conversation>, ApiError> {
        let r: ChannelsResp = self
            .search(
                method::SEARCH_MODULES_CHANNELS,
                "channels",
                query,
                None,
                count,
                &[],
            )
            .await?;
        Ok(r.items)
    }

    /// The channel browser: every channel the user can see, members or not,
    /// by name, with the params the web client's browser sends (2026-11-24
    /// capture). A blank query lists them all. Pages are numbered from 1
    /// (`cursor` "2", "3", ...). `archived` lists only the archived channels.
    pub async fn browse_channels(
        &self,
        query: &str,
        cursor: Option<&str>,
        count: u32,
        archived: bool,
    ) -> Result<SearchResults<Conversation>, ApiError> {
        let r: ChannelsResp = self
            .search(
                method::SEARCH_MODULES_CHANNELS,
                "channels",
                query,
                Some(cursor.unwrap_or("1")),
                count,
                &[
                    ("sort", "recommended"),
                    (
                        "channel_type",
                        if archived { BROWSE_ARCHIVED } else { "all" },
                    ),
                    ("exclude_my_channels", "0"),
                    ("search_only_my_channels", "false"),
                    ("search_context", "desktop_channel_browser"),
                ],
            )
            .await?;
        Ok(SearchResults {
            items: r.items,
            next_cursor: r.pagination.next(),
        })
    }
}
