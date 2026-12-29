//! Lists: the schema and views of a list file (`files.info`) and its records
//! (`lists.records.list`). Read only; the payload shapes are in
//! docs/providers/slack/web-client/lists.md.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::{ApiError, Priority, WebClient, method};

/// Pages fetched at most, whatever the server says: a stuck cursor must not loop forever.
const MAX_PAGES: u32 = 200;

/// A field that parses to its default when it has an unexpected shape, so one
/// odd value never fails a whole list.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    Ok(serde_json::from_value(Value::deserialize(d)?).unwrap_or_default())
}

fn yes() -> bool {
    true
}

/// What `files.info` says about a list file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ListInfo {
    pub title: Option<String>,
    pub permalink: Option<String>,
    /// The channels the list is shared in: public ones, then private.
    pub channels: Vec<String>,
    pub schema: Vec<ListColumnDef>,
    pub views: Vec<ListView>,
    /// The view id the list opens on; may be empty.
    pub default_view: String,
}

/// One column of the schema.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ListColumnDef {
    pub id: String,
    pub key: String,
    pub name: String,
    /// `text`, `user`, `date`, `select`, ... (`type` on the wire).
    #[serde(rename = "type", deserialize_with = "lenient")]
    pub kind: String,
    pub is_primary_column: bool,
    #[serde(deserialize_with = "lenient")]
    pub options: ListColumnOptions,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ListColumnOptions {
    #[serde(deserialize_with = "lenient")]
    pub choices: Vec<ListChoice>,
    #[serde(deserialize_with = "lenient")]
    pub format: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ListChoice {
    pub value: String,
    pub label: String,
    pub color: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ListView {
    pub id: String,
    pub name: String,
    pub is_all_items_view: bool,
    #[serde(deserialize_with = "lenient")]
    pub columns: Vec<ListViewColumn>,
}

/// A column as one view shows it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct ListViewColumn {
    pub id: String,
    pub key: String,
    #[serde(deserialize_with = "lenient")]
    pub position: String,
    #[serde(default = "yes")]
    pub visible: bool,
}

impl Default for ListViewColumn {
    fn default() -> Self {
        ListViewColumn {
            id: String::new(),
            key: String::new(),
            position: String::new(),
            visible: true,
        }
    }
}

/// One row.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ListRecord {
    pub id: String,
    #[serde(deserialize_with = "lenient")]
    pub fields: Vec<ListField>,
}

/// One cell: the column it belongs to and the typed payload for its column type
/// (only the payload of that type is set).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ListField {
    pub column_id: String,
    pub key: String,
    #[serde(deserialize_with = "lenient")]
    pub text: Option<String>,
    /// Rich text blocks, kept as JSON; the provider flattens them.
    #[serde(deserialize_with = "lenient")]
    pub rich_text: Vec<Value>,
    #[serde(deserialize_with = "lenient")]
    pub checkbox: Option<bool>,
    #[serde(deserialize_with = "lenient")]
    pub user: Vec<String>,
    /// `YYYY-MM-DD`.
    #[serde(deserialize_with = "lenient")]
    pub date: Vec<String>,
    /// Option values, not labels.
    #[serde(deserialize_with = "lenient")]
    pub select: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    pub number: Vec<f64>,
    #[serde(deserialize_with = "lenient")]
    pub link: Vec<ListLink>,
    #[serde(deserialize_with = "lenient")]
    pub email: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    pub phone: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    pub rating: Vec<f64>,
    #[serde(deserialize_with = "lenient")]
    pub channel: Vec<String>,
    /// Epoch seconds.
    #[serde(deserialize_with = "lenient")]
    pub timestamp: Vec<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ListLink {
    pub original_url: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct InfoResponse {
    file: InfoFile,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct InfoFile {
    title: Option<String>,
    permalink: Option<String>,
    /// Public channels the list is shared in.
    #[serde(deserialize_with = "lenient")]
    channels: Vec<String>,
    /// Private channels the list is shared in.
    #[serde(deserialize_with = "lenient")]
    groups: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    list_metadata: InfoMetadata,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct InfoMetadata {
    #[serde(deserialize_with = "lenient")]
    schema: Vec<ListColumnDef>,
    #[serde(deserialize_with = "lenient")]
    views: Vec<ListView>,
    #[serde(deserialize_with = "lenient")]
    default_view: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RecordsPage {
    #[serde(deserialize_with = "lenient")]
    records: Vec<ListRecord>,
    response_metadata: crate::ResponseMetadata,
}

impl WebClient {
    /// `files.info` for a list file, with the params the web client sends when it opens one.
    pub async fn list_info(&self, file: &str) -> Result<ListInfo, ApiError> {
        let r: InfoResponse = self
            .call(
                method::FILES_INFO,
                &[
                    ("file", file),
                    ("page", "1"),
                    ("count", "500"),
                    ("truncate", "true"),
                ],
                Priority::Visible,
            )
            .await?;
        Ok(ListInfo {
            title: r.file.title,
            permalink: r.file.permalink,
            channels: r.file.channels.into_iter().chain(r.file.groups).collect(),
            schema: r.file.list_metadata.schema,
            views: r.file.list_metadata.views,
            default_view: r.file.list_metadata.default_view,
        })
    }

    /// The records of a list, following `next_cursor` until it is empty. At most
    /// `max_rows` come back; the flag says more existed.
    pub async fn list_records(
        &self,
        list_id: &str,
        max_rows: usize,
    ) -> Result<(Vec<ListRecord>, bool), ApiError> {
        let mut out: Vec<ListRecord> = Vec::new();
        let mut cursor = String::new();
        let mut more = false;
        for _ in 0..MAX_PAGES {
            more = false;
            let mut params = vec![
                ("list_id", list_id),
                ("include_subtasks", "true"),
                ("archived", "false"),
                ("include_suggested", "false"),
                ("exclude_deprecated_values", "true"),
                ("include_is_subscribed", "true"),
            ];
            if !cursor.is_empty() {
                params.push(("cursor", cursor.as_str()));
            }
            let page: RecordsPage = self
                .call(method::LISTS_RECORDS_LIST, &params, Priority::Visible)
                .await?;
            out.extend(page.records);
            if out.len() > max_rows {
                out.truncate(max_rows);
                return Ok((out, true));
            }
            match page.response_metadata.next_cursor {
                Some(c) if !c.is_empty() => {
                    cursor = c;
                    more = true;
                }
                _ => break,
            }
        }
        // The page cap ended the loop with a cursor left: more rows exist.
        Ok((out, more))
    }
}
