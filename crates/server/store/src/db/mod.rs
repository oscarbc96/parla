//! A thin connection abstraction over SQLite and PostgreSQL.
//!
//! The per-area store code is written against [`Connection`], a trait object
//! with the small slice of the `rusqlite` surface it uses (`execute`,
//! `query_row`, `query_map`, `prepare`, `optional`, `params!`). Values travel
//! as the owned [`Value`] enum. The SQLite implementation passes statements
//! straight through. The PostgreSQL implementation rewrites each statement
//! once (see [`dialect`]) and caches the result.

pub(crate) mod dialect;
pub(crate) mod pg;

use std::marker::PhantomData;

pub use crate::db_params as params;
pub use rusqlite::OptionalExtension;
pub use rusqlite::types::Value;
use rusqlite::types::{FromSql, ValueRef};

pub type Result<T> = rusqlite::Result<T>;

/// Which SQL dialect a connection speaks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dialect {
    Sqlite,
    Postgres,
}

/// The object-safe core every back end implements.
pub trait Conn {
    /// Runs a statement and returns at most `max` rows.
    fn q(&self, sql: &str, p: Vec<Value>, max: usize) -> Result<Vec<Row>>;
    /// Runs a statement and returns the number of rows it changed.
    fn x(&self, sql: &str, p: Vec<Value>) -> Result<usize>;
    /// Runs one or more statements without parameters.
    fn batch(&self, sql: &str) -> Result<()>;
    fn dialect(&self) -> Dialect;
}

/// A connection or open transaction, whichever back end is behind it.
pub type Connection<'a> = dyn Conn + 'a;

/// One result row, owned.
pub struct Row {
    pub vals: Vec<Value>,
}

/// A column index; only positions are used.
pub trait RowIndex {
    fn idx(&self) -> usize;
}
impl RowIndex for usize {
    fn idx(&self) -> usize {
        *self
    }
}

impl Row {
    pub fn get<I: RowIndex, T: FromSql>(&self, idx: I) -> Result<T> {
        let i = idx.idx();
        let v = self
            .vals
            .get(i)
            .ok_or(rusqlite::Error::InvalidColumnIndex(i))?;
        match T::column_result(ValueRef::from(v)) {
            Ok(x) => Ok(x),
            // `json_extract` yields text on PostgreSQL where SQLite yields a
            // number; read numeric text as a number when a number is asked for.
            Err(rusqlite::types::FromSqlError::InvalidType) if matches!(v, Value::Text(_)) => {
                let Value::Text(t) = v else { unreachable!() };
                let n = t
                    .parse::<i64>()
                    .map(Value::Integer)
                    .or_else(|_| t.parse::<f64>().map(Value::Real));
                match n {
                    Ok(n) => T::column_result(ValueRef::from(&n)).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(i, v.data_type(), Box::new(e))
                    }),
                    Err(_) => Err(rusqlite::Error::InvalidColumnType(
                        i,
                        String::new(),
                        v.data_type(),
                    )),
                }
            }
            Err(e) => Err(rusqlite::Error::FromSqlConversionFailure(
                i,
                v.data_type(),
                Box::new(e),
            )),
        }
    }
}

/// Bound parameters.
pub trait Params {
    fn bind(self) -> Result<Vec<Value>>;
}

/// A value this layer can bind. rusqlite's own `ToSql` writes straight into a
/// SQLite statement, so it cannot produce the owned [`Value`] that also goes
/// to PostgreSQL.
pub trait ToSql {
    fn to_value(&self) -> Result<Value>;
}

macro_rules! to_sql_from {
    ($($t:ty)+) => {$(
        impl ToSql for $t {
            fn to_value(&self) -> Result<Value> {
                Ok(Value::from(*self))
            }
        }
    )+};
}
to_sql_from!(bool i8 i16 i32 i64 u8 u16 u32 f32 f64);

macro_rules! to_sql_checked_int {
    ($($t:ty)+) => {$(
        impl ToSql for $t {
            fn to_value(&self) -> Result<Value> {
                i64::try_from(*self)
                    .map(Value::Integer)
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
            }
        }
    )+};
}
to_sql_checked_int!(u64 usize isize);

impl ToSql for str {
    fn to_value(&self) -> Result<Value> {
        Ok(Value::Text(self.to_owned()))
    }
}
impl ToSql for String {
    fn to_value(&self) -> Result<Value> {
        self.as_str().to_value()
    }
}
impl ToSql for [u8] {
    fn to_value(&self) -> Result<Value> {
        Ok(Value::Blob(self.to_vec()))
    }
}
impl<const N: usize> ToSql for [u8; N] {
    fn to_value(&self) -> Result<Value> {
        self.as_slice().to_value()
    }
}
impl ToSql for Vec<u8> {
    fn to_value(&self) -> Result<Value> {
        self.as_slice().to_value()
    }
}
impl ToSql for Value {
    fn to_value(&self) -> Result<Value> {
        Ok(self.clone())
    }
}
impl<T: ToSql> ToSql for Option<T> {
    fn to_value(&self) -> Result<Value> {
        self.as_ref().map_or(Ok(Value::Null), ToSql::to_value)
    }
}
impl<T: ToSql + ?Sized> ToSql for &T {
    fn to_value(&self) -> Result<Value> {
        (**self).to_value()
    }
}
impl<T: ToSql + ToOwned + ?Sized> ToSql for std::borrow::Cow<'_, T> {
    fn to_value(&self) -> Result<Value> {
        self.as_ref().to_value()
    }
}

/// `rusqlite::params!` for this layer's [`ToSql`]; import it as `db::params`.
#[macro_export]
#[doc(hidden)]
macro_rules! db_params {
    () => {
        &[] as &[&dyn $crate::db::ToSql]
    };
    ($($param:expr),+ $(,)?) => {
        &[$(&$param as &dyn $crate::db::ToSql),+] as &[&dyn $crate::db::ToSql]
    };
}

fn owned(r: ValueRef<'_>) -> Value {
    match r {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Integer(i),
        ValueRef::Real(f) => Value::Real(f),
        ValueRef::Text(t) => Value::Text(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::Blob(b.to_vec()),
    }
}

fn value_of<T: ToSql + ?Sized>(p: &T) -> Result<Value> {
    p.to_value()
}

impl Params for &[&dyn ToSql] {
    fn bind(self) -> Result<Vec<Value>> {
        self.iter().map(|p| value_of(*p)).collect()
    }
}
impl<T: ToSql + ?Sized, const N: usize> Params for &[&T; N] {
    fn bind(self) -> Result<Vec<Value>> {
        self.iter().map(|p| value_of(*p)).collect()
    }
}
impl Params for () {
    fn bind(self) -> Result<Vec<Value>> {
        Ok(vec![])
    }
}
impl Params for [&(dyn ToSql + Send + Sync); 0] {
    fn bind(self) -> Result<Vec<Value>> {
        Ok(vec![])
    }
}
macro_rules! array_params {
    ($($n:literal)+) => {$(
        impl<T: ToSql> Params for [T; $n] {
            fn bind(self) -> Result<Vec<Value>> {
                self.iter().map(|p| value_of(p)).collect()
            }
        }
    )+};
}
array_params!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16);

/// Parameters collected from an iterator.
pub struct Bound(Vec<Value>);
impl Params for Bound {
    fn bind(self) -> Result<Vec<Value>> {
        Ok(self.0)
    }
}
pub fn params_from_iter<I>(iter: I) -> Bound
where
    I: IntoIterator,
    I::Item: ToSql,
{
    Bound(
        iter.into_iter()
            .map(|p| value_of(&p).unwrap_or(Value::Null))
            .collect(),
    )
}

impl dyn Conn + '_ {
    pub fn execute<P: Params>(&self, sql: &str, p: P) -> Result<usize> {
        self.x(sql, p.bind()?)
    }

    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        self.batch(sql)
    }

    pub fn query_row<T, P: Params, F: FnOnce(&Row) -> Result<T>>(
        &self,
        sql: &str,
        p: P,
        f: F,
    ) -> Result<T> {
        let rows = self.q(sql, p.bind()?, 1)?;
        match rows.first() {
            Some(r) => f(r),
            None => Err(rusqlite::Error::QueryReturnedNoRows),
        }
    }

    pub fn prepare(&self, sql: &str) -> Result<Stmt<'_>> {
        Ok(Stmt {
            conn: self,
            sql: sql.to_owned(),
        })
    }

    pub fn prepare_cached(&self, sql: &str) -> Result<Stmt<'_>> {
        self.prepare(sql)
    }

    pub fn is_postgres(&self) -> bool {
        self.dialect() == Dialect::Postgres
    }
}

/// A statement bound to a connection; it runs when asked.
pub struct Stmt<'a> {
    conn: &'a dyn Conn,
    sql: String,
}

/// Rows already fetched, mapped one at a time.
pub struct MappedRows<T, F> {
    rows: std::vec::IntoIter<Row>,
    f: F,
    _t: PhantomData<T>,
}

impl<T, F: FnMut(&Row) -> Result<T>> Iterator for MappedRows<T, F> {
    type Item = Result<T>;
    fn next(&mut self) -> Option<Self::Item> {
        self.rows.next().map(|r| (self.f)(&r))
    }
}

/// Rows already fetched, read with `next`.
pub struct Rows {
    rows: std::vec::IntoIter<Row>,
    cur: Option<Row>,
}

impl Rows {
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<&Row>> {
        self.cur = self.rows.next();
        Ok(self.cur.as_ref())
    }
}

impl Stmt<'_> {
    pub fn query_map<T, P: Params, F: FnMut(&Row) -> Result<T>>(
        &mut self,
        p: P,
        f: F,
    ) -> Result<MappedRows<T, F>> {
        let rows = self.conn.q(&self.sql, p.bind()?, usize::MAX)?;
        Ok(MappedRows {
            rows: rows.into_iter(),
            f,
            _t: PhantomData,
        })
    }

    pub fn query<P: Params>(&mut self, p: P) -> Result<Rows> {
        let rows = self.conn.q(&self.sql, p.bind()?, usize::MAX)?;
        Ok(Rows {
            rows: rows.into_iter(),
            cur: None,
        })
    }

    pub fn query_row<T, P: Params, F: FnOnce(&Row) -> Result<T>>(
        &mut self,
        p: P,
        f: F,
    ) -> Result<T> {
        let rows = self.conn.q(&self.sql, p.bind()?, 1)?;
        match rows.first() {
            Some(r) => f(r),
            None => Err(rusqlite::Error::QueryReturnedNoRows),
        }
    }

    pub fn exists<P: Params>(&mut self, p: P) -> Result<bool> {
        Ok(!self.conn.q(&self.sql, p.bind()?, 1)?.is_empty())
    }

    pub fn execute<P: Params>(&mut self, p: P) -> Result<usize> {
        self.conn.x(&self.sql, p.bind()?)
    }
}

// ---------------------------------------------------------------- SQLite

impl Conn for rusqlite::Connection {
    fn q(&self, sql: &str, p: Vec<Value>, max: usize) -> Result<Vec<Row>> {
        let mut st = self.prepare_cached(sql)?;
        let n = st.column_count();
        let mut rows = st.query(rusqlite::params_from_iter(p))?;
        let mut out = vec![];
        while let Some(r) = rows.next()? {
            let mut vals = Vec::with_capacity(n);
            for i in 0..n {
                vals.push(owned(r.get_ref(i)?));
            }
            out.push(Row { vals });
            if out.len() >= max {
                break;
            }
        }
        Ok(out)
    }
    fn x(&self, sql: &str, p: Vec<Value>) -> Result<usize> {
        self.prepare_cached(sql)?
            .execute(rusqlite::params_from_iter(p))
    }
    fn batch(&self, sql: &str) -> Result<()> {
        rusqlite::Connection::execute_batch(self, sql)
    }
    fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }
}

impl Conn for rusqlite::Transaction<'_> {
    fn q(&self, sql: &str, p: Vec<Value>, max: usize) -> Result<Vec<Row>> {
        (**self).q(sql, p, max)
    }
    fn x(&self, sql: &str, p: Vec<Value>) -> Result<usize> {
        (**self).x(sql, p)
    }
    fn batch(&self, sql: &str) -> Result<()> {
        (**self).batch(sql)
    }
    fn dialect(&self) -> Dialect {
        Dialect::Sqlite
    }
}

#[cfg(test)]
mod tests {
    use super::{Params, Value, params};

    #[test]
    fn params_bind_the_values_rusqlite_bound() {
        let (name, none) = (String::from("a"), None::<i64>);
        let bound = params![name, "b", &name, true, 7_u32, none, Some(2.5), vec![1_u8]]
            .bind()
            .unwrap();
        assert_eq!(
            bound,
            vec![
                Value::Text("a".into()),
                Value::Text("b".into()),
                Value::Text("a".into()),
                Value::Integer(1),
                Value::Integer(7),
                Value::Null,
                Value::Real(2.5),
                Value::Blob(vec![1]),
            ]
        );
        assert!(params![u64::MAX].bind().is_err());
    }
}
