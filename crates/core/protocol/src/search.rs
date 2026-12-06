//! Search (§9.3).

use serde::{Deserialize, Serialize};

use crate::{File, Id, Message, Micros, encode_component};

string_enum!(SearchSort { Relevance = "relevance", Newest = "newest" });

/// Query parameters of `GET /search/messages` and `/search/files`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchQuery {
    pub q: Option<String>,
    pub in_: Vec<Id>,
    pub from: Vec<Id>,
    pub before: Option<Micros>,
    pub after: Option<Micros>,
    /// `file`, `link`, `reaction`, `pin`.
    pub has: Vec<String>,
    /// `thread`, `saved`.
    pub is: Vec<String>,
    pub sort: Option<SearchSort>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
    /// Direct conversations with these users.
    pub with: Vec<Id>,
    /// Messages addressed to these users in a direct conversation.
    pub to: Vec<Id>,
    /// Emoji names (or Unicode) a message carries.
    pub reaction: Vec<String>,
    /// `me` or user ids a message mentions.
    pub mentions: Vec<String>,
    /// File search: `image`, `video`, `audio`, `pdf`, `snippet`, `document`.
    pub file_type: Vec<String>,
}

impl SearchQuery {
    /// Query string without the leading `?`; repeated keys for lists.
    pub fn to_query(&self) -> String {
        let mut p: Vec<String> = Vec::new();
        let mut add = |k: &str, v: &str| p.push(format!("{k}={}", encode_component(v)));
        if let Some(q) = &self.q {
            add("q", q);
        }
        for v in &self.in_ {
            add("in", v);
        }
        for v in &self.from {
            add("from", v);
        }
        if let Some(v) = self.before {
            add("before", &v.to_string());
        }
        if let Some(v) = self.after {
            add("after", &v.to_string());
        }
        for v in &self.has {
            add("has", v);
        }
        for v in &self.is {
            add("is", v);
        }
        for v in &self.with {
            add("with", v);
        }
        for v in &self.to {
            add("to", v);
        }
        for v in &self.reaction {
            add("reaction", v);
        }
        for v in &self.mentions {
            add("mentions", v);
        }
        for v in &self.file_type {
            add("type", v);
        }
        if let Some(v) = &self.sort {
            add("sort", v.as_str());
        }
        if let Some(v) = self.limit {
            add("limit", &v.to_string());
        }
        if let Some(v) = &self.cursor {
            add("cursor", v);
        }
        p.join("&")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageHit {
    pub message: Message,
    #[serde(default)]
    pub snippet: String,
    #[serde(default)]
    pub rank: f64,
    /// False when the caller has not joined the (public) conversation of the hit.
    #[serde(default = "crate::default_true", skip_serializing_if = "is_true")]
    pub joined: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileHit {
    pub file: File,
    pub conversation: Id,
    pub ts: Micros,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<Id>,
    /// False when the caller has not joined the (public) conversation of the hit.
    #[serde(default = "crate::default_true", skip_serializing_if = "is_true")]
    pub joined: bool,
    /// An excerpt with the matched runs between U+0002 and U+0003, as for
    /// messages (§9.3.1); present for a query with text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

fn is_true(b: &bool) -> bool {
    *b
}
