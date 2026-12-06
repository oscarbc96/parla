//! CSV import and export of lists.
//!
//! Export writes the rows the reader may see, one chunk at a time, with every
//! cell that starts like a formula defused by a leading `'`. Import reads an
//! uploaded CSV file: the first row names the columns, their kinds are
//! guessed conservatively or given by the caller, and the whole file becomes
//! a list in one write or nothing does. Import strips the defusing `'`, so an
//! export imports back unchanged. Large files are imported by a job.

use super::*;

/// Largest CSV file an import reads.
pub const MAX_BYTES: u64 = 5 << 20;
/// A file up to this size is imported while the request waits; a larger one
/// is queued as a job.
pub const SYNC_BYTES: u64 = 64 << 10;
/// The job that imports a large CSV file.
pub const KIND_LIST_IMPORT: &str = "list_import";
/// Rows of an export written in one chunk.
pub const CHUNK: i64 = 200;

fn import_key(id: &str) -> String {
    format!("list_import:{id}")
}

// ------------------------------------------------------------ text

/// The characters that make a spreadsheet read a cell as a formula.
fn formula_start(c: char) -> bool {
    matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r')
}

/// Defuses a cell: one that starts like a formula gets a leading `'`.
pub fn defuse(s: &str) -> String {
    if s.chars().next().is_some_and(formula_start) {
        format!("'{s}")
    } else {
        s.to_owned()
    }
}

/// Undoes [`defuse`] on a cell of an imported file.
fn restore(s: &str) -> &str {
    match s.strip_prefix('\'') {
        Some(rest) if rest.chars().next().is_some_and(formula_start) => rest,
        _ => s,
    }
}

/// One field of a CSV record, quoted when it needs to be.
pub fn field(s: &str) -> String {
    let s = defuse(s);
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// Reads RFC 4180 text: records of fields split by commas, quoted fields with
/// doubled quotes, `\n`, `\r\n` or `\r` ends of record. Blank lines are
/// skipped. More than `MAX_ROWS + 1` records or `MAX_COLUMNS` fields is too
/// large; broken quoting is a bad request.
pub fn parse(bytes: &[u8]) -> Result<Vec<Vec<String>>> {
    let text = std::str::from_utf8(bytes).map_err(|_| bad("the file is not UTF-8 text"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.contains('\0') {
        return Err(bad("the file is not text"));
    }
    let mut rows: Vec<Vec<String>> = vec![];
    let mut row: Vec<String> = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let mut field_started = false;
    let too_wide = || StoreError::TooLarge(format!("at most {MAX_COLUMNS} columns"));
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    quoted = false;
                    match chars.peek() {
                        None | Some(',' | '\n' | '\r') => {}
                        Some(_) => return Err(bad("text follows a closing quote")),
                    }
                }
            } else {
                cur.push(c);
            }
            continue;
        }
        match c {
            '"' if cur.is_empty() && !field_started => {
                quoted = true;
                field_started = true;
            }
            ',' => {
                row.push(std::mem::take(&mut cur));
                field_started = false;
                if row.len() > MAX_COLUMNS {
                    return Err(too_wide());
                }
            }
            '\n' | '\r' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if row.is_empty() && cur.is_empty() && !field_started {
                    continue;
                }
                row.push(std::mem::take(&mut cur));
                field_started = false;
                if row.len() > MAX_COLUMNS {
                    return Err(too_wide());
                }
                rows.push(std::mem::take(&mut row));
                if rows.len() > MAX_ROWS as usize + 1 {
                    return Err(StoreError::TooLarge(format!("at most {MAX_ROWS} rows")));
                }
            }
            _ => {
                cur.push(c);
                field_started = true;
            }
        }
    }
    if quoted {
        return Err(bad("a quoted field is not closed"));
    }
    if !row.is_empty() || !cur.is_empty() || field_started {
        row.push(cur);
        if row.len() > MAX_COLUMNS {
            return Err(too_wide());
        }
        rows.push(row);
        if rows.len() > MAX_ROWS as usize + 1 {
            return Err(StoreError::TooLarge(format!("at most {MAX_ROWS} rows")));
        }
    }
    if rows.is_empty() {
        return Err(bad("the file is empty"));
    }
    Ok(rows)
}

// ------------------------------------------------------------ kinds

fn is_number(s: &str) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = body.split_once('.').unwrap_or((body, "1"));
    !int.is_empty()
        && int.bytes().all(|b| b.is_ascii_digit())
        && !frac.is_empty()
        && frac.bytes().all(|b| b.is_ascii_digit())
        // "007" is an identifier, not a number.
        && (int == "0" || !int.starts_with('0'))
        && s.len() <= 15
}

fn as_bool(s: &str) -> Option<bool> {
    match s.to_ascii_lowercase().as_str() {
        "true" | "yes" => Some(true),
        "false" | "no" => Some(false),
        _ => None,
    }
}

fn date_ok(conn: &Connection, s: &str) -> bool {
    check_cell(conn, "", None, &json!({ "type": "date" }), &json!(s)).is_ok()
}

/// The kind of a column from its values, when all of them agree: a number,
/// a date, a yes or no, an address. Anything else is text.
fn infer(conn: &Connection, values: &[&str]) -> &'static str {
    if values.is_empty() {
        return "text";
    }
    if values.iter().all(|v| as_bool(v).is_some()) {
        "checkbox"
    } else if values.iter().all(|v| is_number(v)) {
        "number"
    } else if values.iter().all(|v| date_ok(conn, v)) {
        "date"
    } else if values.iter().all(|v| email_ok(v)) {
        "email"
    } else {
        "text"
    }
}

fn pieces(s: &str) -> Vec<&str> {
    s.split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect()
}

/// The cell a text makes in a column of kind `ty`; `None` when it cannot.
fn cell_of(ty: &str, s: &str) -> Option<Value> {
    Some(match ty {
        "number" => {
            let f: f64 = s.parse().ok().filter(|f: &f64| f.is_finite())?;
            if f.fract() == 0.0 && f.abs() < 9e15 {
                json!(f as i64)
            } else {
                json!(f)
            }
        }
        "checkbox" => json!(as_bool(s)?),
        "rating" => json!(s.parse::<i64>().ok()?),
        "multi_select" | "people" | "file" => json!(pieces(s)),
        _ => json!(s),
    })
}

fn clean_name(raw: &str, n: usize) -> String {
    let name: String = restore(raw.trim())
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    let name = name.trim().to_owned();
    if name.is_empty() {
        format!("Column {n}")
    } else {
        name
    }
}

/// The columns and the cells of each row a table makes.
fn plan(
    conn: &Connection,
    ws: &str,
    user: &str,
    table: &[Vec<String>],
    mapping: Option<&Value>,
) -> Result<(Value, Vec<Value>)> {
    let head = table.first().ok_or_else(|| bad("the file is empty"))?;
    let data = &table[1..];
    if data.len() > MAX_ROWS as usize {
        return Err(StoreError::TooLarge(format!("at most {MAX_ROWS} rows")));
    }
    let n = head.len();
    // The text of each cell, restored, by column.
    let text = |r: &Vec<String>, c: usize| -> String {
        restore(r.get(c).map_or("", String::as_str)).to_owned()
    };
    let mut specs: Vec<Value> = vec![];
    match mapping {
        Some(m) => {
            let arr = m
                .as_array()
                .filter(|a| a.len() == n)
                .ok_or_else(|| bad("columns names one column for each column of the file"))?;
            for (c, spec) in arr.iter().enumerate() {
                let mut s = spec.clone();
                if !s.is_object() {
                    return Err(bad("a column is an object"));
                }
                if s["name"].is_null() {
                    s["name"] = json!(clean_name(&head[c], c + 1));
                }
                let ty = s["type"].as_str().unwrap_or_default().to_owned();
                if is_auto(&ty) {
                    return Err(bad(
                        "a column filled in by the server cannot come from a file",
                    ));
                }
                if matches!(ty.as_str(), "select" | "multi_select") && s["options"].is_null() {
                    let mut opts: Vec<String> = vec![];
                    for r in data {
                        let cell = text(r, c);
                        let vals = if ty == "select" {
                            vec![cell.trim().to_owned()]
                        } else {
                            pieces(&cell).into_iter().map(str::to_owned).collect()
                        };
                        for v in vals {
                            if !v.is_empty() && !opts.contains(&v) {
                                opts.push(v);
                            }
                        }
                    }
                    s["options"] = json!(opts);
                }
                specs.push(s);
            }
        }
        None => {
            for (c, name) in head.iter().enumerate() {
                let vals: Vec<String> = data
                    .iter()
                    .map(|r| text(r, c).trim().to_owned())
                    .filter(|v| !v.is_empty())
                    .collect();
                let refs: Vec<&str> = vals.iter().map(String::as_str).collect();
                specs.push(json!({
                    "name": clean_name(name, c + 1),
                    "type": infer(conn, &refs),
                }));
            }
        }
    }
    let columns = check_columns(&Value::Array(specs))?;
    let cols = columns.as_array().cloned().unwrap_or_default();
    let mut rows = Vec::with_capacity(data.len());
    for (ri, r) in data.iter().enumerate() {
        if r.len() > n {
            return Err(bad(&format!("row {}: more cells than the header", ri + 1)));
        }
        let mut cells = Map::new();
        for (c, col) in cols.iter().enumerate() {
            let ty = col["type"].as_str().unwrap_or_default();
            let mut s = text(r, c);
            if ty != "text" {
                s = s.trim().to_owned();
            }
            if s.is_empty() {
                continue;
            }
            let fits = |why: &str| {
                bad(&format!(
                    "row {}: \"{}\" does not fit {} {ty} column{why}",
                    ri + 1,
                    col["name"].as_str().unwrap_or_default(),
                    if ty.starts_with(['a', 'e', 'i', 'o', 'u']) {
                        "an"
                    } else {
                        "a"
                    },
                ))
            };
            let v = cell_of(ty, &s).ok_or_else(|| fits(""))?;
            check_cell(conn, ws, Some(user), col, &v).map_err(|_| fits(""))?;
            cells.insert(col["id"].as_str().unwrap_or_default().to_owned(), v);
        }
        if Value::Object(cells.clone()).to_string().len() > MAX_ROW_BYTES {
            return Err(bad(&format!("row {}: too large", ri + 1)));
        }
        rows.push(Value::Object(cells));
    }
    Ok((columns, rows))
}

// ------------------------------------------------------------ export

/// The text of a cell for a CSV file.
fn cell_text(ty: &str, v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if matches!(ty, "created" | "updated") {
                let micros = n.as_i64().unwrap_or(0);
                return jiff::Timestamp::from_microsecond(micros)
                    .map(|t| t.to_string())
                    .unwrap_or_default();
            }
            match n.as_f64() {
                Some(f) if f.fract() == 0.0 && f.abs() < 9e15 => (f as i64).to_string(),
                _ => n.to_string(),
            }
        }
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(";"),
        Value::Object(_) => String::new(),
    }
}

/// A file name for a list: letters, digits and `-_.`, never empty.
pub fn file_name(title: &str) -> String {
    let base: String = title
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(60)
        .collect();
    let base = base.trim_matches(['.', '_']);
    format!("{}.csv", if base.is_empty() { "list" } else { base })
}

/// One chunk of the export: the file name, the lines (the header first in the
/// first chunk) and where the next chunk starts.
pub struct Chunk {
    pub name: String,
    pub text: String,
    pub next: Option<i64>,
}

impl SqliteStorage {
    /// `GET /lists/{id}/rows.csv`, `CHUNK` rows from `offset`.
    pub fn export_list_csv(&self, ws: &str, user: &str, id: &str, offset: i64) -> Result<Chunk> {
        self.read(|c| {
            let l = require(c, ws, user, id, Perm::Read)?;
            let cols = l.columns.as_array().cloned().unwrap_or_default();
            let mut text = String::new();
            if offset == 0 {
                let head: Vec<String> = cols
                    .iter()
                    .map(|c| field(c["name"].as_str().unwrap_or_default()))
                    .collect();
                text.push_str(&head.join(","));
                text.push_str("\r\n");
            }
            let mut st = c.prepare_cached(
                "SELECT id FROM list_rows WHERE list = ?1 ORDER BY created, id LIMIT ?2 OFFSET ?3",
            )?;
            let ids: Vec<String> = st
                .query_map(params![id, CHUNK + 1, offset], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            let more = ids.len() as i64 > CHUNK;
            let mut seen = Seen::new(c, ws, user);
            for rid in ids.iter().take(CHUNK as usize) {
                let mut row = row_json(c, rid)?;
                present(&l, &mut seen, &mut row);
                let line: Vec<String> = cols
                    .iter()
                    .map(|col| {
                        let cell = &row["cells"][col["id"].as_str().unwrap_or_default()];
                        field(&cell_text(col["type"].as_str().unwrap_or_default(), cell))
                    })
                    .collect();
                text.push_str(&line.join(","));
                text.push_str("\r\n");
            }
            Ok(Chunk {
                name: file_name(&l.title),
                text,
                next: more.then_some(offset + CHUNK),
            })
        })
    }

    /// The blob of the uploaded file `file`, when `user` may read it and it is
    /// small enough to import: `(sha256, size)`.
    pub fn list_csv_source(&self, ws: &str, user: &str, file: &str) -> Result<(String, u64)> {
        self.read(|c| csv_source(c, ws, user, file))
    }

    /// Makes a list from a parsed CSV file in one write. With `import`, the
    /// record of that import is finished in the same write.
    #[allow(clippy::too_many_arguments)]
    pub fn import_list_csv(
        &self,
        ws: &str,
        user: &str,
        title: &str,
        conv: Option<&str>,
        table: &[Vec<String>],
        mapping: Option<&Value>,
        import: Option<&str>,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let title = check_title(title)?;
            let n: i64 = t
                .conn
                .query_row("SELECT COUNT(*) FROM lists WHERE workspace = ?1", [ws], |r| {
                    r.get(0)
                })?;
            if n >= MAX_LISTS {
                return Err(StoreError::TooLarge(format!("at most {MAX_LISTS} lists")));
            }
            if let Some(c) = conv {
                let row = ops::require_member(t.conn, ws, user, c)?;
                if row.archived {
                    return Err(StoreError::Conflict("the conversation is archived".into()));
                }
            }
            let (cols, rows) = plan(t.conn, ws, user, table, mapping)?;
            let id = new_id("lst_");
            t.conn.execute(
                "INSERT INTO lists (id, workspace, title, conversation, author, created, updated, updated_by, revision, columns_json, views_json, uuid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?5, 1, ?7, '[]', ?8)",
                params![id, ws, title, conv, user, i(t.now), cols.to_string(), new_id("lu_")],
            )?;
            index_list(t.conn, &id, &title)?;
            let ids: Vec<String> = cols
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["id"].as_str().map(str::to_owned))
                .collect();
            debug_assert!(!ids.is_empty());
            for cells in &rows {
                let (j, body) = merge_cells(t.conn, ws, user, &cols, &json!({}), cells)?;
                let rid = new_id("row_");
                t.conn.execute(
                    "INSERT INTO list_rows (id, list, cells_json, body, revision, created, updated, updated_by, created_by)
                     VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5, ?6, ?6)",
                    params![rid, id, j.to_string(), body, i(t.now), user],
                )?;
                index_row(t.conn, &rid, &body)?;
                due_sync(t, ws, &id, &cols, &rid, &j)?;
            }
            t.conn.execute(
                "UPDATE lists SET row_count = ?2 WHERE id = ?1",
                params![id, rows.len() as i64],
            )?;
            if let Some(imp) = import {
                t.conn.execute(
                    "UPDATE list_imports SET state = 'done', list = ?2, row_count = ?3, finished = ?4, error = NULL
                     WHERE id = ?1",
                    params![imp, id, rows.len() as i64, i(t.now)],
                )?;
                jobs::disarm(t.conn, &import_key(imp))?;
            }
            changed(t, ws, &id)?;
            let l = load(t.conn, ws, &id)?;
            summary(t.conn, ws, user, &l)
        })
    }

    /// Queues the import of a large file; the answer is the record of the
    /// import. The title, the conversation and the file are checked now, so a
    /// refusal does not wait for the job.
    #[allow(clippy::too_many_arguments)]
    pub fn queue_list_import(
        &self,
        ws: &str,
        user: &str,
        title: &str,
        conv: Option<&str>,
        file: &str,
        mapping: Option<&Value>,
    ) -> Result<Committed<Value>> {
        self.write(|t| {
            ops::require_ws_member(t.conn, ws, user)?;
            let title = check_title(title)?;
            if let Some(c) = conv {
                let row = ops::require_member(t.conn, ws, user, c)?;
                if row.archived {
                    return Err(StoreError::Conflict("the conversation is archived".into()));
                }
            }
            if let Some(m) = mapping
                && !m.is_array()
            {
                return Err(bad("columns must be a list"));
            }
            csv_source(t.conn, ws, user, file)?;
            let open: i64 = t.conn.query_row(
                "SELECT COUNT(*) FROM list_imports WHERE creator = ?1 AND state IN ('queued', 'running')",
                [user],
                |r| r.get(0),
            )?;
            if open >= MAX_OPEN_IMPORTS {
                return Err(StoreError::TooLarge(format!(
                    "at most {MAX_OPEN_IMPORTS} imports at a time"
                )));
            }
            let id = new_id("li_");
            let spec = json!({ "title": title, "conversation": conv, "file": file, "columns": mapping });
            t.conn.execute(
                "INSERT INTO list_imports (id, workspace, creator, state, spec_json, created)
                 VALUES (?1, ?2, ?3, 'queued', ?4, ?5)",
                params![id, ws, user, spec.to_string(), i(t.now)],
            )?;
            jobs::enqueue(
                t.conn,
                KIND_LIST_IMPORT,
                t.now,
                &json!({ "import": id }),
                Some(&import_key(&id)),
            )?;
            t.arm_job();
            Ok(json!({ "import": id, "state": "queued" }))
        })
    }

    /// `GET /list-imports/{id}`: only for the person who asked.
    pub fn list_import_state(&self, ws: &str, user: &str, id: &str) -> Result<Value> {
        self.read(|c| {
            type Row = (String, Option<String>, i64, Option<String>);
            let row: Option<Row> = c
                .query_row(
                    "SELECT state, list, row_count, error FROM list_imports
                     WHERE id = ?1 AND workspace = ?2 AND creator = ?3",
                    [id, ws, user],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let (state, list, rows, error) =
                row.ok_or_else(|| StoreError::NotFound("import".into()))?;
            let mut v = json!({ "id": id, "state": state });
            if let Some(l) = list {
                v["list"] = json!(l);
                v["rows"] = json!(rows);
            }
            if let Some(e) = error {
                v["error"] = json!(e);
            }
            Ok(v)
        })
    }

    /// The job starts: the import's request, or `None` when it is finished or
    /// gone.
    pub fn list_import_begin(&self, id: &str) -> Result<Committed<Option<Value>>> {
        self.write(|t| {
            let row: Option<(String, String, String, String)> = t
                .conn
                .query_row(
                    "SELECT workspace, creator, state, spec_json FROM list_imports WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((ws, creator, state, spec)) = row else {
                return Ok(None);
            };
            if !matches!(state.as_str(), "queued" | "running") {
                return Ok(None);
            }
            t.conn.execute(
                "UPDATE list_imports SET state = 'running' WHERE id = ?1",
                [id],
            )?;
            let mut v: Value = serde_json::from_str(&spec).unwrap_or(json!({}));
            v["workspace"] = json!(ws);
            v["creator"] = json!(creator);
            Ok(Some(v))
        })
    }

    /// The import cannot be done: the reason stays for the person who asked.
    pub fn list_import_fail(&self, id: &str, why: &str) -> Result<Committed<()>> {
        self.write(|t| {
            let why: String = why.chars().take(500).collect();
            t.conn.execute(
                "UPDATE list_imports SET state = 'failed', error = ?2, finished = ?3
                 WHERE id = ?1 AND state IN ('queued', 'running')",
                params![id, why, i(t.now)],
            )?;
            jobs::disarm(t.conn, &import_key(id))?;
            Ok(())
        })
    }
}

/// Imports a person has waiting at once.
const MAX_OPEN_IMPORTS: i64 = 3;

fn csv_source(conn: &Connection, ws: &str, user: &str, file: &str) -> Result<(String, u64)> {
    let f = super::super::files::visible(conn, ws, user, file)?;
    if f.deleted || !matches!(f.state.as_str(), "uploaded" | "attached") {
        return Err(StoreError::NotFound("file".into()));
    }
    if f.size > MAX_BYTES {
        return Err(StoreError::TooLarge(format!(
            "a file to import is at most {MAX_BYTES} bytes"
        )));
    }
    let sha = f
        .sha256
        .ok_or_else(|| StoreError::NotFound("file".into()))?;
    Ok((sha, f.size))
}

use super::super::jobs;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_handles_quotes_line_ends_and_blank_lines() {
        let t = parse(b"\xef\xbb\xbfa,b\r\n\r\n\"x,\"\"y\"\"\",2\n3,\"l1\nl2\"\r").unwrap();
        assert_eq!(t[0], ["a", "b"]);
        assert_eq!(t[1], ["x,\"y\"", "2"]);
        assert_eq!(t[2], ["3", "l1\nl2"]);
        assert_eq!(t.len(), 3);
    }

    #[test]
    fn parse_refuses_broken_files() {
        assert!(parse(b"").is_err());
        assert!(parse(b"a,b\n\"x").is_err());
        assert!(parse(b"a,\"b\"c\n").is_err());
        assert!(parse(&[0xff, 0xfe]).is_err());
    }

    #[test]
    fn defuse_and_restore_are_inverse_for_formula_starts() {
        for s in ["=1", "+1", "-1", "@a", "\tx", "plain", "", "'quote"] {
            assert_eq!(restore(&defuse(s)), s);
        }
        assert_eq!(defuse("=1"), "'=1");
        assert_eq!(field("a,b"), "\"a,b\"");
    }

    #[test]
    fn numbers_are_conservative() {
        for s in ["1", "-1", "4.5", "0", "0.5"] {
            assert!(is_number(s), "{s}");
        }
        for s in ["007", "1e5", "+1", "1.", ".5", "inf", "1 000", ""] {
            assert!(!is_number(s), "{s}");
        }
    }
}
