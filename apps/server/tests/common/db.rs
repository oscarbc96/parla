//! Direct reads and writes of a test server's SQLite file, the jobs table and
//! the command line.

use super::http::*;
use parla_server::store::sql;
use std::path::Path;
use std::process::Command;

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

pub fn run_cli(data: &Path, args: &[&str]) -> (i32, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_parla-server"))
        .env_clear()
        .current_dir(data.parent().unwrap())
        .env("PARLA_SERVER_DATA_DIR", data)
        .env("PARLA_SERVER_PUBLIC_URL", "http://127.0.0.1:1")
        .args(args)
        .output()
        .expect("run parla-server");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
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
