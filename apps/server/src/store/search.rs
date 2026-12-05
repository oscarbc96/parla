//! Search (protocol 9.3): an FTS5 index kept by triggers in the write
//! transaction (see the initial migration), queried with the user's memberships joined
//! into the statement itself.
//!
//! The user's `q` never reaches FTS as syntax. It is parsed into terms (bare
//! words, "quoted phrases", `-excluded`), each term is emitted as a quoted FTS
//! string with inner quotes doubled, and the match expression is assembled
//! from those only, so column filters, `NEAR`, `AND`, `OR` and `*` typed by
//! the user are plain words.

use crate::store::db::Value;
use crate::store::db::{Connection, params_from_iter};
use parla_protocol::{Conversation, FileHit, MessageHit, Micros, Page, SearchQuery, SearchSort};

use super::Storage;
use super::error::{Result, StoreError};
use super::files::{self, FileRow};
use super::ops::{self, i, u};
use super::sqlite::SqliteStorage;

/// Start and end of a highlighted match in a snippet (U+0002, U+0003). They
/// never occur in indexed text.
pub const MARK_START: char = '\u{2}';
pub const MARK_END: char = '\u{3}';

const MAX_Q_BYTES: usize = 512;
const MAX_TERMS: usize = 32;
const MAX_TERM_CHARS: usize = 128;
const DEFAULT_LIMIT: u32 = 20;
const MAX_LIMIT: u32 = 100;

pub trait SearchStore: Send + Sync {
    fn search_messages(&self, ws: &str, user: &str, q: &SearchQuery) -> Result<Page<MessageHit>>;
    fn search_files(&self, ws: &str, user: &str, q: &SearchQuery) -> Result<Page<FileHit>>;
    /// Channels whose name or topic contain `q` that the user may see: their
    /// own, and public channels.
    fn search_conversations(
        &self,
        ws: &str,
        user: &str,
        q: &str,
        limit: Option<u32>,
    ) -> Result<Vec<Conversation>>;
}

pub fn search_of(s: &dyn Storage) -> Result<&dyn SearchStore> {
    s.as_any()
        .downcast_ref::<SqliteStorage>()
        .map(|x| x as &dyn SearchStore)
        .ok_or_else(|| StoreError::Internal("this storage has no search".into()))
}

fn bad(msg: &str) -> StoreError {
    StoreError::InvalidRequest(msg.to_owned())
}

/// The parsed form of `q`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Parsed {
    /// No text: filters only.
    Empty,
    /// Text that cannot match anything (only exclusions, or no word characters).
    Nothing,
    Expr(String),
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

pub(crate) fn parse_q(q: &str) -> Result<Parsed> {
    if q.len() > MAX_Q_BYTES {
        return Err(bad("q is longer than 512 bytes"));
    }
    if q.trim().is_empty() {
        return Ok(Parsed::Empty);
    }
    struct Term {
        text: String,
        phrase: bool,
        negate: bool,
    }
    let mut terms: Vec<Term> = vec![];
    let chars: Vec<char> = q.chars().collect();
    let mut k = 0;
    while k < chars.len() {
        if chars[k].is_whitespace() {
            k += 1;
            continue;
        }
        let mut negate = false;
        if chars[k] == '-' && chars.get(k + 1).is_some_and(|c| !c.is_whitespace()) {
            negate = true;
            k += 1;
        }
        let (text, phrase) = if chars.get(k) == Some(&'"') {
            k += 1;
            let start = k;
            while k < chars.len() && chars[k] != '"' {
                k += 1;
            }
            let t: String = chars[start..k].iter().collect();
            k += 1; // closing quote, or past the end
            (t, true)
        } else {
            let start = k;
            while k < chars.len() && !chars[k].is_whitespace() {
                k += 1;
            }
            (
                chars[start..k].iter().filter(|c| **c != '"').collect(),
                false,
            )
        };
        if !text.chars().any(char::is_alphanumeric) {
            continue;
        }
        if text.chars().count() > MAX_TERM_CHARS {
            return Err(bad("a search term is longer than 128 characters"));
        }
        terms.push(Term {
            text,
            phrase,
            negate,
        });
        if terms.len() > MAX_TERMS {
            return Err(bad("q has more than 32 terms"));
        }
    }
    let last = terms.len().saturating_sub(1);
    let mut positives = vec![];
    let mut negatives = vec![];
    for (n, t) in terms.iter().enumerate() {
        let mut e = quote(&t.text);
        if t.negate {
            negatives.push(e);
        } else {
            if !t.phrase && n == last {
                e.push('*'); // prefix match on the word being typed
            }
            positives.push(e);
        }
    }
    if positives.is_empty() {
        return Ok(Parsed::Nothing);
    }
    let mut expr = positives.join(" AND ");
    for n in negatives {
        expr.push_str(" NOT ");
        expr.push_str(&n);
    }
    Ok(Parsed::Expr(expr))
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<String> {
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..s.len())
        .step_by(2)
        .map(|k| u8::from_str_radix(&s[k..k + 2], 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

/// Where a page resumes.
#[derive(Debug)]
enum Cursor {
    /// `file` is set for file hits: one message can carry several files.
    Newest {
        ts: u64,
        conv: String,
        file: Option<String>,
    },
    Relevance {
        bits: u64,
        ts: u64,
        conv: String,
        file: Option<String>,
    },
}

fn parse_cursor(c: &str) -> Result<Cursor> {
    let raw = unhex(c).ok_or_else(|| bad("cursor is not valid"))?;
    let p: Vec<&str> = raw.split('|').collect();
    let num = |s: &str| s.parse::<u64>().map_err(|_| bad("cursor is not valid"));
    match p.as_slice() {
        ["n", ts, conv] => Ok(Cursor::Newest {
            ts: num(ts)?,
            conv: (*conv).to_owned(),
            file: None,
        }),
        ["n", ts, conv, file] => Ok(Cursor::Newest {
            ts: num(ts)?,
            conv: (*conv).to_owned(),
            file: Some((*file).to_owned()),
        }),
        ["r", bits, ts, conv] => Ok(Cursor::Relevance {
            bits: num(bits)?,
            ts: num(ts)?,
            conv: (*conv).to_owned(),
            file: None,
        }),
        ["r", bits, ts, conv, file] => Ok(Cursor::Relevance {
            bits: num(bits)?,
            ts: num(ts)?,
            conv: (*conv).to_owned(),
            file: Some((*file).to_owned()),
        }),
        _ => Err(bad("cursor is not valid")),
    }
}

/// Filter clauses over `messages m`, with their values.
struct Filters {
    sql: String,
    vals: Vec<Value>,
}

fn in_list(vals: &mut Vec<Value>, items: &[String]) -> String {
    let marks = vec!["?"; items.len()].join(",");
    vals.extend(items.iter().map(|s| Value::Text(s.clone())));
    format!("({marks})")
}

fn filters(user: &str, q: &SearchQuery, files: bool) -> Result<Filters> {
    let mut f = Filters {
        sql: String::new(),
        vals: vec![],
    };
    if q.in_.len() > 50 || q.from.len() > 50 {
        return Err(bad("too many in or from values"));
    }
    if !q.in_.is_empty() {
        let l = in_list(&mut f.vals, &q.in_);
        f.sql.push_str(&format!(" AND m.conversation IN {l}"));
    }
    if !q.from.is_empty() {
        let l = in_list(&mut f.vals, &q.from);
        f.sql.push_str(&format!(" AND m.author IN {l}"));
    }
    for l in [&q.with, &q.to, &q.mentions, &q.reaction, &q.file_type] {
        if l.len() > 50 {
            return Err(bad("too many with, to, mentions, reaction or type values"));
        }
    }
    if !q.with.is_empty() {
        let l = in_list(&mut f.vals, &q.with);
        f.sql.push_str(&format!(
            " AND c.kind = 'direct' AND EXISTS (SELECT 1 FROM conversation_members x WHERE x.conversation = m.conversation AND x.user IN {l})"
        ));
    }
    if !q.to.is_empty() {
        let l = in_list(&mut f.vals, &q.to);
        f.sql.push_str(&format!(
            " AND c.kind = 'direct' AND EXISTS (SELECT 1 FROM conversation_members x WHERE x.conversation = m.conversation AND x.user IN {l} AND x.user IS NOT m.author)"
        ));
    }
    if !q.mentions.is_empty() {
        let ids: Vec<String> = q
            .mentions
            .iter()
            .map(|m| {
                if m == "me" {
                    user.to_owned()
                } else {
                    m.clone()
                }
            })
            .collect();
        let l = in_list(&mut f.vals, &ids);
        f.sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM message_mentions x WHERE x.conversation = m.conversation AND x.ts = m.ts AND x.user IN {l})"
        ));
    }
    if !q.reaction.is_empty() {
        let names: Vec<String> = q
            .reaction
            .iter()
            .map(|r| {
                let t = r.trim_matches(':');
                if !t.is_empty()
                    && t.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
                {
                    format!(":{t}:")
                } else {
                    r.clone()
                }
            })
            .collect();
        let l = in_list(&mut f.vals, &names);
        f.sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM reactions x WHERE x.conversation = m.conversation AND x.ts = m.ts AND x.emoji IN {l})"
        ));
    }
    if files && !q.file_type.is_empty() {
        let mut kinds: Vec<String> = vec![];
        for t in &q.file_type {
            match t.as_str() {
                "image" | "video" | "audio" | "pdf" | "snippet" => kinds.push(t.clone()),
                "document" => kinds.extend(["document".to_owned(), "text".to_owned()]),
                _ => return Err(bad("type is image, video, audio, pdf, snippet or document")),
            }
        }
        let l = in_list(&mut f.vals, &kinds);
        f.sql.push_str(&format!(" AND f.kind IN {l}"));
    }
    if let Some(b) = q.before {
        f.sql.push_str(" AND m.ts < ?");
        f.vals.push(Value::Integer(i(b)));
    }
    if let Some(a) = q.after {
        f.sql.push_str(" AND m.ts > ?");
        f.vals.push(Value::Integer(i(a)));
    }
    for h in &q.has {
        f.sql.push_str(match h.as_str() {
            "file" => {
                " AND EXISTS (SELECT 1 FROM message_files x JOIN files fx ON fx.id = x.file AND fx.deleted = 0
                   WHERE x.conversation = m.conversation AND x.ts = m.ts)"
            }
            "link" => " AND (m.content_json LIKE '%\"type\":\"link\"%' OR m.text LIKE '%://%')",
            "reaction" => {
                " AND EXISTS (SELECT 1 FROM reactions x WHERE x.conversation = m.conversation AND x.ts = m.ts)"
            }
            "pin" => {
                " AND EXISTS (SELECT 1 FROM pins x WHERE x.conversation = m.conversation AND x.ts = m.ts)"
            }
            _ => return Err(bad("has must be file, link, reaction or pin")),
        });
    }
    for s in &q.is {
        match s.as_str() {
            "thread" => f
                .sql
                .push_str(" AND (m.thread_root IS NOT NULL OR m.reply_count > 0)"),
            "saved" => {
                f.sql.push_str(
                    " AND EXISTS (SELECT 1 FROM saved x WHERE x.user = ? AND x.conversation = m.conversation AND x.ts = m.ts)",
                );
                f.vals.push(Value::Text(user.to_owned()));
            }
            "dm" => f.sql.push_str(" AND c.kind IN ('direct', 'group')"),
            _ => return Err(bad("is must be thread, saved or dm")),
        }
    }
    Ok(f)
}

fn page_limit(q: &SearchQuery) -> usize {
    q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize
}

fn plain_snippet(text: &str) -> String {
    let mut out: String = text
        .chars()
        .filter(|c| *c != MARK_START && *c != MARK_END)
        .take(120)
        .collect();
    if text.chars().count() > 120 {
        out.push('…');
    }
    out
}

/// One raw hit.
struct Raw {
    conv: String,
    ts: u64,
    file: String,
    /// Higher is better; the raw bm25 value is its negation.
    rank: f64,
    snippet: String,
}

struct Found {
    rows: Vec<Raw>,
    more: bool,
    relevance: bool,
    /// The query had text: snippets are excerpts with marked matches.
    text: bool,
}

/// Runs the search for messages (`files = false`) or file names.
fn run(conn: &Connection, ws: &str, user: &str, q: &SearchQuery, files: bool) -> Result<Found> {
    let role = ops::require_ws_member(conn, ws, user)?;
    // Public conversations the caller has not joined are searched too; guests
    // and bots stay within their memberships.
    let public = role != "guest" && !super::automation::is_bot(conn, user)?;
    let parsed = parse_q(q.q.as_deref().unwrap_or(""))?;
    let cursor = q.cursor.as_deref().map(parse_cursor).transpose()?;
    let limit = page_limit(q);
    let f = filters(user, q, files)?;
    let by_relevance = matches!(parsed, Parsed::Expr(_))
        && q.sort.clone().unwrap_or(SearchSort::Relevance) == SearchSort::Relevance;
    if matches!(
        (&cursor, by_relevance),
        (Some(Cursor::Newest { .. }), true) | (Some(Cursor::Relevance { .. }), false)
    ) {
        return Err(bad("cursor does not match the sort order"));
    }
    if parsed == Parsed::Nothing {
        return Ok(Found {
            rows: vec![],
            more: false,
            relevance: by_relevance,
            text: false,
        });
    }

    // A message document belongs to its message. A file has one document
    // (name, title, transcript and the text read out of it) however many
    // messages carry it: the messages are found through `message_files`, so a
    // hit is visible exactly where the file is.
    let carriers = if files {
        "JOIN message_files mf ON mf.file = d.file
                  JOIN messages m ON m.conversation = mf.conversation AND m.ts = mf.ts"
    } else {
        "JOIN messages m ON m.conversation = d.conversation AND m.ts = d.ts"
    };
    let mut cols = String::from("m.conversation, m.ts, ");
    cols.push_str(if files { "d.file, " } else { "'', " });
    let mut from = String::new();
    let mut wh = String::from(" WHERE m.deleted = 0 AND c.workspace = ?");
    // Values in the order their `?` appear: the member join, then WHERE.
    let mut vals: Vec<Value> = vec![Value::Text(user.to_owned()), Value::Text(ws.to_owned())];
    if let Parsed::Expr(expr) = &parsed {
        if conn.is_postgres() {
            // tsvector + GIN: the query is bound once, in a one-row join that comes first.
            cols.push_str(&format!(
                "CAST(-ts_rank_cd(search_fts.tsv, qq.q, 2) AS FLOAT8), ts_headline('simple', search_fts.body, qq.q, {})",
                super::fts::HEADLINE_OPTS
            ));
            from.push_str(&format!(
                " FROM search_fts JOIN (SELECT to_tsquery('simple', ?) AS q) qq ON TRUE
                  JOIN search_docs d ON d.id = search_fts.rowid
                  {carriers}
                  JOIN conversations c ON c.id = m.conversation
                  LEFT JOIN conversation_members cm ON cm.conversation = m.conversation AND cm.user = ?"
            ));
            wh.push_str(" AND search_fts.tsv @@ qq.q AND d.kind = ?");
            vals.insert(0, Value::Text(super::fts::tsquery(expr)));
        } else {
            cols.push_str("bm25(search_fts), snippet(search_fts, 0, char(2), char(3), '…', 14)");
            from.push_str(&format!(
                " FROM search_fts JOIN search_docs d ON d.id = search_fts.rowid
                  {carriers}
                  JOIN conversations c ON c.id = m.conversation
                  LEFT JOIN conversation_members cm ON cm.conversation = m.conversation AND cm.user = ?"
            ));
            wh.push_str(" AND search_fts MATCH ? AND d.kind = ?");
            vals.push(Value::Text(expr.clone()));
        }
        vals.push(Value::Text(if files { "f" } else { "m" }.to_owned()));
    } else {
        cols.push_str(if files { "0.0, f.name" } else { "0.0, m.text" });
        if files {
            from.push_str(&format!(
                " FROM search_docs d {carriers}
                  JOIN conversations c ON c.id = m.conversation"
            ));
            wh.push_str(" AND d.kind = 'f'");
        } else {
            from.push_str(" FROM messages m JOIN conversations c ON c.id = m.conversation");
            wh.push_str(" AND m.kind IN ('user', 'webhook')");
        }
        from.push_str(
            " LEFT JOIN conversation_members cm ON cm.conversation = m.conversation AND cm.user = ?",
        );
    }
    if files {
        from.push_str(" JOIN files f ON f.id = d.file AND f.deleted = 0");
    }
    wh.push_str(if public {
        " AND (cm.user IS NOT NULL OR c.kind = 'channel')"
    } else {
        " AND cm.user IS NOT NULL"
    });
    wh.push_str(&f.sql);
    vals.extend(f.vals);

    let sql = if by_relevance {
        // Keyset on the rank needs it as a plain column: materialise the hits.
        let mut outer = String::new();
        if let Some(Cursor::Relevance {
            bits,
            ts,
            conv,
            file,
        }) = &cursor
        {
            let r = f64::from_bits(*bits);
            outer.push_str(" WHERE r > ? OR (r = ? AND (ts < ? OR (ts = ? AND (conv > ?");
            vals.push(Value::Real(r));
            vals.push(Value::Real(r));
            vals.push(Value::Integer(i(*ts)));
            vals.push(Value::Integer(i(*ts)));
            vals.push(Value::Text(conv.clone()));
            if let (true, Some(file)) = (files, file) {
                // Several files of one message share the other three keys.
                outer.push_str(" OR (conv = ? AND file > ?)");
                vals.push(Value::Text(conv.clone()));
                vals.push(Value::Text(file.clone()));
            }
            outer.push_str("))))");
        }
        format!(
            "WITH hits(conv, ts, file, r, sn) AS MATERIALIZED (SELECT {cols}{from}{wh})
             SELECT conv, ts, file, r, sn FROM hits{outer} ORDER BY r ASC, ts DESC, conv ASC, file ASC LIMIT {}",
            limit + 1
        )
    } else {
        if let Some(Cursor::Newest { ts, conv, file }) = &cursor {
            wh.push_str(" AND (m.ts < ? OR (m.ts = ? AND (m.conversation > ?");
            vals.push(Value::Integer(i(*ts)));
            vals.push(Value::Integer(i(*ts)));
            vals.push(Value::Text(conv.clone()));
            if let (true, Some(file)) = (files, file) {
                wh.push_str(" OR (m.conversation = ? AND d.file > ?)");
                vals.push(Value::Text(conv.clone()));
                vals.push(Value::Text(file.clone()));
            }
            wh.push_str(")))");
        }
        format!(
            "SELECT {cols}{from}{wh} ORDER BY m.ts DESC, m.conversation ASC{} LIMIT {}",
            if files { ", d.file ASC" } else { "" },
            limit + 1
        )
    };
    let has_text = matches!(parsed, Parsed::Expr(_));
    let mut st = conn.prepare(&sql)?;
    let mut rows: Vec<Raw> = st
        .query_map(params_from_iter(vals), |r| {
            Ok(Raw {
                conv: r.get(0)?,
                ts: u(r.get(1)?),
                file: r.get(2)?,
                rank: r.get(3)?,
                snippet: r.get(4)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?;
    let more = rows.len() > limit;
    rows.truncate(limit);
    for r in &mut rows {
        if has_text {
            r.rank = -r.rank;
        } else {
            r.snippet = plain_snippet(&r.snippet);
        }
    }
    Ok(Found {
        rows,
        more,
        relevance: by_relevance,
        text: has_text,
    })
}

fn next_cursor(f: &Found) -> Option<String> {
    if !f.more {
        return None;
    }
    let l = f.rows.last()?;
    // File hits carry the file as well: one message can carry several.
    let file = if l.file.is_empty() {
        String::new()
    } else {
        format!("|{}", l.file)
    };
    Some(if f.relevance {
        hex(&format!(
            "r|{}|{}|{}{file}",
            (-l.rank).to_bits(),
            l.ts,
            l.conv
        ))
    } else {
        hex(&format!("n|{}|{}{}", l.ts, l.conv, file))
    })
}

impl SearchStore for SqliteStorage {
    fn search_messages(&self, ws: &str, user: &str, q: &SearchQuery) -> Result<Page<MessageHit>> {
        self.read(|c| {
            let found = run(c, ws, user, q, false)?;
            let next = next_cursor(&found);
            let mut items = vec![];
            for r in found.rows {
                if let Some(message) = ops::load_message(c, user, &r.conv, r.ts)? {
                    items.push(MessageHit {
                        message,
                        snippet: r.snippet,
                        rank: r.rank,
                        joined: ops::is_conv_member(c, &r.conv, user)?,
                    });
                }
            }
            Ok(Page {
                items,
                next_cursor: next,
            })
        })
    }

    fn search_files(&self, ws: &str, user: &str, q: &SearchQuery) -> Result<Page<FileHit>> {
        self.read(|c| {
            let found = run(c, ws, user, q, true)?;
            let next = next_cursor(&found);
            let cfg = files::config(c)?;
            let with_text = found.text;
            let mut items = vec![];
            for r in found.rows {
                let Some(row): Option<FileRow> = files::find(c, &r.file)? else {
                    continue;
                };
                let author: Option<String> = c
                    .query_row(
                        "SELECT author FROM messages WHERE conversation = ?1 AND ts = ?2",
                        crate::store::db::params![r.conv, i(r.ts)],
                        |x| x.get(0),
                    )
                    .ok()
                    .flatten();
                let mut file = vec![files::wire(&cfg, &row)];
                super::clips::decorate(c, &cfg, &mut file)?;
                items.push(FileHit {
                    file: file.remove(0),
                    joined: ops::is_conv_member(c, &r.conv, user)?,
                    conversation: r.conv,
                    ts: r.ts as Micros,
                    author,
                    snippet: with_text.then_some(r.snippet),
                });
            }
            Ok(Page {
                items,
                next_cursor: next,
            })
        })
    }

    fn search_conversations(
        &self,
        ws: &str,
        user: &str,
        q: &str,
        limit: Option<u32>,
    ) -> Result<Vec<Conversation>> {
        if q.len() > MAX_Q_BYTES {
            return Err(bad("q is longer than 512 bytes"));
        }
        let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        self.read(|c| {
            ops::require_ws_member(c, ws, user)?;
            let esc = q
                .trim()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            let pat = format!("%{esc}%");
            // A bot sees only the conversations it is in.
            let bot = super::automation::is_bot(c, user)?;
            let mut st = c.prepare(
                "SELECT c.id FROM conversations c
                 WHERE c.workspace = ?1 AND c.kind IN ('channel', 'private') AND c.name IS NOT NULL
                   AND ((c.kind = 'channel' AND ?5 = 0) OR EXISTS (SELECT 1 FROM conversation_members cm
                         WHERE cm.conversation = c.id AND cm.user = ?2))
                   AND (c.name LIKE ?3 ESCAPE '\\' OR c.topic LIKE ?3 ESCAPE '\\')
                 ORDER BY EXISTS (SELECT 1 FROM conversation_members cm
                         WHERE cm.conversation = c.id AND cm.user = ?2) DESC, lower(c.name)
                 LIMIT ?4",
            )?;
            let ids: Vec<String> = st
                .query_map(crate::store::db::params![ws, user, pat, limit, bot], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            let mut out = vec![];
            for id in ids {
                out.push(ops::conversation(c, ws, user, &id)?);
            }
            Ok(out)
        })
    }
}
