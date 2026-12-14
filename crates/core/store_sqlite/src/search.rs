//! FTS5 query building and snippets.

use std::sync::Arc;

use domain::{Has, SearchQuery, SearchSort};
use rusqlite::types::Value;
use rusqlite::{Connection, Row};
use store::StoreError;

use crate::err::other as db;

struct Term {
    text: String,
    prefix: bool,
    phrase: bool,
    /// A leading `-` (before an alphanumeric or a quote): exclude.
    negated: bool,
}

fn parse(user: &str) -> Vec<Term> {
    let mut out = Vec::new();
    let mut chars = user.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut negated = false;
        if c == '-' {
            let mut ahead = chars.clone();
            ahead.next();
            if ahead
                .peek()
                .is_some_and(|n| n.is_alphanumeric() || *n == '"')
            {
                chars.next();
                negated = true;
            }
        }
        let c = chars.peek().copied().unwrap_or(' ');
        if c == '"' {
            chars.next();
            let mut s = String::new();
            for c in chars.by_ref() {
                if c == '"' {
                    break;
                }
                s.push(c);
            }
            if !s.trim().is_empty() {
                out.push(Term {
                    text: s,
                    prefix: false,
                    phrase: true,
                    negated,
                });
            }
        } else {
            let mut s = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                s.push(c);
                chars.next();
            }
            let prefix = s.ends_with('*');
            if prefix {
                s.pop();
            }
            if !s.is_empty() {
                out.push(Term {
                    text: s,
                    prefix,
                    phrase: false,
                    negated,
                });
            }
        }
    }
    out
}

fn quoted(t: &Term) -> String {
    let q = t.text.replace('"', "\"\"");
    if t.prefix {
        format!("\"{q}\"*")
    } else {
        format!("\"{q}\"")
    }
}

/// The positive terms ANDed and the negated terms ORed, each a safe FTS5
/// query; either is `None` when the input has none.
fn fts_parts(user: &str) -> (Option<String>, Option<String>) {
    let terms = parse(user);
    let join = |neg: bool, sep: &str| {
        let parts: Vec<String> = terms
            .iter()
            .filter(|t| t.negated == neg)
            .map(quoted)
            .collect();
        (!parts.is_empty()).then(|| parts.join(sep))
    };
    (join(false, " "), join(true, " OR "))
}

/// Turns user input into a safe FTS5 query: every term is a quoted string
/// (`"` doubled), a trailing `*` keeps prefix search, a quoted phrase stays
/// one phrase, a `-` term is appended with `NOT`. `None` when there is no
/// positive term to search for.
pub fn fts_query(user: &str) -> Option<String> {
    let (pos, neg) = fts_parts(user);
    let pos = pos?;
    Some(match neg {
        Some(n) => format!("{pos} NOT ({n})"),
        None => pos,
    })
}

/// Lowercased, accent-folded alphanumeric runs of `s`: the same split the FTS index
/// (unicode61) makes, so `well-known` is `well` + `known`.
fn tokens(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| domain::fold_diacritics(t).to_lowercase())
}

/// A token a snippet looks for; `prefix` matches any token starting with it.
pub(crate) struct Target {
    text: String,
    prefix: bool,
}

/// The first token of every query term. A trailing `*` applies to a term's
/// last token, so it only makes a prefix target of a one-token term.
pub(crate) fn targets(user: &str) -> Vec<Target> {
    parse(user)
        .into_iter()
        .filter(|t| !t.negated)
        .filter_map(|t| {
            let mut toks = tokens(&t.text);
            let text = toks.next()?;
            let prefix = t.prefix && !t.phrase && toks.next().is_none();
            Some(Target { text, prefix })
        })
        .collect()
}

/// The 12 words of `plain` around the first word with a token matching a
/// target; the first 12 when none does.
pub(crate) fn snippet(plain: &str, targets: &[Target]) -> String {
    const WORDS: usize = 12;
    let words: Vec<&str> = plain.split_whitespace().collect();
    let at = words
        .iter()
        .position(|w| {
            tokens(w).any(|n| {
                targets
                    .iter()
                    .any(|t| n == t.text || (t.prefix && n.starts_with(t.text.as_str())))
            })
        })
        .unwrap_or(0);
    let start = at.saturating_sub(WORDS / 2);
    words[start..(start + WORDS).min(words.len())].join(" ")
}

/// Column of the rank in a [`filtered_sql`] row, after the message columns.
const RANK_COL: usize = 16;
/// Column of `plain` in the message columns.
const PLAIN_COL: usize = 6;

/// The filtered search statement and its arguments. Every row is the message
/// columns of `store_impl` followed by the `bm25` rank (0 without text), so a
/// hit and its message come from one read. Without text the newest messages
/// come first (the oldest for [`SearchSort::Oldest`]), read in `messages_ts`
/// order; with text a time sort orders by time, else by rank. Shared with
/// the query-plan test.
pub(crate) fn filtered_sql(q: &SearchQuery, limit: usize) -> (String, Vec<Value>) {
    let fts = fts_query(&q.text);
    let (positive, negatives) = fts_parts(&q.text);
    let mut args: Vec<Value> = Vec::new();
    let mut wh: Vec<String> = Vec::new();
    let push = |args: &mut Vec<Value>, v: Value| {
        args.push(v);
        format!("?{}", args.len())
    };
    if let Some(f) = &fts {
        let p = push(&mut args, Value::Text(f.clone()));
        wh.push(format!("messages_fts MATCH {p}"));
    } else if let Some(n) = negatives.filter(|_| positive.is_none()) {
        // Only exclusions: no MATCH to drive the scan, so leave out the
        // messages the index finds for the negated terms.
        let p = push(&mut args, Value::Text(n));
        wh.push(format!(
            "NOT EXISTS (SELECT 1 FROM messages_fts_map nf \
             WHERE nf.conversation_id = m.conversation_id AND nf.ts = m.ts \
             AND nf.rowid IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH {p}))"
        ));
    }
    if q.is_thread {
        wh.push("(m.thread_ts IS NOT NULL OR m.reply_count > 0)".into());
    }
    let excluded: Vec<&domain::UserId> = q.exclude_authors.iter().collect();
    if !excluded.is_empty() {
        let ps: Vec<String> = excluded
            .iter()
            .map(|a| push(&mut args, Value::Text(a.0.to_string())))
            .collect();
        wh.push(format!(
            "(m.author IS NULL OR m.author NOT IN ({}))",
            ps.join(",")
        ));
    }
    if !q.conversations.is_empty() {
        let ps: Vec<String> = q
            .conversations
            .iter()
            .map(|c| push(&mut args, Value::Text(c.0.to_string())))
            .collect();
        wh.push(format!("m.conversation_id IN ({})", ps.join(",")));
    }
    if !q.authors.is_empty() {
        let ps: Vec<String> = q
            .authors
            .iter()
            .map(|a| push(&mut args, Value::Text(a.0.to_string())))
            .collect();
        wh.push(format!("m.author IN ({})", ps.join(",")));
    }
    if let Some(d) = q.before {
        let p = push(
            &mut args,
            Value::Integer(store::day_start_secs(d).saturating_mul(1_000_000)),
        );
        wh.push(format!("m.ts_key < {p}"));
    }
    if let Some(d) = q.after {
        let next = store::day_start_secs(d).saturating_add(86_400);
        let p = push(&mut args, Value::Integer(next.saturating_mul(1_000_000)));
        wh.push(format!("m.ts_key >= {p}"));
    }
    for h in &q.has {
        match h {
            Has::File => wh.push("(m.files IS NOT NULL AND length(m.files) > 0)".into()),
            Has::Reaction => {
                wh.push("(m.reactions IS NOT NULL AND length(m.reactions) > 0)".into());
            }
            // Not stored locally.
            Has::Link | Has::Pin => {}
        }
    }
    let lim = push(
        &mut args,
        Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX)),
    );
    let cond = if wh.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", wh.join(" AND "))
    };
    let cols = crate::store_impl::msg_cols("m");
    // Oldest first reads the same index backwards: still no sort.
    let dir = if q.sort == SearchSort::Oldest {
        "ASC"
    } else {
        "DESC"
    };
    let sql = if fts.is_some() {
        let order = match q.sort {
            SearchSort::Relevant => "r, m.ts_key DESC",
            SearchSort::Newest => "m.ts_key DESC, r",
            SearchSort::Oldest => "m.ts_key ASC, r",
        };
        format!(
            "SELECT {cols}, bm25(messages_fts) AS r \
             FROM messages_fts \
             JOIN messages_fts_map f ON f.rowid = messages_fts.rowid \
             JOIN messages m ON m.conversation_id = f.conversation_id AND m.ts = f.ts \
             {cond} ORDER BY {order} LIMIT {lim}"
        )
    } else {
        format!(
            "SELECT {cols}, 0.0 AS r FROM messages m \
             {cond} ORDER BY m.ts_key {dir}, m.ts {dir} LIMIT {lim}"
        )
    };
    (sql, args)
}

/// Runs the filtered search; `map` builds each result from its row (the
/// message columns), its snippet and its rank (`-bm25`, higher is better).
pub(crate) fn search_filtered<T>(
    c: &Connection,
    q: &SearchQuery,
    limit: usize,
    mut map: impl FnMut(&Row, Arc<str>, f64) -> Result<T, StoreError>,
) -> Result<Vec<T>, StoreError> {
    let (sql, args) = filtered_sql(q, limit);
    let mut st = c.prepare(&sql).map_err(db)?;
    let mut rows = st.query(rusqlite::params_from_iter(args)).map_err(db)?;
    let targets = targets(&q.text);
    let mut out = Vec::new();
    while let Some(r) = rows.next().map_err(db)? {
        let plain = r.get_ref(PLAIN_COL).map_err(db)?;
        let snippet = Arc::from(snippet(plain.as_str().map_err(db)?, &targets));
        let rank = -r.get::<_, f64>(RANK_COL).map_err(db)?;
        out.push(map(r, snippet, rank)?);
    }
    Ok(out)
}
