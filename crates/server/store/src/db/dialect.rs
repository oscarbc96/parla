//! Rewrites the SQLite statements of the store into PostgreSQL ones.
//!
//! The rewrite is token based (string literals and quoted identifiers are
//! never touched) and runs once per distinct statement text; the result is
//! cached in a bounded map. Full-text search is not translated here: the
//! search module has its own PostgreSQL statements.
//!
//! Handled: `?`/`?N` to `$N`, `INSERT OR IGNORE` to `ON CONFLICT DO NOTHING`,
//! `INSERT OR REPLACE` to an upsert (conflict targets in [`REPLACE_KEYS`]),
//! `json_extract`/`json_set`/`json_each`, scalar `max`/`min`, `instr`,
//! `LIKE` (SQLite's is case-insensitive, so `ILIKE`), `LIMIT -1`,
//! `COLLATE BINARY` (`COLLATE "C"`: compare by byte, as SQLite does),
//! `CAST(.. AS INTEGER)`, `parla_now()`, `sqlite_master`, and the identifiers
//! that are reserved words in PostgreSQL (`user`, `group`, `left`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

/// Conflict targets of the tables written with `INSERT OR REPLACE`.
const REPLACE_KEYS: &[(&str, &[&str])] = &[
    ("file_thumbs", &["sha256", "width"]),
    ("workflow_versions", &["workflow", "version"]),
    ("workflow_posts", &["conversation", "ts"]),
    ("import_map", &["source", "kind", "source_id"]),
];

const CACHE_MAX: usize = 4096;

static CACHE: Mutex<Option<HashMap<String, Arc<str>>>> = Mutex::new(None);

/// The PostgreSQL text of `sql`, from the cache when seen before. A
/// statement the translator cannot rewrite faithfully is an error, never a
/// silent approximation.
pub(crate) fn translate(sql: &str) -> Result<Arc<str>, String> {
    let mut g = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(s) = map.get(sql) {
        return Ok(s.clone());
    }
    let out: Arc<str> = rewrite(sql)?.into();
    if map.len() >= CACHE_MAX {
        map.clear();
    }
    map.insert(sql.to_owned(), out.clone());
    Ok(out)
}

/// DDL of the temporary working tables some code creates: SQLite column
/// types to PostgreSQL ones (`INTEGER` is 32 bits there).
pub(crate) fn translate_ddl(sql: &str) -> String {
    let t: Vec<Tok> = lex(sql)
        .into_iter()
        .map(|x| match &x {
            Tok::Word(w) if w.eq_ignore_ascii_case("integer") => Tok::Raw("BIGINT".into()),
            Tok::Word(w) if w.eq_ignore_ascii_case("blob") => Tok::Raw("BYTEA".into()),
            Tok::Word(w) if w.eq_ignore_ascii_case("user") || w.eq_ignore_ascii_case("group") => {
                Tok::Raw(format!("\"{}\"", w.to_ascii_lowercase()))
            }
            _ => x,
        })
        .collect();
    text(&t)
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    /// A word: keyword, identifier or number.
    Word(String),
    /// A quoted string or identifier, kept verbatim.
    Quoted(String),
    Space(String),
    Punct(char),
    /// Output text that must not be looked at again.
    Raw(String),
}

fn lex(sql: &str) -> Vec<Tok> {
    let b: Vec<char> = sql.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == '\'' || c == '"' {
            let mut j = i + 1;
            while j < b.len() {
                if b[j] == c {
                    if j + 1 < b.len() && b[j + 1] == c {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            let end = (j + 1).min(b.len());
            out.push(Tok::Quoted(b[i..end].iter().collect()));
            i = end;
        } else if c.is_whitespace() {
            let mut j = i;
            while j < b.len() && b[j].is_whitespace() {
                j += 1;
            }
            out.push(Tok::Space(b[i..j].iter().collect()));
            i = j;
        } else if c.is_alphanumeric() || c == '_' {
            let mut j = i;
            while j < b.len() && (b[j].is_alphanumeric() || b[j] == '_') {
                j += 1;
            }
            out.push(Tok::Word(b[i..j].iter().collect()));
            i = j;
        } else if c == '-' && b.get(i + 1) == Some(&'-') {
            let mut j = i;
            while j < b.len() && b[j] != '\n' {
                j += 1;
            }
            out.push(Tok::Space(" ".into()));
            i = j;
        } else {
            out.push(Tok::Punct(c));
            i += 1;
        }
    }
    out
}

fn text(t: &[Tok]) -> String {
    let mut s = String::new();
    for x in t {
        match x {
            Tok::Word(w) | Tok::Quoted(w) | Tok::Space(w) | Tok::Raw(w) => s.push_str(w),
            Tok::Punct(c) => s.push(*c),
        }
    }
    s
}

fn is_word(t: &Tok, w: &str) -> bool {
    matches!(t, Tok::Word(x) if x.eq_ignore_ascii_case(w))
}

fn next_word(t: &[Tok], from: usize) -> Option<usize> {
    (from..t.len()).find(|&i| !matches!(t[i], Tok::Space(_)))
}

fn prev_word(t: &[Tok], before: usize) -> Option<usize> {
    (0..before).rev().find(|&i| !matches!(t[i], Tok::Space(_)))
}

/// Index of the `)` that closes the `(` at `open`.
fn close_of(t: &[Tok], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (i, x) in t.iter().enumerate().skip(open) {
        match x {
            Tok::Punct('(') => depth += 1,
            Tok::Punct(')') => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits the tokens between parentheses at top-level commas.
fn split_args(t: &[Tok]) -> Vec<&[Tok]> {
    let mut out = vec![];
    let (mut depth, mut start) = (0, 0);
    for (i, x) in t.iter().enumerate() {
        match x {
            Tok::Punct('(') => depth += 1,
            Tok::Punct(')') => depth -= 1,
            Tok::Punct(',') if depth == 0 => {
                out.push(&t[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&t[start..]);
    out
}

fn trim(t: &[Tok]) -> &[Tok] {
    let mut a = 0;
    let mut b = t.len();
    while a < b && matches!(t[a], Tok::Space(_)) {
        a += 1;
    }
    while b > a && matches!(t[b - 1], Tok::Space(_)) {
        b -= 1;
    }
    &t[a..b]
}

/// `'$.a.b'` to its path segments.
fn json_path(arg: &[Tok]) -> Option<Vec<String>> {
    match trim(arg) {
        [Tok::Quoted(q)] if q.starts_with("'$.") && q.ends_with('\'') => {
            Some(q[3..q.len() - 1].split('.').map(str::to_owned).collect())
        }
        _ => None,
    }
}

fn rewrite(sql: &str) -> Result<String, String> {
    let mut t = lex(sql);
    t = words(t);
    t = calls(t)?;
    t = qualify_upsert(t);
    t = statement_forms(t)?;
    Ok(text(&t))
}

/// Function-call rewrites (arguments are rewritten first, innermost out).
fn calls(t: Vec<Tok>) -> Result<Vec<Tok>, String> {
    let mut out: Vec<Tok> = vec![];
    let mut i = 0;
    while i < t.len() {
        if let Tok::Word(w) = &t[i] {
            let lw = w.to_ascii_lowercase();
            let open = next_word(&t, i + 1).filter(|&o| t[o] == Tok::Punct('('));
            if let Some(open) = open
                && let Some(close) = close_of(&t, open)
            {
                let inner = calls(t[open + 1..close].to_vec())?;
                let args: Vec<&[Tok]> = split_args(&inner);
                let rep = match lw.as_str() {
                    "json_extract" if args.len() == 2 => json_path(args[1]).map(|p| {
                        let x = text(trim(args[0]));
                        if p.len() == 1 {
                            format!("(({x})::jsonb ->> '{}')", p[0])
                        } else {
                            format!("(({x})::jsonb #>> '{{{}}}')", p.join(","))
                        }
                    }),
                    "json_set" if args.len() == 3 => {
                        let Some(p) = json_path(args[1]) else {
                            return Err(format!(
                                "json_set needs a literal '$.a.b' path to be translated: {}",
                                text(trim(args[1]))
                            ));
                        };
                        Some(format!(
                            "(jsonb_set(({})::jsonb, '{{{}}}', {}))::text",
                            text(trim(args[0])),
                            p.join(","),
                            json_value(trim(args[2]))
                        ))
                    }
                    // json(x): the text parsed as JSON.
                    "json" if args.len() == 1 => {
                        Some(format!("(({})::jsonb)", text(trim(args[0]))))
                    }
                    "json_each" if args.len() == 1 => Some(format!(
                        "jsonb_array_elements_text(({})::jsonb) AS json_each(value)",
                        text(trim(args[0]))
                    )),
                    // MAX over a comparison (a boolean in PostgreSQL).
                    "max" | "min"
                        if args.len() == 1
                            && inner
                                .iter()
                                .any(|x| matches!(x, Tok::Punct('=' | '<' | '>')))
                            && !inner.iter().any(|x| matches!(x, Tok::Punct('(')))
                            && !inner.iter().any(|x| is_word(x, "case")) =>
                    {
                        Some(format!("{lw}(({})::int)", text(&inner)))
                    }
                    "max" | "min" if args.len() >= 2 => {
                        let f = if lw == "max" { "GREATEST" } else { "LEAST" };
                        Some(format!("{f}({})", text(&inner)))
                    }
                    "instr" => Some(format!("strpos({})", text(&inner))),
                    "parla_now" if args.iter().all(|a| trim(a).is_empty()) => {
                        Some("(current_setting('parla.now')::bigint)".to_owned())
                    }
                    _ => None,
                };
                match rep {
                    Some(r) => out.push(Tok::Raw(r)),
                    None => {
                        out.extend_from_slice(&t[i..=open]);
                        out.extend(inner);
                        out.push(Tok::Punct(')'));
                    }
                }
                i = close + 1;
                continue;
            }
        }
        out.push(t[i].clone());
        i += 1;
    }
    Ok(out)
}

/// The JSON value `json_set` stores for its third argument. SQLite stores a
/// number for a number and a string for text, and the translator cannot see
/// what a placeholder will carry, so the form decides: `json(x)` is parsed
/// JSON, a numeric literal or a `CAST(.. AS INTEGER)` is a number, anything
/// else is text.
fn json_value(arg: &[Tok]) -> String {
    let x = text(arg);
    if let [Tok::Word(w)] = arg
        && w.chars().all(|c| c.is_ascii_digit())
    {
        return format!("to_jsonb(({x})::bigint)");
    }
    if let [Tok::Raw(r)] = arg
        && r.starts_with("((")
        && r.ends_with(")::jsonb)")
    {
        return r.clone();
    }
    let casts_int = arg.first().is_some_and(|t| is_word(t, "cast"))
        && arg
            .iter()
            .any(|t| matches!(t, Tok::Raw(r) if r == "BIGINT"));
    if casts_int {
        format!("to_jsonb({x})")
    } else {
        format!("to_jsonb(({x})::text)")
    }
}

/// Word-level rewrites and placeholders.
fn words(t: Vec<Tok>) -> Vec<Tok> {
    let mut out: Vec<Tok> = vec![];
    // SQLite numbers a bare `?` one above the largest number given so far.
    let mut top: u64 = 0;
    let mut i = 0;
    while i < t.len() {
        match &t[i] {
            Tok::Punct('?') => {
                let (num, skip) = match t.get(i + 1) {
                    Some(Tok::Word(n)) if n.chars().all(|c| c.is_ascii_digit()) => {
                        top = top.max(n.parse().unwrap_or(0));
                        (n.clone(), 2)
                    }
                    _ => {
                        top += 1;
                        (top.to_string(), 1)
                    }
                };
                let after = next_word(&t, i + skip);
                let nxt = after.map(|a| &t[a]);
                let before = out.iter().rev().find(|x| !matches!(x, Tok::Space(_)));
                let arith = |x: Option<&Tok>| matches!(x, Some(Tok::Punct('+' | '-' | '*' | '/')));
                let is_null = nxt.is_some_and(|n| is_word(n, "is"))
                    && after.and_then(|a| next_word(&t, a + 1)).is_some_and(|k| {
                        is_word(&t[k], "null")
                            || (is_word(&t[k], "not")
                                && next_word(&t, k + 1).is_some_and(|m| is_word(&t[m], "null")))
                    });
                out.push(Tok::Raw(if is_null {
                    format!("CAST(${num} AS TEXT)")
                } else if arith(nxt) || arith(before) {
                    format!("CAST(${num} AS BIGINT)")
                } else {
                    format!("${num}")
                }));
                i += skip;
                continue;
            }
            Tok::Word(w) => {
                let lw = w.to_ascii_lowercase();
                let next = next_word(&t, i + 1).map(|n| &t[n]);
                let after_dot = i > 0 && t[i - 1] == Tok::Punct('.');
                match lw.as_str() {
                    // SQLite's byte order; a PostgreSQL column takes the
                    // database's locale unless told otherwise.
                    "binary" if prev_word(&t, i).is_some_and(|p| is_word(&t[p], "collate")) => {
                        out.push(Tok::Raw("\"C\"".into()));
                    }
                    "user" | "group" if !after_dot || lw == "user" || lw == "group" => {
                        if lw == "group" && next.is_some_and(|n| is_word(n, "by")) {
                            out.push(t[i].clone());
                        } else {
                            out.push(Tok::Raw(format!("\"{lw}\"")));
                        }
                    }
                    "left" if !next.is_some_and(|n| is_word(n, "join") || is_word(n, "outer")) => {
                        out.push(Tok::Raw("\"left\"".into()));
                    }
                    "like" => out.push(Tok::Raw("ILIKE".into())),
                    "char" if next.is_some_and(|n| *n == Tok::Punct('(')) => {
                        out.push(Tok::Raw("chr".into()));
                    }
                    // SQLite's `a IS b` and `a IS NOT b` compare any two values.
                    "is" => {
                        let n1 = next_word(&t, i + 1);
                        let plain = |k: Option<usize>| {
                            k.is_some_and(|k| {
                                ["null", "true", "false", "distinct", "not"]
                                    .iter()
                                    .any(|w| is_word(&t[k], w))
                            })
                        };
                        let n2 = n1
                            .filter(|&k| is_word(&t[k], "not"))
                            .and_then(|k| next_word(&t, k + 1));
                        if n1.is_some_and(|k| is_word(&t[k], "not")) {
                            if plain(n2) {
                                out.push(t[i].clone());
                            } else {
                                out.push(Tok::Raw("IS DISTINCT FROM".into()));
                                i = n1.unwrap_or(i) + 1;
                                continue;
                            }
                        } else if plain(n1) {
                            out.push(t[i].clone());
                        } else {
                            out.push(Tok::Raw("IS NOT DISTINCT FROM".into()));
                        }
                    }
                    "integer" if prev_word(&t, i).is_some_and(|p| is_word(&t[p], "as")) => {
                        out.push(Tok::Raw("BIGINT".into()));
                    }
                    "limit" => {
                        // LIMIT -1 means no limit in SQLite.
                        let n1 = next_word(&t, i + 1);
                        let n2 = n1.and_then(|n| next_word(&t, n + 1));
                        let n3 = n2.and_then(|n| next_word(&t, n + 1));
                        if let (Some(a), Some(b)) = (n1, n2)
                            && t[a] == Tok::Punct('-')
                            && t[b] == Tok::Word("1".into())
                        {
                            out.push(t[i].clone());
                            out.push(Tok::Space(" ".into()));
                            out.push(Tok::Raw("ALL".into()));
                            i = b + 1;
                            let _ = n3;
                            continue;
                        }
                        out.push(t[i].clone());
                    }
                    "sqlite_master" => out.push(Tok::Raw("information_schema.tables".into())),
                    _ => out.push(t[i].clone()),
                }
            }
            x => out.push(x.clone()),
        }
        i += 1;
    }
    let s = text(&out);
    if s.contains("information_schema.tables") {
        let fixed = s.replace(
            "information_schema.tables WHERE type = 'table' AND name",
            "information_schema.tables WHERE table_schema = current_schema() AND table_name",
        );
        return lex(&fixed);
    }
    out
}

fn bare(t: &Tok) -> Option<String> {
    match t {
        Tok::Word(w) => Some(w.to_ascii_lowercase()),
        Tok::Raw(w) | Tok::Quoted(w) => Some(w.trim_matches('"').to_ascii_lowercase()),
        _ => None,
    }
}

/// In `ON CONFLICT .. DO UPDATE SET c = c + 1` PostgreSQL finds `c` ambiguous
/// between the table and `excluded`; qualify the columns that are assigned.
fn qualify_upsert(t: Vec<Tok>) -> Vec<Tok> {
    let words: Vec<usize> = (0..t.len())
        .filter(|&i| !matches!(t[i], Tok::Space(_)))
        .collect();
    let at = |k: usize| words.get(k).map(|&i| &t[i]);
    let Some(set_k) = (0..words.len().saturating_sub(2)).find(|&k| {
        at(k).is_some_and(|x| is_word(x, "do"))
            && at(k + 1).is_some_and(|x| is_word(x, "update"))
            && at(k + 2).is_some_and(|x| is_word(x, "set"))
    }) else {
        return t;
    };
    // The table: INSERT [OR ..] INTO <table>
    let Some(into_k) = (0..words.len()).find(|&k| at(k).is_some_and(|x| is_word(x, "into"))) else {
        return t;
    };
    let Some(table) = at(into_k + 1).and_then(bare) else {
        return t;
    };
    let start = words[set_k + 2] + 1;
    // The assignments end at WHERE / RETURNING at depth 0, or the end.
    let mut depth = 0;
    let mut end = t.len();
    for (i, x) in t.iter().enumerate().skip(start) {
        match x {
            Tok::Punct('(') => depth += 1,
            Tok::Punct(')') => depth -= 1,
            Tok::Word(w)
                if depth == 0
                    && (w.eq_ignore_ascii_case("where") || w.eq_ignore_ascii_case("returning")) =>
            {
                end = i;
                break;
            }
            _ => {}
        }
    }
    // Assigned columns: the word before each top-level `=` that starts a segment.
    let mut cols: Vec<String> = vec![];
    let mut seg_start = true;
    let mut depth = 0;
    for x in &t[start..end] {
        match x {
            Tok::Punct('(') => depth += 1,
            Tok::Punct(')') => depth -= 1,
            Tok::Punct(',') if depth == 0 => seg_start = true,
            Tok::Space(_) => {}
            _ => {
                if seg_start && let Some(c) = bare(x) {
                    cols.push(c);
                }
                seg_start = false;
            }
        }
    }
    let mut out = t[..start].to_vec();
    let mut seg_start = true;
    let mut depth = 0;
    let mut in_rhs = false;
    for (k, x) in t[start..end].iter().enumerate() {
        let prev_dot = k > 0 && t[start + k - 1] == Tok::Punct('.');
        match x {
            Tok::Punct('(') => depth += 1,
            Tok::Punct(')') => depth -= 1,
            Tok::Punct(',') if depth == 0 => {
                seg_start = true;
                in_rhs = false;
            }
            Tok::Punct('=') if depth == 0 && !in_rhs => in_rhs = true,
            Tok::Space(_) => {}
            _ => {
                if in_rhs
                    && !prev_dot
                    && bare(x).is_some_and(|c| cols.contains(&c))
                    && !matches!(x, Tok::Quoted(q) if q.starts_with('\''))
                {
                    out.push(Tok::Raw(format!(
                        "{table}.{}",
                        text(std::slice::from_ref(x))
                    )));
                    seg_start = false;
                    continue;
                }
                seg_start = false;
            }
        }
        let _ = seg_start;
        out.push(x.clone());
    }
    out.extend_from_slice(&t[end..]);
    out
}

/// `INSERT OR IGNORE` and `INSERT OR REPLACE`.
fn statement_forms(t: Vec<Tok>) -> Result<Vec<Tok>, String> {
    let first = next_word(&t, 0);
    let Some(f) = first else { return Ok(t) };
    let is_insert = is_word(&t[f], "insert");
    let or = next_word(&t, f + 1).filter(|&o| is_word(&t[o], "or"));
    let kind = or
        .and_then(|o| next_word(&t, o + 1))
        .and_then(|k| match &t[k] {
            Tok::Word(w) if w.eq_ignore_ascii_case("ignore") => Some((k, true)),
            Tok::Word(w) if w.eq_ignore_ascii_case("replace") => Some((k, false)),
            _ => None,
        });
    let (mut out, ignore) = match (is_insert, kind) {
        (true, Some((k, ig))) => {
            let mut o = t[..f + 1].to_vec();
            o.extend_from_slice(&t[k + 1..]);
            (o, Some(ig))
        }
        _ if is_word(&t[f], "replace") => {
            let mut o = vec![Tok::Word("INSERT".into())];
            o.extend_from_slice(&t[f + 1..]);
            (o, Some(false))
        }
        _ => return Ok(t),
    };
    // The end of the statement: before RETURNING, or before trailing space/`;`.
    let mut end = out.len();
    while end > 0 && matches!(out[end - 1], Tok::Space(_) | Tok::Punct(';')) {
        end -= 1;
    }
    let mut depth = 0;
    let mut ret = None;
    for (i, x) in out.iter().enumerate() {
        match x {
            Tok::Punct('(') => depth += 1,
            Tok::Punct(')') => depth -= 1,
            Tok::Word(w) if depth == 0 && w.eq_ignore_ascii_case("returning") => ret = Some(i),
            _ => {}
        }
    }
    let at = ret.unwrap_or(end);
    let clause = if ignore == Some(true) {
        " ON CONFLICT DO NOTHING ".to_owned()
    } else {
        // INSERT INTO <table> (cols) ...
        let table = next_word(&out, 0)
            .and_then(|a| next_word(&out, a + 1))
            .and_then(|a| next_word(&out, a + 1))
            .and_then(|a| match &out[a] {
                Tok::Word(w) => Some((a, w.clone())),
                _ => None,
            });
        let key = table
            .as_ref()
            .and_then(|(_, w)| REPLACE_KEYS.iter().find(|(n, _)| n == w));
        match (table, key) {
            (Some((a, _)), Some((_, keys))) => {
                let open = next_word(&out, a + 1).filter(|&o| out[o] == Tok::Punct('('));
                let cols: Vec<String> = open
                    .and_then(|o| close_of(&out, o).map(|c| (o, c)))
                    .map(|(o, c)| {
                        split_args(&out[o + 1..c])
                            .iter()
                            .map(|a| text(trim(a)))
                            .collect()
                    })
                    .unwrap_or_default();
                let sets: Vec<String> = cols
                    .iter()
                    .filter(|c| !keys.contains(&c.as_str()))
                    .map(|c| format!("{c} = EXCLUDED.{c}"))
                    .collect();
                if sets.is_empty() {
                    " ON CONFLICT DO NOTHING ".to_owned()
                } else {
                    format!(
                        " ON CONFLICT ({}) DO UPDATE SET {} ",
                        keys.join(", "),
                        sets.join(", ")
                    )
                }
            }
            (table, _) => {
                return Err(format!(
                    "INSERT OR REPLACE into {} has no entry in REPLACE_KEYS",
                    table.map_or_else(|| "?".to_owned(), |(_, w)| w)
                ));
            }
        }
    };
    out.insert(at, Tok::Raw(clause));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::rewrite;

    #[test]
    fn placeholders_and_quoting() {
        assert_eq!(
            rewrite("SELECT a FROM t WHERE user = ?1 AND x = ? GROUP BY user").unwrap(),
            "SELECT a FROM t WHERE \"user\" = $1 AND x = $2 GROUP BY \"user\""
        );
    }

    #[test]
    fn insert_forms() {
        assert_eq!(
            rewrite("INSERT OR IGNORE INTO t (a) VALUES (?1)").unwrap(),
            "INSERT INTO t (a) VALUES ($1) ON CONFLICT DO NOTHING "
        );
        assert!(
            rewrite("INSERT OR REPLACE INTO file_thumbs (sha256, width, mime) VALUES (?1, ?2, ?3)")
                .unwrap()
                .contains("ON CONFLICT (sha256, width) DO UPDATE SET mime = EXCLUDED.mime")
        );
    }

    #[test]
    fn functions() {
        assert_eq!(
            rewrite("SELECT json_extract(json, '$.public_url') FROM c").unwrap(),
            "SELECT ((json)::jsonb ->> 'public_url') FROM c"
        );
        assert!(
            rewrite("SELECT max(a, b), max(a) FROM t")
                .unwrap()
                .starts_with("SELECT GREATEST(a, b), max(a)")
        );
        assert!(
            rewrite("x LIKE ?1 ESCAPE '\\' LIMIT -1 OFFSET ?2")
                .unwrap()
                .contains("ILIKE $1 ESCAPE '\\' LIMIT ALL OFFSET $2")
        );
    }

    #[test]
    fn a_byte_compare_is_the_c_collation() {
        assert_eq!(
            rewrite("SELECT a FROM t ORDER BY user COLLATE BINARY, binary").unwrap(),
            "SELECT a FROM t ORDER BY \"user\" COLLATE \"C\", binary"
        );
    }

    #[test]
    fn a_replace_without_conflict_keys_is_an_error() {
        let e = rewrite("INSERT OR REPLACE INTO unlisted (a, b) VALUES (?1, ?2)").unwrap_err();
        assert!(e.contains("REPLACE_KEYS"), "{e}");
        assert!(e.contains("unlisted"), "{e}");
        assert!(
            rewrite("INSERT OR REPLACE INTO import_map (source, kind, source_id, local_id) VALUES (?1, ?2, ?3, ?4)")
                .unwrap()
                .contains("ON CONFLICT (source, kind, source_id) DO UPDATE SET local_id = EXCLUDED.local_id")
        );
    }

    #[test]
    fn json_set_needs_a_literal_path_and_keeps_numbers_numbers() {
        let e = rewrite("UPDATE o SET j = json_set(j, ?1, ?2)").unwrap_err();
        assert!(e.contains("literal"), "{e}");
        let text = rewrite("UPDATE o SET j = json_set(j, '$.k', ?1)").unwrap();
        assert!(text.contains("to_jsonb(($1)::text)"), "{text}");
        let int = rewrite("UPDATE o SET j = json_set(j, '$.n', CAST(?1 AS INTEGER))").unwrap();
        assert!(int.contains("to_jsonb(CAST($1 AS BIGINT))"), "{int}");
        let lit = rewrite("UPDATE o SET j = json_set(j, '$.n', 7)").unwrap();
        assert!(lit.contains("to_jsonb((7)::bigint)"), "{lit}");
        let parsed = rewrite("UPDATE o SET j = json_set(j, '$.b', json(?1))").unwrap();
        assert!(parsed.contains("'{b}', (($1)::jsonb)"), "{parsed}");
    }

    #[test]
    fn a_bare_placeholder_follows_the_largest_number_so_far() {
        assert_eq!(
            rewrite("SELECT ? , ?3, ?, ?1").unwrap(),
            "SELECT $1 , $3, $4, $1"
        );
    }

    #[test]
    fn the_import_flag_statement_translates_for_both_back_ends() {
        let t = rewrite(
            "UPDATE org SET settings_json = json_set(settings_json, '$.allow_admin_tokens', json(?1))",
        )
        .unwrap();
        assert_eq!(
            t,
            "UPDATE org SET settings_json = (jsonb_set((settings_json)::jsonb, '{allow_admin_tokens}', (($1)::jsonb)))::text"
        );
    }
}
