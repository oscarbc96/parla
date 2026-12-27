//! Forward-only migrations embedded in the binary (spec section 6).
//!
//! Each file starts with `-- min_binary: N`: the oldest binary level that can
//! still run on the schema after this migration. `schema_meta` records the
//! version and the highest `min_binary` applied; a binary refuses a database
//! whose level is above its own.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use super::error::{Result, StoreError};
use super::types::SchemaInfo;

/// The compatibility level of this binary.
pub const BINARY_LEVEL: u32 = 1;

pub(crate) struct Migration {
    pub version: u32,
    pub min_binary: u32,
    pub sql: &'static str,
}

/// Every migration, by version. A new one is appended after the last.
const FILES: &[(u32, &str)] = &[
    (1, include_str!("migrations/0001_init.sql")),
    (3, include_str!("migrations/0003_action_records.sql")),
];

/// The lower-cased search text of a profile field value: the one folding
/// both back ends use, done in Rust because SQL `lower()` differs.
pub(crate) fn fold(value: &str) -> String {
    value.to_lowercase()
}

fn migrations(files: &[(u32, &'static str)]) -> Vec<Migration> {
    let mut files: Vec<&(u32, &str)> = files.iter().collect();
    files.sort_by_key(|f| f.0);
    files
        .into_iter()
        .map(|(version, sql)| Migration {
            version: *version,
            min_binary: min_binary(sql),
            sql,
        })
        .collect()
}

/// The `-- min_binary: N` level a migration file starts with.
pub(crate) fn min_binary(sql: &str) -> u32 {
    sql.lines()
        .next()
        .and_then(|l| l.strip_prefix("-- min_binary:"))
        .and_then(|v| v.trim().parse().ok())
        .expect("migration starts with `-- min_binary: N`")
}

pub fn latest_version() -> u32 {
    FILES.iter().map(|f| f.0).max().unwrap_or(0)
}

fn read_meta(conn: &Connection) -> Result<Option<SchemaInfo>> {
    if !table_exists(conn, "schema_meta")? {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT version, min_binary FROM schema_meta WHERE id = 1",
            [],
            |r| {
                Ok(SchemaInfo {
                    version: r.get(0)?,
                    min_binary: r.get(1)?,
                })
            },
        )
        .optional()?)
}

fn check_level(info: &SchemaInfo) -> Result<()> {
    if info.min_binary > BINARY_LEVEL {
        return Err(StoreError::SchemaTooNew {
            required: info.min_binary,
            binary: BINARY_LEVEL,
        });
    }
    Ok(())
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
            [name],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// The versions recorded as applied.
fn applied_versions(conn: &Connection) -> Result<Vec<u32>> {
    if !table_exists(conn, "schema_applied")? {
        return Ok(vec![]);
    }
    let mut st = conn.prepare("SELECT version FROM schema_applied")?;
    let rows = st.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// The migrations this binary has that the database has not run, in order.
/// Compared one by one: a database can lack a lower version than its highest.
pub fn pending_versions(conn: &Connection) -> Result<Vec<u32>> {
    let done = applied_versions(conn)?;
    Ok(FILES
        .iter()
        .map(|f| f.0)
        .filter(|v| !done.contains(v))
        .collect())
}

/// Brings the schema up to date (when `migrate`) under an exclusive lock, or
/// verifies it is. Every version is tracked on its own (`schema_applied`), so
/// a database that applied a higher number still applies a missing lower one,
/// in order. Returns the schema state afterwards.
pub(crate) fn run(conn: &mut Connection, migrate: bool) -> Result<SchemaInfo> {
    run_files(conn, migrate, FILES)
}

fn run_files(
    conn: &mut Connection,
    migrate: bool,
    files: &[(u32, &'static str)],
) -> Result<SchemaInfo> {
    let latest = files.iter().map(|f| f.0).max().unwrap_or(0);
    let meta = read_meta(conn)?;
    if let Some(info) = &meta {
        check_level(info)?;
    }
    let done = applied_versions(conn)?;
    let missing = files.iter().any(|f| !done.contains(&f.0));
    if let Some(info) = &meta
        && !missing
    {
        return Ok(*info);
    }
    let current = meta.map(|m| m.version).unwrap_or(0);
    if !migrate {
        return Err(StoreError::NeedsMigration { current, latest });
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    // Another process may have migrated while we waited for the lock.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_meta (
           id INTEGER PRIMARY KEY CHECK (id = 1),
           version INTEGER NOT NULL,
           min_binary INTEGER NOT NULL
         );
         INSERT OR IGNORE INTO schema_meta (id, version, min_binary) VALUES (1, 0, 1);
         CREATE TABLE IF NOT EXISTS schema_applied (
           version INTEGER PRIMARY KEY,
           applied INTEGER NOT NULL
         );",
    )?;
    let mut info = read_meta(&tx)?.expect("schema_meta just created");
    check_level(&info)?;
    let done = applied_versions(&tx)?;
    for m in migrations(files) {
        if done.contains(&m.version) {
            continue;
        }
        tx.execute_batch(m.sql)?;
        tx.execute(
            "INSERT INTO schema_applied (version, applied) VALUES (?1, strftime('%s','now'))",
            [m.version],
        )?;
        info.version = info.version.max(m.version);
        info.min_binary = info.min_binary.max(m.min_binary);
        check_level(&info)?;
        tx.execute(
            "UPDATE schema_meta SET version = ?1, min_binary = ?2 WHERE id = 1",
            (info.version, info.min_binary),
        )?;
    }
    tx.commit()?;
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn applied(c: &Connection) -> Vec<u32> {
        let mut st = c
            .prepare("SELECT version FROM schema_applied ORDER BY version")
            .unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(|v| v.unwrap())
            .collect()
    }

    fn table(c: &Connection, name: &str) -> bool {
        table_exists(c, name).unwrap()
    }

    #[test]
    fn a_fresh_database_records_schema_one() {
        let mut c = Connection::open_in_memory().unwrap();
        let info = run(&mut c, true).unwrap();
        assert_eq!((info.version, info.min_binary), (latest_version(), 1));
        assert_eq!(applied(&c), FILES.iter().map(|f| f.0).collect::<Vec<_>>());
        // A second run finds nothing to do.
        assert_eq!(run(&mut c, false).unwrap().version, latest_version());
    }

    const A: &str = "-- min_binary: 1\nCREATE TABLE a (x INTEGER);";
    const B: &str = "-- min_binary: 1\nCREATE TABLE b (x INTEGER);";
    const C: &str = "-- min_binary: 1\nCREATE TABLE c (x INTEGER);";

    #[test]
    fn a_missing_lower_version_is_applied_after_a_higher_one() {
        // Two branches each added a migration; the database applied 3 first.
        let mut c = Connection::open_in_memory().unwrap();
        run_files(&mut c, true, &[(1, A), (3, C)]).unwrap();
        assert!(!table(&c, "b"));
        let info = run_files(&mut c, true, &[(1, A), (2, B), (3, C)]).unwrap();
        assert!(table(&c, "b"), "the missing migration was applied");
        assert_eq!(applied(&c), [1, 2, 3]);
        assert_eq!(info.version, 3, "the recorded level never goes down");
    }

    #[test]
    fn a_migration_that_needs_a_newer_binary_is_refused() {
        let mut c = Connection::open_in_memory().unwrap();
        let newer = "-- min_binary: 99\nCREATE TABLE n (x INTEGER);";
        assert!(matches!(
            run_files(&mut c, true, &[(1, A), (2, newer)]),
            Err(StoreError::SchemaTooNew { required: 99, .. })
        ));
        assert!(!table(&c, "n"), "rolled back");
    }

    #[test]
    fn without_migrate_a_missing_version_is_reported() {
        let mut c = Connection::open_in_memory().unwrap();
        run_files(&mut c, true, &[(1, A)]).unwrap();
        assert!(matches!(
            run_files(&mut c, false, &[(1, A), (2, B)]),
            Err(StoreError::NeedsMigration {
                current: 1,
                latest: 2
            })
        ));
    }
}
