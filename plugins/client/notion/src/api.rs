//! Notion's REST API over the host's `http` grant. The plugin holds the
//! user's internal integration token (the `token` secret setting, kept by the
//! host's `secrets` and filled in Settings) and never
//! runs a local program. The API version is pinned. Reads, and the writes the
//! panels make after a confirmation. A 429 is shown with Notion's
//! `Retry-After`; nothing retries by itself.

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{self, Method, Request, Response};
use parla_client_plugin_sdk::host::secrets;
use parla_client_plugin_sdk::host::{self, LogLevel};
use parla_client_plugin_sdk::plugin_state;
use serde_json::{Value, json};

use crate::target;

const BASE: &str = "https://api.notion.com/v1";
/// Pinned: the `database_id` parent and the property shapes of this version.
pub const NOTION_VERSION: &str = "2022-06-28";
/// The secret setting (and secret key) that holds the integration token.
pub const TOKEN_SECRET: &str = "token";
const TIMEOUT_MS: u32 = 15_000;
const MAX_REASON_CHARS: usize = 200;
/// Blocks read for the panel: the first page of results only.
pub const BLOCKS_PAGE: usize = 50;
/// Databases offered in the picker.
pub const MAX_DATABASES: usize = 50;
/// Most users whose names are kept, least recently used out first.
const USER_CACHE: usize = 64;
/// Longest text one Notion rich text element takes.
pub const MAX_RICH_TEXT: usize = 2_000;

/// Why Notion gave nothing to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    NotSignedIn,
    /// No connection, or the host refused the request.
    Offline,
    /// Notion's rate limit (with its `Retry-After` in seconds), or the host's
    /// own request limit.
    TooMany(Option<u32>),
    /// More data than the host passes on.
    TooLarge,
    /// 404: the page does not exist, or is not shared with the integration.
    NotFound,
    /// 403: the integration lacks the capability this needs.
    Forbidden,
    /// Any other HTTP status.
    Status(u16),
    /// Notion answered with a message.
    Refused(String),
}

/// The `Authorization` value for a token.
pub fn auth_header(token: &str) -> String {
    format!("Bearer {token}")
}

/// A fixed-capacity, least-recently-used list of user names. A user whose
/// name Notion would not give (no user capability) is kept as `None`.
struct Users {
    entries: Vec<(String, Option<String>)>,
    /// A hash of the token the names were read with: Settings can swap the
    /// token at any time, and another integration may see other users.
    token: u64,
}

impl Users {
    fn get(&mut self, id: &str) -> Option<Option<String>> {
        let at = self.entries.iter().position(|(key, _)| key == id)?;
        let entry = self.entries.remove(at);
        let name = entry.1.clone();
        self.entries.push(entry);
        Some(name)
    }

    fn put(&mut self, id: &str, name: Option<String>) {
        self.entries.retain(|(key, _)| key != id);
        if self.entries.len() >= USER_CACHE {
            self.entries.remove(0);
        }
        self.entries.push((id.to_string(), name));
    }
}

plugin_state!(static USERS: Users = Users { entries: Vec::new(), token: 0 });

fn token_tag(token: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    hasher.finish()
}

/// The token saved by the user, or [`Failure::NotSignedIn`].
pub fn token() -> Result<String, Failure> {
    match secrets::secret_get(TOKEN_SECRET) {
        Ok(Some(token)) if !token.trim().is_empty() => Ok(token.trim().to_string()),
        Ok(_) => Err(Failure::NotSignedIn),
        Err(error) => Err(host_failure(error)),
    }
}

/// Forgets the user names read so far, for when the token may have changed.
pub fn forget_users() {
    USERS.with(|users| users.entries.clear());
}

pub(crate) fn host_failure(error: Error) -> Failure {
    match error {
        Error::Offline | Error::Failed(_) | Error::Denied(_) => Failure::Offline,
        Error::Limit(what) => {
            let what = what.to_lowercase();
            if ["stdout", "output", "size", "bytes", "body"]
                .iter()
                .any(|word| what.contains(word))
            {
                Failure::TooLarge
            } else {
                Failure::TooMany(None)
            }
        }
        _ => Failure::Status(0),
    }
}

/// One request with the saved token; `path` starts with `/` and holds only
/// ids that passed [`target::normalize`].
fn call(method: Method, path: &str, body: Option<&Value>) -> Result<Value, Failure> {
    call_with(&token()?, method, path, body)
}

/// One request with this token, which need not be saved yet.
fn call_with(
    token: &str,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Result<Value, Failure> {
    let mut headers = vec![
        ("accept".to_string(), "application/json".to_string()),
        ("authorization".to_string(), auth_header(token)),
        ("notion-version".to_string(), NOTION_VERSION.to_string()),
    ];
    let body = match body {
        Some(value) => {
            headers.push(("content-type".into(), "application/json".into()));
            Some(serde_json::to_vec(value).map_err(|_| Failure::Status(0))?)
        }
        None => None,
    };
    let request = Request {
        method,
        url: format!("{BASE}{path}"),
        headers,
        body,
        timeout_ms: TIMEOUT_MS,
    };
    let response = http::fetch(&request).map_err(host_failure)?;
    let _ = host::log(LogLevel::Debug, &format!("notion {}", response.status));
    decode(&response)
}

fn decode(response: &Response) -> Result<Value, Failure> {
    let parsed: Option<Value> = serde_json::from_slice(&response.body).ok();
    match response.status {
        401 => return Err(Failure::NotSignedIn),
        403 => return Err(Failure::Forbidden),
        404 => return Err(Failure::NotFound),
        429 => return Err(Failure::TooMany(retry_after(response))),
        _ => {}
    }
    if !(200..=299).contains(&response.status) {
        let message = parsed.as_ref().map(reason).unwrap_or_default();
        return Err(if response.status == 400 && !message.is_empty() {
            Failure::Refused(message)
        } else {
            Failure::Status(response.status)
        });
    }
    parsed.ok_or(Failure::Status(response.status))
}

/// `Retry-After` in whole seconds, when Notion sent a sane one.
fn retry_after(response: &Response) -> Option<u32> {
    response
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))
        .and_then(|(_, value)| value.trim().parse::<u32>().ok())
        .filter(|seconds| (1..=3_600).contains(seconds))
}

/// The error message on one line, shortened.
fn reason(error: &Value) -> String {
    error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(MAX_REASON_CHARS)
        .collect()
}

/// The name of the integration a token belongs to, which proves Notion
/// accepts it.
pub fn bot(token: &str) -> Result<String, Failure> {
    let data = call_with(token, Method::Get, "/users/me", None)?;
    match data.get("name").and_then(Value::as_str) {
        Some(name) if !name.trim().is_empty() => Ok(name.trim().to_string()),
        // A bot without a name still proves the token works.
        _ if data.get("id").is_some_and(Value::is_string) => Ok(String::new()),
        _ => Err(Failure::NotSignedIn),
    }
}

/// The page (or database row) at `id`, as Notion's JSON.
pub fn page(id: &str) -> Result<Value, Failure> {
    let data = call(Method::Get, &format!("/pages/{id}"), None)?;
    if data.get("object").and_then(Value::as_str) == Some("page") {
        Ok(data)
    } else {
        Err(Failure::NotFound)
    }
}

/// The page's blocks: the first page of results only, with whether Notion
/// has more.
pub fn blocks(id: &str) -> Result<(Vec<Value>, bool), Failure> {
    let data = call(
        Method::Get,
        &format!("/blocks/{id}/children?page_size={BLOCKS_PAGE}"),
        None,
    )?;
    let results = data
        .get("results")
        .and_then(Value::as_array)
        .map(|list| list.iter().take(BLOCKS_PAGE).cloned().collect())
        .unwrap_or_default();
    let more = data.get("has_more").and_then(Value::as_bool) == Some(true);
    Ok((results, more))
}

/// The name of a user, or `None` when Notion gives none (an integration
/// without the user capability gets a 403). Kept in a small cache.
pub fn user_name(id: &str) -> Option<String> {
    let id = target::normalize(id)?;
    let tag = token_tag(&token().ok()?);
    USERS.with(|users| {
        if users.token != tag {
            users.entries.clear();
            users.token = tag;
        }
    });
    if let Some(known) = USERS.with(|users| users.get(&id)) {
        return known;
    }
    let name = match call(Method::Get, &format!("/users/{id}"), None) {
        Ok(user) => user
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string),
        Err(Failure::Forbidden | Failure::NotFound) => None,
        // A failure that may pass is not remembered.
        Err(_) => return None,
    };
    USERS.with(|users| users.put(&id, name.clone()));
    name
}

/// A database's JSON: its title and its property schema.
pub fn database(id: &str) -> Result<Value, Failure> {
    call(Method::Get, &format!("/databases/{id}"), None)
}

/// The databases the integration can see, as `(id, title)`, at most 50.
pub fn databases() -> Result<Vec<(String, String)>, Failure> {
    let body = json!({
        "filter": { "property": "object", "value": "database" },
        "page_size": MAX_DATABASES,
    });
    let data = call(Method::Post, "/search", Some(&body))?;
    let results = data
        .get("results")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    Ok(results
        .iter()
        .filter_map(|db| {
            let id = target::normalize(db.get("id")?.as_str()?)?;
            let title = plain(db.get("title"));
            Some((id, title))
        })
        .take(MAX_DATABASES)
        .collect())
}

/// The plain text of a rich text array.
pub fn plain(rich: Option<&Value>) -> String {
    rich.and_then(Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.get("plain_text").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default()
}

fn rich_text(text: &str) -> Value {
    json!([{ "type": "text", "text": { "content": text } }])
}

/// A comment on a page, as the integration.
pub fn comment_create(page_id: &str, text: &str) -> Result<(), Failure> {
    let id = target::normalize(page_id).ok_or(Failure::Status(0))?;
    let body = json!({ "parent": { "page_id": id }, "rich_text": rich_text(text) });
    call(Method::Post, "/comments", Some(&body)).map(drop)
}

/// A new row's link and title.
pub struct Created {
    pub title: String,
    pub url: String,
}

/// The properties of a new row in a database with this schema: the text in
/// its title property and, when the database has a URL property, the link.
/// `None` when the schema has no title property.
pub fn row_properties(schema: &Value, title: &str, link: Option<&str>) -> Option<Value> {
    let properties = schema.get("properties")?.as_object()?;
    let title_name = properties
        .iter()
        .find(|(_, p)| p.get("type").and_then(Value::as_str) == Some("title"))
        .map(|(name, _)| name.as_str())?;
    let mut out = serde_json::Map::new();
    out.insert(title_name.to_string(), json!({ "title": rich_text(title) }));
    if let Some(link) = link {
        let urls: Vec<&str> = properties
            .iter()
            .filter(|(_, p)| p.get("type").and_then(Value::as_str) == Some("url"))
            .map(|(name, _)| name.as_str())
            .collect();
        // A property named like a link wins; else the first URL property.
        let named = urls
            .iter()
            .find(|name| {
                let name = name.to_lowercase();
                ["url", "link", "source", "enlace", "enllaç"]
                    .iter()
                    .any(|word| name.contains(word))
            })
            .or(urls.first());
        if let Some(name) = named {
            out.insert((*name).to_string(), json!({ "url": link }));
        }
    }
    Some(Value::Object(out))
}

/// Saves a new row in a database: the title, the link when there is a URL
/// property, and the rest of the text as the page body.
pub fn create_row(
    database_id: &str,
    title: &str,
    body: &str,
    link: Option<&str>,
) -> Result<Created, Failure> {
    let id = target::normalize(database_id).ok_or(Failure::Status(0))?;
    let schema = database(&id)?;
    let properties = row_properties(&schema, title, link)
        .ok_or_else(|| Failure::Refused(crate::strings::t("new-no-title-property")))?;
    let mut request = json!({
        "parent": { "database_id": id },
        "properties": properties,
    });
    let children: Vec<Value> = chunks(body, MAX_RICH_TEXT - 100)
        .into_iter()
        .take(5)
        .map(|text| {
            json!({
                "object": "block",
                "type": "paragraph",
                "paragraph": { "rich_text": rich_text(&text) },
            })
        })
        .collect();
    if !children.is_empty() {
        request["children"] = Value::Array(children);
    }
    let created = call(Method::Post, "/pages", Some(&request))?;
    let url = created
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Ok(Created {
        title: title.to_string(),
        url,
    })
}

/// `text` in pieces of at most `size` characters.
fn chunks(text: &str, size: usize) -> Vec<String> {
    let chars: Vec<char> = text.trim().chars().collect();
    chars
        .chunks(size)
        .map(|piece| piece.iter().collect())
        .collect()
}
