//! Lists, the lightweight trackers of a workspace (§9.40.5): columns, rows,
//! saved views and the comments on a row.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Id, Micros};

/// A column of a list: `type` is `text`, `number`, `date`, `person`,
/// `select`, `checkbox`, `link`, `multi_select`, `people`, `email`, `phone`,
/// `rating`, `file`, `conversation` or one of the read-only `created`,
/// `created_by`, `updated` and `updated_by`; unknown values are kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ListColumn {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    /// The choices of a `select` or `multi_select` column.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// A `date` column whose date is when the row is due (at most one).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub due: bool,
    /// A `checkbox` column that marks the row done (at most one).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

/// The sort of a saved view; `dir` is `asc` or `desc`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ListViewSort {
    pub column: String,
    pub dir: String,
}

/// One filter of a saved view; `op` is `eq`, `neq`, `contains`, `empty` or
/// `not_empty`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ListViewFilter {
    pub column: String,
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// A saved view of a list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ListView {
    pub id: String,
    pub name: String,
    /// `table` (the default) or `board`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    /// A `board` view: the `select` or `person` column that makes its groups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<ListViewSort>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filter: Vec<ListViewFilter>,
}

/// A list without its rows: the answer of `GET /lists/{id}` and the `list`
/// of the `list_updated` event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrackerList {
    pub id: Id,
    /// The id in permalinks (`/l/{uuid}`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub uuid: String,
    pub title: String,
    /// The conversation the list belongs to, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Id>,
    pub author: Id,
    pub created: Micros,
    pub updated: Micros,
    /// Moves only when the columns change.
    pub revision: u64,
    #[serde(default)]
    pub columns: Vec<ListColumn>,
    #[serde(default)]
    pub views: Vec<ListView>,
    #[serde(default)]
    pub row_count: u32,
    #[serde(default)]
    pub can_edit: bool,
}

/// A row of a list; `cells` maps column ids to values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ListRow {
    pub id: Id,
    pub list: Id,
    #[serde(default)]
    pub cells: serde_json::Map<String, Value>,
    pub revision: u64,
    pub created: Micros,
    pub updated: Micros,
    pub updated_by: Id,
    /// Who made the row (the `created_by` column reads it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<Id>,
    /// Comments on the row.
    #[serde(default)]
    pub comment_count: u32,
    /// Whether the viewer follows the row (in `GET /lists/{id}/rows`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub following: Option<bool>,
}

/// A comment on a row. In a `deleted` event only `id`, `list` and `row` are
/// set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ListRowComment {
    pub id: Id,
    pub list: Id,
    pub row: Id,
    #[serde(default)]
    pub author: Id,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub created: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<Micros>,
    /// The rich content the comment was written with; its `user` inlines are
    /// its mentions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<crate::Content>,
}

/// `POST` and `PATCH /lists/{id}/rows/{row}/comments`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ListRowCommentBody {
    pub text: String,
}

/// `POST /lists/{id}/rows/{row}/comments`: exactly one of `text` and
/// `content`. Only the `user` inlines of a `content` mention people.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NewListRowComment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<crate::Content>,
}

/// What a list activity item says it is about (`GET /activity`).
pub const LIST_ACTIVITY_TYPES: [&str; 4] = [
    "list_assigned",
    "list_due",
    "list_comment_mention",
    "list_row_changed",
];

/// Rows one member follows.
pub const MAX_FOLLOWED_ROWS: usize = 500;
