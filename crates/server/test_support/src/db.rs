//! Direct reads and writes of a test server's SQLite file, the jobs table and
//! the command line.

use super::http::*;
use server_http::store::sql;

pub fn sql_exec(srv: &TestServer, q: &str) {
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute_batch(q).unwrap();
}

pub fn sql_one(srv: &TestServer, q: &str) -> String {
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.query_row(q, [], |r| {
        r.get::<_, rusqlite::types::Value>(0).map(|v| match v {
            rusqlite::types::Value::Integer(i) => i.to_string(),
            rusqlite::types::Value::Text(t) => t,
            other => format!("{other:?}"),
        })
    })
    .unwrap()
}

pub fn sql_text(srv: &TestServer, q: &str) -> String {
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.query_row(q, [], |r| {
        r.get::<_, rusqlite::types::Value>(0).map(|v| match v {
            rusqlite::types::Value::Integer(i) => i.to_string(),
            rusqlite::types::Value::Text(t) => t,
            other => format!("{other:?}"),
        })
    })
    .unwrap()
}

pub fn jobs(srv: &TestServer, kind: &str) -> usize {
    sql(&*srv.storage()).jobs_of_kind(kind).unwrap()
}
