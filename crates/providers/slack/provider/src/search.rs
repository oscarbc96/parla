//! Search: query text in the web client's modifier syntax and hit mapping
//! (what is verified is in docs/providers/slack/web-client/search.md).

use std::sync::Arc;

use domain::{
    ConversationId, FileHit, FileKind, FileListQuery, Has, HitSource, Member, MessageHit, Page,
    ProviderError, SearchQuery, UserId,
};
use slack_api::{SearchFile, SearchMessage};

use crate::SlackProvider;
use crate::map::{map_conversation, map_message_parsed, ts_opt};
use crate::provider::OrFail;

/// Match delimiters the server wraps around hits when `highlight` is on.
const HL_START: char = '\u{e000}';
const HL_END: char = '\u{e001}';

/// A name that can follow `in:#` or `from:@` as one token.
fn safe(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Free text made safe: `"` balanced (an unpaired last quote is dropped) and
/// every word containing `:` quoted, so user text can never act as a
/// server-side operator (`-in:`, `is:`, `to:`, malformed dates, ...). Quoted
/// phrases are kept as typed.
fn free_text(text: &str) -> String {
    let quotes = text.matches('"').count();
    let mut text = text.to_string();
    if !quotes.is_multiple_of(2) {
        let at = text.rfind('"').unwrap_or(0);
        text.remove(at);
    }
    let mut out: Vec<String> = Vec::new();
    let mut rest = text.as_str();
    loop {
        rest = rest.trim_start();
        let Some(c) = rest.chars().next() else { break };
        // `"phrase"` or `-"phrase"` (an excluded phrase) stays one token.
        let neg = usize::from(rest.starts_with("-\""));
        if c == '"' || neg == 1 {
            let at = neg + 1;
            let end = rest[at..].find('"').map_or(rest.len(), |i| at + i + 1);
            out.push(rest[..end].to_string());
            rest = &rest[end..];
        } else {
            let end = rest
                .find(|c: char| c.is_whitespace() || c == '"')
                .unwrap_or(rest.len());
            let w = &rest[..end];
            out.push(if w.contains(':') {
                format!("\"{w}\"")
            } else {
                w.to_string()
            });
            rest = &rest[end..];
        }
    }
    out.join(" ")
}

/// The provider's search text for a neutral query. Names that cannot be one
/// token (spaces, quotes) or are unknown use the id form `in:<#C..>` and
/// `from:<@U..>`. Dates are `before:`/`after:` days as the server reads them.
pub fn to_query(
    q: &SearchQuery,
    conv_name: &impl Fn(&ConversationId) -> Option<Arc<str>>,
    user_name: &impl Fn(&UserId) -> Option<Arc<str>>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    let text = free_text(&q.text);
    if !text.is_empty() {
        parts.push(text);
    }
    for c in &q.conversations {
        match conv_name(c) {
            Some(n) if safe(&n) => parts.push(format!("in:#{n}")),
            _ => parts.push(format!("in:<#{}>", c.0)),
        }
    }
    for u in &q.authors {
        match user_name(u) {
            Some(n) if safe(&n) => parts.push(format!("from:@{n}")),
            _ => parts.push(format!("from:<@{}>", u.0)),
        }
    }
    for (key, people) in [("to", &q.to), ("with", &q.with)] {
        for u in people {
            match user_name(u) {
                Some(n) if safe(&n) => parts.push(format!("{key}:@{n}")),
                _ => parts.push(format!("{key}:<@{}>", u.0)),
            }
        }
    }
    if q.is_thread {
        parts.push("is:thread".into());
    }
    if let Some(d) = q.before {
        parts.push(format!("before:{d}"));
    }
    if let Some(d) = q.after {
        parts.push(format!("after:{d}"));
    }
    for h in &q.has {
        parts.push(
            match h {
                Has::File => "has:file",
                Has::Link => "has:link",
                Has::Reaction => "has:reaction",
                Has::Pin => "has:pin",
            }
            .to_string(),
        );
    }
    parts.join(" ")
}

/// Snippet text: highlight delimiters removed, markup flattened.
pub fn snippet(text: &str) -> String {
    slack_markup::plain_text(&strip_hl(text))
}

fn map_hit(hit: SearchMessage, me: Option<&str>) -> MessageHit {
    let SearchMessage { channel, message } = hit;
    // Markers go before mapping so `plain` and `mentions` are clean.
    let mut message = message;
    message.text = strip_hl(&message.text);
    let text = slack_markup::ParsedText::new(&message.text);
    let snippet = Arc::from(text.plain_text());
    let message = map_message_parsed(&channel, message, me, text);
    MessageHit {
        message,
        snippet,
        source: HitSource::Remote,
    }
}

impl SlackProvider {
    pub(crate) async fn do_search_messages(
        &self,
        q: &SearchQuery,
        cursor: Option<Arc<str>>,
        limit: u32,
    ) -> Result<Page<MessageHit>, ProviderError> {
        // Ids only: the provider keeps no name table, and the id form is always valid.
        let query = to_query(q, &|_| None, &|_| None);
        let r = self
            .sh
            .client
            .search_messages(&query, cursor.as_deref(), limit)
            .await
            .or_fail(&self.sh)?;
        let me = Some(self.sh.self_user.as_str());
        let items = r.items.into_iter().map(|hit| map_hit(hit, me)).collect();
        Ok(Page {
            items,
            next: r.next_cursor.map(Arc::from),
        })
    }

    pub(crate) async fn do_search_files(
        &self,
        q: &SearchQuery,
        cursor: Option<Arc<str>>,
        limit: u32,
    ) -> Result<Page<FileHit>, ProviderError> {
        let query = to_query(q, &|_| None, &|_| None);
        let r = self
            .sh
            .client
            .search_files(&query, cursor.as_deref(), limit)
            .await
            .or_fail(&self.sh)?;
        let items = r.items.into_iter().map(map_file_hit).collect();
        Ok(Page {
            items,
            next: r.next_cursor.map(Arc::from),
        })
    }

    pub(crate) async fn do_list_files(
        &self,
        q: &FileListQuery,
        cursor: Option<Arc<str>>,
        limit: u32,
    ) -> Result<Page<FileHit>, ProviderError> {
        let r = self
            .sh
            .client
            .list_files(&files_query(q), cursor.as_deref(), limit)
            .await
            .or_fail(&self.sh)?;
        // The server's type groups overlap (`documents` also matches PDFs and
        // canvases), so a kind filter drops hits of another kind. The page's
        // `next` is kept so paging goes on; a short page is fine.
        let items = r
            .items
            .into_iter()
            .map(map_file_hit)
            .filter(|h| q.kind.is_none_or(|k| h.file.kind == k))
            .collect();
        Ok(Page {
            items,
            next: r.next_cursor.map(Arc::from),
        })
    }

    pub(crate) async fn do_search_people(
        &self,
        text: &str,
        limit: u32,
    ) -> Result<Vec<Member>, ProviderError> {
        let users = self
            .sh
            .client
            .search_people(text, limit)
            .await
            .or_fail(&self.sh)?;
        Ok(users
            .into_iter()
            .map(|u| self.sh.map_found_person(u))
            .collect())
    }

    pub(crate) async fn do_search_conversations(
        &self,
        text: &str,
        limit: u32,
    ) -> Result<Vec<domain::Conversation>, ProviderError> {
        let chans = self
            .sh
            .client
            .search_channels(text, limit)
            .await
            .or_fail(&self.sh)?;
        Ok(chans
            .iter()
            .map(|c| map_conversation(c, None, &|_| None))
            .collect())
    }
}

/// Every type operator the web client's Files browser ORs together; an empty
/// query fails with `no_query`, so the page always sends some.
const ALL_TYPES: [&str; 13] = [
    "images",
    "videos",
    "audio",
    "pdfs",
    "snippets",
    "documents",
    "spreadsheets",
    "presentations",
    "canvases",
    "lists",
    "zips",
    "emails",
    "gdocs",
];

/// The `search.modules.files` query of a Files page request (see
/// docs/providers/slack/web-client/search.md "Files page").
fn files_query(q: &FileListQuery) -> String {
    let types: &[&str] = match q.kind {
        None => &ALL_TYPES,
        Some(FileKind::Image) => &["images"],
        Some(FileKind::Video) => &["videos"],
        Some(FileKind::Audio) => &["audio"],
        Some(FileKind::Pdf) => &["pdfs"],
        Some(FileKind::Snippet) => &["snippets"],
        Some(FileKind::Canvas) => &["canvases"],
        Some(FileKind::List) => &["lists"],
        // Every type: the server groups code files under `snippets` and the
        // groups overlap, so `do_list_files` keeps only what maps to Other.
        Some(FileKind::Other) => &ALL_TYPES,
    };
    let mut out = types
        .iter()
        .map(|t| format!("type:{t}"))
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(u) = &q.author {
        out.push_str(&format!(" creator:<@{}>", u.0));
    }
    out
}

fn map_file_hit(
    SearchFile {
        file,
        channel,
        user,
        ts,
        created,
    }: SearchFile,
) -> FileHit {
    let shared = file.shares.as_ref().and_then(|_| {
        let ch = channel.clone().or_else(|| first_share_channel(&file))?;
        Some((file.share_ts(&ch), ch))
    });
    let conversation = channel.or_else(|| shared.as_ref().map(|(_, c)| c.clone()));
    let ts = ts.or_else(|| shared.and_then(|(t, _)| t));
    FileHit {
        file: crate::files::map_file(&file),
        conversation: conversation.map(|c| ConversationId(Arc::from(c))),
        author: user.map(|u| UserId(Arc::from(u))),
        ts: ts.as_deref().and_then(ts_opt),
        created: created.and_then(|s| jiff::Timestamp::from_second(s).ok()),
    }
}

fn strip_hl(s: &str) -> String {
    s.chars()
        .filter(|c| *c != HL_START && *c != HL_END)
        .collect()
}

fn first_share_channel(f: &slack_api::File) -> Option<String> {
    f.shares
        .as_ref()?
        .as_object()?
        .values()
        .filter_map(|scope| scope.as_object()?.keys().next().cloned())
        .next()
}

#[cfg(test)]
mod parse_once_tests {
    use super::*;

    /// Perf guard: a search hit needs the snippet, the rich text and the mentions
    /// of one text, and parses that text once for all three.
    #[test]
    fn a_search_hit_parses_its_text_once() {
        let message: slack_api::types::Message = serde_json::from_str(
            r#"{"type":"message","ts":"1700000000.000100","user":"U0000001",
                "text":"rolled \ue000back\ue001 <@U0000002> *now*"}"#,
        )
        .unwrap();
        let before = slack_markup::text_parses();
        let hit = map_hit(
            SearchMessage {
                channel: "C0000001".into(),
                message,
            },
            Some("U0000002"),
        );
        assert_eq!(slack_markup::text_parses() - before, 1);
        assert_eq!(&*hit.snippet, "rolled back @U0000002 now");
        assert_eq!(&*hit.message.plain, "rolled back @U0000002 now");
        assert_eq!(hit.message.mentions.len(), 1);
    }
}
