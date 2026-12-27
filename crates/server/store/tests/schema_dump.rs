//! The schema a fresh database ends up with, on both back ends, as a
//! normalised dump checked against `tests/fixtures/schema/{sqlite,postgres}.txt`.
//!
//! A migration that changes the schema changes the dump: regenerate the
//! fixtures with `PARLA_UPDATE_SCHEMA_FIXTURES=1` and review the diff with
//! the migration. The dump covers every object (tables, columns, constraints,
//! indexes, triggers, functions, sequences, extensions) and every row a
//! migration seeds, so a squash or a rewritten migration that drifts from the
//! chain it replaces fails here.

use test_support as common;

use std::fmt::Write as _;
use std::path::PathBuf;

use server_store::{OpenOptions, SqlStorage};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/schema/{name}.txt"))
}

/// The bookkeeping tables of the runner: their rows record the history, not
/// the schema.
const BOOKKEEPING: [&str; 2] = ["schema_meta", "schema_applied"];

/// Whitespace collapsed (none before `,` or `)` or after `(`), `--`
/// comments dropped.
fn norm(sql: &str) -> String {
    let mut out = String::new();
    for line in sql.lines() {
        let line = match line.find("--") {
            Some(i) => &line[..i],
            None => line,
        };
        out.push_str(line);
        out.push(' ');
    }
    out.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(" ,", ",")
        .replace(" )", ")")
        .replace("( ", "(")
}

fn check(name: &str, got: &str) {
    let path = fixture(name);
    if std::env::var_os("PARLA_UPDATE_SCHEMA_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e} (PARLA_UPDATE_SCHEMA_FIXTURES=1 writes it)",
            path.display()
        )
    });
    if got != want {
        let diff: Vec<String> = {
            let (g, w): (Vec<&str>, Vec<&str>) = (got.lines().collect(), want.lines().collect());
            let mut d = vec![];
            for l in &w {
                if !g.contains(l) {
                    d.push(format!("- {l}"));
                }
            }
            for l in &g {
                if !w.contains(l) {
                    d.push(format!("+ {l}"));
                }
            }
            d
        };
        panic!(
            "the {name} schema differs from {} (PARLA_UPDATE_SCHEMA_FIXTURES=1 rewrites it):\n{}",
            path.display(),
            diff.join("\n")
        );
    }
}

fn sqlite_dump(c: &rusqlite::Connection) -> String {
    let mut out = String::new();
    let v: i64 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    writeln!(out, "user_version {v}").unwrap();
    let mut st = c
        .prepare("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name")
        .unwrap();
    let objs: Vec<(String, String, String, Option<String>)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for (ty, name, tbl, sql) in &objs {
        writeln!(
            out,
            "{ty} {name} on {tbl}: {}",
            norm(sql.as_deref().unwrap_or("-"))
        )
        .unwrap();
    }
    for (ty, name, _, _) in &objs {
        if ty != "table" || BOOKKEEPING.contains(&name.as_str()) {
            continue;
        }
        let mut st = c.prepare(&format!("SELECT * FROM \"{name}\"")).unwrap();
        let n = st.column_count();
        let mut rows: Vec<String> = st
            .query_map([], |r| {
                let mut cells = vec![];
                for i in 0..n {
                    cells.push(match r.get_ref(i)? {
                        rusqlite::types::ValueRef::Null => "NULL".to_owned(),
                        rusqlite::types::ValueRef::Integer(v) => v.to_string(),
                        rusqlite::types::ValueRef::Real(v) => v.to_string(),
                        rusqlite::types::ValueRef::Text(t) => {
                            format!("{:?}", String::from_utf8_lossy(t))
                        }
                        rusqlite::types::ValueRef::Blob(b) => {
                            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
                        }
                    });
                }
                Ok(cells.join(", "))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.sort();
        for r in rows {
            writeln!(out, "row {name}: {r}").unwrap();
        }
    }
    out
}

#[test]
fn sqlite_schema_matches_the_fixture() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    drop(SqlStorage::open(&path, OpenOptions::default()).unwrap());
    let c = rusqlite::Connection::open(&path).unwrap();
    let (version, min): (i64, i64) = c
        .query_row("SELECT version, min_binary FROM schema_meta", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    check("sqlite", &sqlite_dump(&c));
    assert_eq!((version, min), (3, 1), "a fresh database records schema 3");
}

fn pg_lines(c: &mut postgres::Client, label: &str, sql: &str) -> Vec<String> {
    c.query(sql, &[])
        .unwrap()
        .iter()
        .map(|r| {
            let cells: Vec<String> = (0..r.len())
                .map(|i| {
                    norm(
                        &r.get::<_, Option<String>>(i)
                            .unwrap_or_else(|| "NULL".into()),
                    )
                })
                .collect();
            format!("{label} {}", cells.join(" | "))
        })
        .collect()
}

/// Sorted by bytes (`name` columns, or `COLLATE "C"`), so the dump does not
/// depend on the locale of the test database.
fn pg_dump(c: &mut postgres::Client) -> String {
    let mut lines = vec![];
    lines.extend(pg_lines(
        c,
        "extension",
        "SELECT extname::text FROM pg_extension ORDER BY extname",
    ));
    lines.extend(pg_lines(
        c,
        "relation",
        "SELECT relname::text, relkind::text FROM pg_class
         WHERE relnamespace = 'public'::regnamespace ORDER BY relname",
    ));
    // Columns in table order, by rank: a dropped column leaves no gap.
    lines.extend(pg_lines(
        c,
        "column",
        "SELECT c.relname::text,
                (row_number() OVER (PARTITION BY c.oid ORDER BY a.attnum))::text,
                a.attname::text, format_type(a.atttypid, a.atttypmod),
                CASE WHEN a.attnotnull THEN 'not null' ELSE 'null' END,
                pg_get_expr(d.adbin, d.adrelid),
                NULLIF(a.attidentity::text, ''), NULLIF(a.attgenerated::text, ''),
                pg_get_serial_sequence(quote_ident(c.relname), a.attname)
         FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid
         LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
         WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'v', 'm', 'p')
           AND a.attnum > 0 AND NOT a.attisdropped
         ORDER BY c.relname, a.attnum",
    ));
    lines.extend(pg_lines(
        c,
        "constraint",
        "SELECT conrelid::regclass::text, conname::text, contype::text, pg_get_constraintdef(oid)
         FROM pg_constraint WHERE connamespace = 'public'::regnamespace
         ORDER BY conrelid::regclass::text COLLATE \"C\", conname",
    ));
    lines.extend(pg_lines(
        c,
        "index",
        "SELECT tablename::text, indexname::text, indexdef FROM pg_indexes
         WHERE schemaname = 'public' ORDER BY tablename, indexname",
    ));
    lines.extend(pg_lines(
        c,
        "trigger",
        "SELECT tgrelid::regclass::text, tgname::text, pg_get_triggerdef(oid)
         FROM pg_trigger WHERE NOT tgisinternal
         ORDER BY tgrelid::regclass::text COLLATE \"C\", tgname",
    ));
    lines.extend(pg_lines(
        c,
        "function",
        "SELECT proname::text, pg_get_functiondef(oid) FROM pg_proc
         WHERE pronamespace = 'public'::regnamespace ORDER BY proname",
    ));
    lines.extend(pg_lines(
        c,
        "sequence",
        "SELECT sequencename::text, data_type::text, start_value::text, increment_by::text,
                min_value::text, max_value::text, cycle::text
         FROM pg_sequences WHERE schemaname = 'public' ORDER BY sequencename",
    ));
    let tables: Vec<String> = c
        .query(
            "SELECT relname::text FROM pg_class
             WHERE relnamespace = 'public'::regnamespace AND relkind = 'r' ORDER BY relname",
            &[],
        )
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    for t in tables {
        if BOOKKEEPING.contains(&t.as_str()) {
            continue;
        }
        lines.extend(pg_lines(
            c,
            &format!("row {t}:"),
            &format!(
                "SELECT row_to_json(x)::text FROM \"{t}\" x
                 ORDER BY row_to_json(x)::text COLLATE \"C\""
            ),
        ));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

#[test]
fn postgres_schema_matches_the_fixture() {
    let Some(db) = common::pg::TempDb::create() else {
        return;
    };
    drop(SqlStorage::open_pg(&db.cfg, OpenOptions::default()).unwrap());
    let cfg = db.cfg.clone();
    let dump = std::thread::scope(|s| {
        s.spawn(|| {
            let mut c = cfg.connect().unwrap();
            let r = c
                .query_one("SELECT version, min_binary FROM schema_meta", &[])
                .unwrap();
            (pg_dump(&mut c), (r.get::<_, i64>(0), r.get::<_, i64>(1)))
        })
        .join()
        .unwrap()
    });
    check("postgres", &dump.0);
    assert_eq!(dump.1, (3, 1), "a fresh database records schema 3");
}
