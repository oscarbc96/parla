//! The PostgreSQL implementation of [`Conn`], on the synchronous `postgres`
//! client. A [`PgConn`] is one open transaction (or a plain connection) plus a
//! bounded cache of prepared statements of the client behind it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::error::Error as StdError;

use postgres::Statement;
use postgres::types::{FromSql, IsNull, ToSql, Type, to_sql_checked};

use super::dialect::translate;
use super::{Conn, Dialect, Result, Row, Value};

const STMT_CACHE_MAX: usize = 512;

/// Prepared statements of one client, keyed by their PostgreSQL text.
#[derive(Default)]
pub(crate) struct StmtCache(HashMap<String, Statement>);

/// What a [`PgConn`] runs on.
pub(crate) enum Handle<'a> {
    Client(&'a mut postgres::Client),
    Tx(postgres::Transaction<'a>),
}

pub(crate) struct PgConn<'a> {
    h: RefCell<Handle<'a>>,
    cache: RefCell<&'a mut StmtCache>,
    now: u64,
    now_set: Cell<bool>,
}

impl<'a> PgConn<'a> {
    pub(crate) fn new(h: Handle<'a>, cache: &'a mut StmtCache, now: u64) -> Self {
        Self {
            h: RefCell::new(h),
            cache: RefCell::new(cache),
            now,
            now_set: Cell::new(false),
        }
    }

    /// The open transaction, to commit it (or `None` for a plain client).
    pub(crate) fn into_tx(self) -> Option<postgres::Transaction<'a>> {
        match self.h.into_inner() {
            Handle::Tx(t) => Some(t),
            Handle::Client(_) => None,
        }
    }

    fn is_tx(&self) -> bool {
        matches!(&*self.h.borrow(), Handle::Tx(_))
    }

    fn prepared(&self, sql: &str) -> Result<(Statement, bool)> {
        let pg = translate(sql)
            .map_err(|m| rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(1), Some(m)))?;
        let uses_now = pg.contains("parla.now");
        if let Some(s) = self.cache.borrow().0.get(&*pg) {
            return Ok((s.clone(), uses_now));
        }
        let st = {
            let mut h = self.h.borrow_mut();
            match &mut *h {
                Handle::Client(c) => c.prepare(&pg),
                Handle::Tx(t) => t.prepare(&pg),
            }
            .map_err(to_sqlite_error)?
        };
        let mut c = self.cache.borrow_mut();
        if c.0.len() >= STMT_CACHE_MAX {
            c.0.clear();
        }
        c.0.insert(pg.to_string(), st.clone());
        Ok((st, uses_now))
    }

    fn set_now(&self) -> Result<()> {
        if self.now_set.get() {
            return Ok(());
        }
        let local = if self.is_tx() { "true" } else { "false" };
        let sql = format!("SELECT set_config('parla.now', '{}', {local})", self.now);
        self.run_batch(&sql)?;
        self.now_set.set(true);
        Ok(())
    }

    /// Runs `f` for an INSERT under a savepoint: SQLite lets a transaction go
    /// on after a failed statement (the code relies on that to retry a name
    /// that is taken), PostgreSQL aborts it unless the failure is rolled back
    /// to a savepoint.
    fn guarded<T>(&self, sql: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let wanted = self.is_tx() && needs_savepoint(sql);
        if !wanted {
            return f();
        }
        self.run_batch("SAVEPOINT parla_stmt")?;
        match f() {
            Ok(v) => {
                self.run_batch("RELEASE SAVEPOINT parla_stmt")?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.run_batch("ROLLBACK TO SAVEPOINT parla_stmt");
                let _ = self.run_batch("RELEASE SAVEPOINT parla_stmt");
                Err(e)
            }
        }
    }

    fn run_batch(&self, sql: &str) -> Result<()> {
        let mut h = self.h.borrow_mut();
        match &mut *h {
            Handle::Client(c) => c.batch_execute(sql),
            Handle::Tx(t) => t.batch_execute(sql),
        }
        .map_err(to_sqlite_error)
    }
}

/// Whether an INSERT runs under a savepoint. The translated text decides:
/// `INSERT OR IGNORE` and `OR REPLACE` become `ON CONFLICT` statements, which
/// do not fail on a duplicate and need none.
pub(crate) fn needs_savepoint(sql: &str) -> bool {
    let head: String = sql
        .trim_start()
        .chars()
        .take(24)
        .collect::<String>()
        .to_ascii_lowercase();
    head.starts_with("insert")
        && !head.starts_with("insert into events")
        && !translate(sql).is_ok_and(|pg| pg.to_ascii_lowercase().contains("on conflict"))
}

impl Conn for PgConn<'_> {
    fn q(&self, sql: &str, p: Vec<Value>, max: usize) -> Result<Vec<Row>> {
        self.guarded(sql, || self.q_inner(sql, p, max))
    }

    fn x(&self, sql: &str, p: Vec<Value>) -> Result<usize> {
        self.guarded(sql, || self.x_inner(sql, p))
    }

    fn batch(&self, sql: &str) -> Result<()> {
        self.run_batch(&super::dialect::translate_ddl(sql))
    }

    fn dialect(&self) -> Dialect {
        Dialect::Postgres
    }
}

impl PgConn<'_> {
    fn q_inner(&self, sql: &str, p: Vec<Value>, max: usize) -> Result<Vec<Row>> {
        let (st, uses_now) = self.prepared(sql)?;
        if uses_now {
            self.set_now()?;
        }
        let params: Vec<Param> = p.into_iter().map(Param).collect();
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|x| x as _).collect();
        let rows = {
            let mut h = self.h.borrow_mut();
            match &mut *h {
                Handle::Client(c) => c.query(&st, &refs),
                Handle::Tx(t) => t.query(&st, &refs),
            }
            .map_err(to_sqlite_error)?
        };
        rows.iter()
            .take(max)
            .map(|r| {
                let mut vals = Vec::with_capacity(r.len());
                for i in 0..r.len() {
                    let c: Cell_ = r.try_get(i).map_err(to_sqlite_error)?;
                    vals.push(c.0);
                }
                Ok(Row { vals })
            })
            .collect()
    }

    fn x_inner(&self, sql: &str, p: Vec<Value>) -> Result<usize> {
        let (st, uses_now) = self.prepared(sql)?;
        if uses_now {
            self.set_now()?;
        }
        let params: Vec<Param> = p.into_iter().map(Param).collect();
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|x| x as _).collect();
        let mut h = self.h.borrow_mut();
        let n = match &mut *h {
            Handle::Client(c) => c.execute(&st, &refs),
            Handle::Tx(t) => t.execute(&st, &refs),
        }
        .map_err(to_sqlite_error)?;
        Ok(n as usize)
    }
}

/// A bound parameter: the value is encoded for the type the server inferred.
#[derive(Debug)]
struct Param(Value);

impl ToSql for Param {
    fn to_sql(
        &self,
        ty: &Type,
        out: &mut bytes::BytesMut,
    ) -> std::result::Result<IsNull, Box<dyn StdError + Sync + Send>> {
        use bytes::BufMut;
        let bad = || -> Box<dyn StdError + Sync + Send> {
            format!("a value cannot be sent as {}", ty.name()).into()
        };
        match &self.0 {
            Value::Null => Ok(IsNull::Yes),
            Value::Integer(i) => match *ty {
                Type::INT8 => {
                    out.put_i64(*i);
                    Ok(IsNull::No)
                }
                Type::INT4 => {
                    out.put_i32(i32::try_from(*i).map_err(|_| bad())?);
                    Ok(IsNull::No)
                }
                Type::INT2 => {
                    out.put_i16(i16::try_from(*i).map_err(|_| bad())?);
                    Ok(IsNull::No)
                }
                Type::BOOL => {
                    out.put_u8(u8::from(*i != 0));
                    Ok(IsNull::No)
                }
                Type::FLOAT8 => {
                    out.put_f64(*i as f64);
                    Ok(IsNull::No)
                }
                Type::TEXT | Type::VARCHAR | Type::UNKNOWN => {
                    out.put_slice(i.to_string().as_bytes());
                    Ok(IsNull::No)
                }
                _ => Err(bad()),
            },
            Value::Real(f) => match *ty {
                Type::FLOAT8 => {
                    out.put_f64(*f);
                    Ok(IsNull::No)
                }
                Type::FLOAT4 => {
                    out.put_f32(*f as f32);
                    Ok(IsNull::No)
                }
                Type::INT8 => {
                    // Only a whole number that fits: never truncate silently.
                    if f.fract() != 0.0 || !(-9.2e18..9.2e18).contains(f) {
                        return Err(bad());
                    }
                    out.put_i64(*f as i64);
                    Ok(IsNull::No)
                }
                _ => Err(bad()),
            },
            Value::Text(s) => match *ty {
                Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => {
                    out.put_slice(s.as_bytes());
                    Ok(IsNull::No)
                }
                Type::JSONB => {
                    out.put_u8(1);
                    out.put_slice(s.as_bytes());
                    Ok(IsNull::No)
                }
                Type::JSON => {
                    out.put_slice(s.as_bytes());
                    Ok(IsNull::No)
                }
                Type::BYTEA => {
                    out.put_slice(s.as_bytes());
                    Ok(IsNull::No)
                }
                Type::INT8 => {
                    out.put_i64(s.parse().map_err(|_| bad())?);
                    Ok(IsNull::No)
                }
                _ => Err(bad()),
            },
            Value::Blob(b) => match *ty {
                Type::BYTEA => {
                    out.put_slice(b);
                    Ok(IsNull::No)
                }
                Type::TEXT | Type::VARCHAR => {
                    out.put_slice(&String::from_utf8_lossy(b).into_owned().into_bytes());
                    Ok(IsNull::No)
                }
                _ => Err(bad()),
            },
        }
    }

    fn accepts(_: &Type) -> bool {
        true
    }

    to_sql_checked!();
}

/// A result cell, decoded by its column type.
#[allow(non_camel_case_types)]
struct Cell_(Value);

impl<'a> FromSql<'a> for Cell_ {
    fn from_sql(
        ty: &Type,
        raw: &'a [u8],
    ) -> std::result::Result<Self, Box<dyn StdError + Sync + Send>> {
        let v = match *ty {
            Type::INT8 => Value::Integer(i64::from_be_bytes(raw.try_into()?)),
            Type::INT4 => Value::Integer(i64::from(i32::from_be_bytes(raw.try_into()?))),
            Type::INT2 => Value::Integer(i64::from(i16::from_be_bytes(raw.try_into()?))),
            Type::OID => Value::Integer(i64::from(u32::from_be_bytes(raw.try_into()?))),
            Type::BOOL => Value::Integer(i64::from(raw.first().copied().unwrap_or(0))),
            Type::FLOAT8 => Value::Real(f64::from_be_bytes(raw.try_into()?)),
            Type::FLOAT4 => Value::Real(f64::from(f32::from_be_bytes(raw.try_into()?))),
            Type::BYTEA => Value::Blob(raw.to_vec()),
            Type::JSONB => {
                Value::Text(std::str::from_utf8(raw.get(1..).unwrap_or(&[]))?.to_owned())
            }
            Type::NUMERIC => numeric(raw)?,
            Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::JSON | Type::UNKNOWN => {
                Value::Text(std::str::from_utf8(raw)?.to_owned())
            }
            _ => return Err(format!("unsupported column type {}", ty.name()).into()),
        };
        Ok(Cell_(v))
    }

    fn from_sql_null(_: &Type) -> std::result::Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Cell_(Value::Null))
    }

    fn accepts(_: &Type) -> bool {
        true
    }
}

/// `NUMERIC` (the type of `SUM` over integers) as an integer when it has no
/// fraction, else a float.
fn numeric(raw: &[u8]) -> std::result::Result<Value, Box<dyn StdError + Sync + Send>> {
    let rd = |i: usize| -> std::result::Result<i16, Box<dyn StdError + Sync + Send>> {
        Ok(i16::from_be_bytes(
            raw.get(i..i + 2).ok_or("short numeric")?.try_into()?,
        ))
    };
    let ndigits = rd(0)? as usize;
    let weight = i32::from(rd(2)?);
    let sign = rd(4)? as u16;
    let dscale = rd(6)?;
    if sign == 0xC000 {
        return Ok(Value::Real(f64::NAN));
    }
    let mut f = 0f64;
    let mut int: i128 = 0;
    for k in 0..ndigits {
        let d = i64::from(rd(8 + 2 * k)?);
        f += d as f64 * 10000f64.powi(weight - k as i32);
        let place = weight - k as i32;
        if place >= 0 {
            int = int.saturating_mul(10000).saturating_add(i128::from(d));
        }
    }
    if ndigits > 0 {
        let last = weight - (ndigits as i32 - 1);
        if last > 0 {
            for _ in 0..last {
                int = int.saturating_mul(10000);
            }
        }
    }
    if sign == 0x4000 {
        f = -f;
        int = -int;
    }
    if dscale == 0 {
        Ok(Value::Integer(
            int.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64,
        ))
    } else {
        Ok(Value::Real(f))
    }
}

/// Maps a PostgreSQL error onto the SQLite error the store code matches on.
pub(crate) fn to_sqlite_error(e: postgres::Error) -> rusqlite::Error {
    use postgres::error::SqlState;
    let (code, msg) = match e.as_db_error() {
        Some(d) => {
            let code = match d.code() {
                c if *c == SqlState::UNIQUE_VIOLATION => 2067,
                c if *c == SqlState::FOREIGN_KEY_VIOLATION => 787,
                c if *c == SqlState::NOT_NULL_VIOLATION => 1299,
                c if *c == SqlState::CHECK_VIOLATION => 275,
                c if *c == SqlState::T_R_SERIALIZATION_FAILURE
                    || *c == SqlState::T_R_DEADLOCK_DETECTED =>
                {
                    5
                }
                _ => 1,
            };
            (code, format!("postgres: {}", d.message()))
        }
        None => (
            1,
            match e.source() {
                Some(s) => format!("postgres: {s}"),
                None => "postgres: the connection failed".to_owned(),
            },
        ),
    };
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), Some(msg))
}

#[cfg(test)]
mod tests {
    use super::needs_savepoint;

    #[test]
    fn only_inserts_that_can_fail_on_a_duplicate_get_a_savepoint() {
        assert!(needs_savepoint("INSERT INTO t (a) VALUES (?1)"));
        assert!(!needs_savepoint("INSERT OR IGNORE INTO t (a) VALUES (?1)"));
        assert!(!needs_savepoint(
            "INSERT OR REPLACE INTO import_map (source, kind, source_id, local_id) VALUES (?1, ?2, ?3, ?4)"
        ));
        assert!(!needs_savepoint(
            "INSERT INTO t (a) VALUES (?1) ON CONFLICT DO NOTHING"
        ));
        assert!(!needs_savepoint("SELECT 1"));
    }
}
