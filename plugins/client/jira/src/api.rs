//! Jira Cloud's REST API v3, called directly over the host's `http` grant.
//! The plugin signs in with the user's email and an API token, set in
//! Parla's Settings (`site`, `email` and the secret `api_token`; see
//! [`crate::login`]), and never runs a local program.
//!
//! Every request URL is built from the site the user signed in to, never
//! from a link: a link to another site gets [`Failure::OtherSite`] without
//! any request, so the token cannot reach a host the user did not sign in
//! to. The key of the issue is checked ([`crate::target::valid_key`]) before
//! it enters a path.

use std::collections::VecDeque;
use std::rc::Rc;

use parla_client_plugin_sdk::Error;
use parla_client_plugin_sdk::host::http::{self, Method, Request, Response};
use parla_client_plugin_sdk::host::settings::{self, SettingValue};
use parla_client_plugin_sdk::host::{self, LogLevel, secrets};
use parla_client_plugin_sdk::plugin_state;
use serde_json::Value;

use crate::target;

const TIMEOUT_MS: u32 = 15_000;
/// The secret setting that holds the API token; `site` and `email` are
/// string settings.
const TOKEN_SECRET: &str = "api_token";
const SITE_KEY: &str = "site";
const EMAIL_KEY: &str = "email";
/// The fields the cards and the panel read.
pub const FIELDS: &str = "summary,status,assignee,priority,issuetype,reporter,created,updated,labels,description,comment";

/// Why Jira gave nothing to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No sign-in is saved.
    NotSignedIn,
    /// The link is for another site than the one signed in to; carries the
    /// site signed in to. No request was made.
    OtherSite(String),
    /// The site typed in the sign-in form is not a Jira Cloud address.
    BadSite,
    /// 401: the email or the token is not accepted.
    Unauthorized,
    /// 403: the account may not see the issue.
    Forbidden,
    NotFound,
    /// No connection, or the host refused the request.
    Offline,
    /// Jira's rate limit, or the host's own request limit.
    TooMany,
    /// More data than the host passes on.
    TooLarge,
    /// Any other HTTP status.
    Status(u16),
    /// A write Jira refused, with the first message it gave.
    Refused(String),
}

/// What the plugin has saved about the sign-in.
#[derive(Clone, PartialEq, Eq)]
pub struct Creds {
    pub site: String,
    pub email: String,
    token: String,
}

// A token must never reach a log or a failed assertion.
impl std::fmt::Debug for Creds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Creds")
            .field("site", &self.site)
            .field("email", &self.email)
            .field("token", &"<hidden>")
            .finish()
    }
}

/// Who `/myself` says the credentials belong to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub email: String,
}

/// A string setting, trimmed; `None` when it is unset or empty.
fn setting_text(key: &str) -> Option<String> {
    match settings::setting(key) {
        Ok(Some(SettingValue::Text(text))) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        }
        _ => None,
    }
}

/// The sign-in from Settings, or [`Failure::NotSignedIn`] when one of the
/// three is empty, or [`Failure::BadSite`] when the site is not a Jira Cloud
/// address.
pub fn creds() -> Result<Creds, Failure> {
    let token = match secrets::secret_get(TOKEN_SECRET) {
        Ok(Some(token)) if !token.trim().is_empty() => token.trim().to_owned(),
        Ok(_) => return Err(Failure::NotSignedIn),
        Err(error) => return Err(host_failure(error)),
    };
    let site = setting_text(SITE_KEY).ok_or(Failure::NotSignedIn)?;
    let site = target::normalise_site(&site).ok_or(Failure::BadSite)?;
    let email = setting_text(EMAIL_KEY).ok_or(Failure::NotSignedIn)?;
    Ok(Creds { site, email, token })
}

/// The sign-in saved in Settings, checked against `/rest/api/3/myself`.
pub fn verify_saved() -> Result<(Creds, Account), Failure> {
    let creds = creds()?;
    let account = verify(&creds.site, &creds.email, &creds.token)?;
    Ok((creds, account))
}

/// Checks an email and a token against `/rest/api/3/myself` of `site`. The
/// only request that goes to a site the user has not signed in to yet, and
/// only to one that is a Jira Cloud address.
pub fn verify(site: &str, email: &str, token: &str) -> Result<Account, Failure> {
    let site = target::normalise_site(site).ok_or(Failure::BadSite)?;
    let request = Request {
        method: Method::Get,
        url: format!("https://{site}/rest/api/3/myself"),
        headers: headers(email, token),
        body: None,
        timeout_ms: TIMEOUT_MS,
    };
    let response = http::fetch(&request).map_err(host_failure)?;
    check(&response)?;
    let value: Value =
        serde_json::from_slice(&response.body).map_err(|_| Failure::Status(response.status))?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Ok(Account {
        name: text("displayName"),
        email: text("emailAddress"),
    })
}

/// The issue of `site`, with [`FIELDS`]. A site other than the one signed
/// in to is refused before any request.
pub fn issue(site: &str, key: &str) -> Result<Value, Failure> {
    let creds = creds()?;
    if creds.site != site {
        return Err(Failure::OtherSite(creds.site));
    }
    let key = target::valid_key(key).ok_or(Failure::NotFound)?;
    let request = get_request(&creds, &format!("/rest/api/3/issue/{key}?fields={FIELDS}"));
    let cached = snapshot(&request);
    let response = http::fetch(&request).map_err(host_failure)?;
    let _ = host::log(LogLevel::Debug, &format!("issue {key} {}", response.status));
    let response = settle(&request, response, cached);
    check(&response)?;
    serde_json::from_slice(&response.body).map_err(|_| Failure::Status(response.status))
}

/// Most projects and most issue types or moves one list holds.
pub const MAX_LIST: usize = 50;
/// Longest error message shown from Jira, in characters.
const MAX_ERROR_CHARS: usize = 300;

/// The sign-in for `site`; a site other than the one signed in to is
/// refused before any request.
fn creds_for(site: &str) -> Result<Creds, Failure> {
    let creds = creds()?;
    if creds.site == site {
        Ok(creds)
    } else {
        Err(Failure::OtherSite(creds.site))
    }
}

/// A request that is never conditional: lists that change under the user
/// (moves, projects) are read fresh and never stored.
fn plain_request(creds: &Creds, method: Method, path: &str, body: Option<&Value>) -> Request {
    let mut headers = headers(&creds.email, &creds.token);
    if body.is_some() {
        headers.push(("content-type".into(), "application/json".into()));
    }
    Request {
        method,
        url: format!("https://{}{path}", creds.site),
        headers,
        body: body.map(|body| body.to_string().into_bytes()),
        timeout_ms: TIMEOUT_MS,
    }
}

fn send(
    creds: &Creds,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Result<Response, Failure> {
    let request = plain_request(creds, method, path, body);
    let response = http::fetch(&request).map_err(host_failure)?;
    let _ = host::log(LogLevel::Debug, &format!("{path} {}", response.status));
    check_write(&response)?;
    Ok(response)
}

fn json_of(response: &Response) -> Result<Value, Failure> {
    serde_json::from_slice(&response.body).map_err(|_| Failure::Status(response.status))
}

/// Jira's first error message of a refused write: the first of
/// `errorMessages`, else the first value of `errors`.
pub fn first_error(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let message = value
        .get("errorMessages")
        .and_then(Value::as_array)
        .and_then(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .find(|m| !m.is_empty())
        })
        .or_else(|| {
            value
                .get("errors")
                .and_then(Value::as_object)
                .and_then(|map| {
                    map.values()
                        .filter_map(Value::as_str)
                        .find(|m| !m.is_empty())
                })
        })?;
    Some(message.chars().take(MAX_ERROR_CHARS).collect())
}

/// Like [`check`], but a refusal that carries a message is
/// [`Failure::Refused`] with that message.
fn check_write(response: &Response) -> Result<(), Failure> {
    if (200..300).contains(&response.status) {
        return Ok(());
    }
    if matches!(response.status, 401 | 429) {
        return check(response);
    }
    match first_error(&response.body) {
        Some(message) => Err(Failure::Refused(message)),
        None => check(response),
    }
}

/// Adds a comment (plain paragraphs as Atlassian Document Format).
pub fn add_comment(site: &str, key: &str, text: &str) -> Result<(), Failure> {
    // Never an empty comment, whatever reached here.
    if text.trim().is_empty() {
        return Err(Failure::Refused(crate::strings::t("comment-first")));
    }
    let creds = creds_for(site)?;
    let key = target::valid_key(key).ok_or(Failure::NotFound)?;
    let body = serde_json::json!({ "body": crate::adf::doc(text) });
    send(
        &creds,
        Method::Post,
        &format!("/rest/api/3/issue/{key}/comment"),
        Some(&body),
    )
    .map(drop)
}

/// A move the issue can take now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    pub id: String,
    pub name: String,
}

/// The moves open to the issue, read when the user asks for them.
pub fn transitions(site: &str, key: &str) -> Result<Vec<Transition>, Failure> {
    let creds = creds_for(site)?;
    let key = target::valid_key(key).ok_or(Failure::NotFound)?;
    let response = send(
        &creds,
        Method::Get,
        &format!("/rest/api/3/issue/{key}/transitions"),
        None,
    )?;
    let value = json_of(&response)?;
    Ok(value
        .get("transitions")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?;
                    let name = item.get("name")?.as_str()?;
                    numeric_id(id)?;
                    Some(Transition {
                        id: id.to_owned(),
                        name: name.to_owned(),
                    })
                })
                .take(MAX_LIST)
                .collect()
        })
        .unwrap_or_default())
}

/// Moves the issue by a transition id from [`transitions`].
pub fn transition(site: &str, key: &str, id: &str) -> Result<(), Failure> {
    let creds = creds_for(site)?;
    let key = target::valid_key(key).ok_or(Failure::NotFound)?;
    let id = numeric_id(id).ok_or(Failure::NotFound)?;
    let body = serde_json::json!({ "transition": { "id": id } });
    send(
        &creds,
        Method::Post,
        &format!("/rest/api/3/issue/{key}/transitions"),
        Some(&body),
    )
    .map(drop)
}

/// Jira's ids are decimal strings; anything else never enters a body.
pub fn numeric_id(id: &str) -> Option<&str> {
    let ok = !id.is_empty() && id.len() <= 12 && id.bytes().all(|b| b.is_ascii_digit());
    ok.then_some(id)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub key: String,
    pub name: String,
}

/// The first [`MAX_LIST`] projects the account can create issues in.
pub fn projects(site: &str) -> Result<Vec<Project>, Failure> {
    let creds = creds_for(site)?;
    let response = send(
        &creds,
        Method::Get,
        &format!("/rest/api/3/project/search?maxResults={MAX_LIST}&orderBy=name&action=create"),
        None,
    )?;
    let value = json_of(&response)?;
    Ok(value
        .get("values")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let key = target::valid_project(item.get("key")?.as_str()?)?;
                    let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
                    Some(Project {
                        key,
                        name: name.to_owned(),
                    })
                })
                .take(MAX_LIST)
                .collect()
        })
        .unwrap_or_default())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssueType {
    pub id: String,
    pub name: String,
}

/// The issue types of one project (`values` on Jira Cloud, `issueTypes` on
/// older answers).
pub fn issue_types(site: &str, project: &str) -> Result<Vec<IssueType>, Failure> {
    let creds = creds_for(site)?;
    let project = target::valid_project(project).ok_or(Failure::NotFound)?;
    let response = send(
        &creds,
        Method::Get,
        &format!("/rest/api/3/issue/createmeta/{project}/issuetypes?maxResults={MAX_LIST}"),
        None,
    )?;
    let value = json_of(&response)?;
    let list = value
        .get("values")
        .or_else(|| value.get("issueTypes"))
        .and_then(Value::as_array);
    Ok(list
        .map(|list| {
            list.iter()
                .filter(|item| item.get("subtask").and_then(Value::as_bool) != Some(true))
                .filter_map(|item| {
                    let id = numeric_id(item.get("id")?.as_str()?)?;
                    let name = item.get("name")?.as_str()?;
                    Some(IssueType {
                        id: id.to_owned(),
                        name: name.to_owned(),
                    })
                })
                .take(MAX_LIST)
                .collect()
        })
        .unwrap_or_default())
}

/// Creates the issue and answers its key.
pub fn create_issue(
    site: &str,
    project: &str,
    issue_type: &str,
    summary: &str,
    description: &str,
) -> Result<String, Failure> {
    let creds = creds_for(site)?;
    let project = target::valid_project(project).ok_or(Failure::NotFound)?;
    let issue_type = numeric_id(issue_type).ok_or(Failure::NotFound)?;
    let mut fields = serde_json::json!({
        "project": { "key": project },
        "issuetype": { "id": issue_type },
        "summary": summary,
    });
    if !description.trim().is_empty() {
        fields["description"] = crate::adf::doc(description);
    }
    let body = serde_json::json!({ "fields": fields });
    let response = send(&creds, Method::Post, "/rest/api/3/issue", Some(&body))?;
    let value = json_of(&response)?;
    value
        .get("key")
        .and_then(Value::as_str)
        .and_then(target::valid_key)
        .ok_or(Failure::Status(response.status))
}

fn get_request(creds: &Creds, path: &str) -> Request {
    let url = format!("https://{}{path}", creds.site);
    let mut headers = headers(&creds.email, &creds.token);
    let etag = CACHE.with(|cache| {
        cache.bind(&format!("{}\n{}\n{}", creds.site, creds.email, creds.token));
        cache.get(&url).map(|entry| entry.etag.clone())
    });
    if let Some(etag) = etag {
        headers.push(("if-none-match".into(), etag));
    }
    Request {
        method: Method::Get,
        url,
        headers,
        body: None,
        timeout_ms: TIMEOUT_MS,
    }
}

fn headers(email: &str, token: &str) -> Vec<(String, String)> {
    vec![
        ("accept".into(), "application/json".into()),
        ("authorization".into(), auth_header(email, token)),
    ]
}

/// `Basic base64(email:token)`, Jira Cloud's API token scheme.
pub fn auth_header(email: &str, token: &str) -> String {
    format!(
        "Basic {}",
        base64(format!("{}:{}", email.trim(), token.trim()).as_bytes())
    )
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// The stored body the request's `If-None-Match` stands for.
fn snapshot(request: &Request) -> Option<Rc<Vec<u8>>> {
    header(&request.headers, "if-none-match")?;
    CACHE.with(|cache| cache.get(&request.url).map(|entry| entry.body.clone()))
}

/// A 304 becomes the body the request was sent with, as a 200; a 200 with
/// an ETag is stored when small enough. Errors are never kept.
fn settle(request: &Request, mut response: Response, cached: Option<Rc<Vec<u8>>>) -> Response {
    match response.status {
        304 => {
            if let Some(body) = cached {
                response.status = 200;
                response.body = Rc::try_unwrap(body).unwrap_or_else(|shared| (*shared).clone());
            }
            response
        }
        200 if response.body.len() <= CACHE_BODY_MAX => {
            if let Some(etag) = header(&response.headers, "etag") {
                let etag = etag.to_owned();
                let body = response.body.clone();
                CACHE.with(|cache| cache.put(request.url.clone(), etag, body));
            }
            response
        }
        _ => response,
    }
}

/// Most entries and most bytes of bodies the cache keeps.
pub const CACHE_ENTRIES: usize = 32;
pub const CACHE_BYTES: usize = 1024 * 1024;
/// A body over this is never kept: the guest has little memory.
pub const CACHE_BODY_MAX: usize = 256 * 1024;

pub struct Entry {
    key: String,
    etag: String,
    body: Rc<Vec<u8>>,
}

/// ETags and bodies of earlier GETs, oldest first, for conditional
/// requests. Bound by [`CACHE_ENTRIES`] and [`CACHE_BYTES`]; it belongs to
/// one sign-in and is emptied when that changes.
#[derive(Default)]
pub struct Cache {
    identity: String,
    entries: VecDeque<Entry>,
    bytes: usize,
}

impl Cache {
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.key == key)
    }

    pub fn put(&mut self, key: String, etag: String, body: Vec<u8>) {
        self.remove(&key);
        if body.len() > CACHE_BODY_MAX {
            return;
        }
        self.bytes += body.len();
        self.entries.push_back(Entry {
            key,
            etag,
            body: Rc::new(body),
        });
        while self.entries.len() > CACHE_ENTRIES || self.bytes > CACHE_BYTES {
            if let Some(oldest) = self.entries.pop_front() {
                self.bytes -= oldest.body.len();
            }
        }
    }

    fn remove(&mut self, key: &str) {
        if let Some(at) = self.entries.iter().position(|entry| entry.key == key)
            && let Some(old) = self.entries.remove(at)
        {
            self.bytes -= old.body.len();
        }
    }

    /// Keeps the cache for one sign-in only.
    fn bind(&mut self, identity: &str) {
        if self.identity != identity {
            self.clear();
            self.identity = identity.to_owned();
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.identity.clear();
    }
}

plugin_state!(static CACHE: Cache = Cache {
    identity: String::new(),
    entries: VecDeque::new(),
    bytes: 0,
});

/// Forgets every stored answer, for the tests (the cache also empties by
/// itself when the site, the email or the token changes).
#[cfg(test)]
pub fn clear_cache() {
    CACHE.with(Cache::clear);
}

/// The cache's size, for the tests.
#[cfg(test)]
pub fn cache_size() -> (usize, usize) {
    CACHE.with(|cache| (cache.len(), cache.bytes()))
}

/// Stores an answer as a GET of `url` would, for the tests.
#[cfg(test)]
pub fn cache_put(url: &str, etag: &str, body: Vec<u8>) {
    CACHE.with(|cache| cache.put(url.to_owned(), etag.to_owned(), body));
}

/// Maps Jira's status to a failure the card can explain.
fn check(response: &Response) -> Result<(), Failure> {
    match response.status {
        200..=299 => Ok(()),
        401 => Err(Failure::Unauthorized),
        403 => Err(Failure::Forbidden),
        404 => Err(Failure::NotFound),
        429 => Err(Failure::TooMany),
        status => Err(Failure::Status(status)),
    }
}

pub(crate) fn host_failure(error: Error) -> Failure {
    match error {
        Error::Offline | Error::Failed(_) | Error::Denied(_) => Failure::Offline,
        Error::Limit(what) => {
            let what = what.to_lowercase();
            if ["output", "size", "bytes", "body"]
                .iter()
                .any(|word| what.contains(word))
            {
                Failure::TooLarge
            } else {
                Failure::TooMany
            }
        }
        _ => Failure::Status(0),
    }
}
