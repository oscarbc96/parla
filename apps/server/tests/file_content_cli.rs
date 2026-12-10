//! The command-line and settings tests split from `file_content` (they need the `parla-server`
//! binary or its settings, which live in this crate).
use common::http::{Client, Opts, TestServer};
use protocol::File;
use serde_json::Value;
use server_http::store::sql;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use test_support as common;

// ------------------------------------------------------- 8. export and import

fn parla(data: &Path, args: &[&str]) -> (i32, String) {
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

#[tokio::test]
async fn an_imported_file_is_read_again_and_the_text_is_not_exported() {
    if common::pg::sqlite_only("it runs the command line on the data directory") {
        return;
    }
    let e = env().await;
    share(
        &e.a,
        &e.general,
        "zoo.txt",
        "text/plain",
        b"zebra stripes".to_vec(),
    )
    .await;
    assert_eq!(hits_after_idle(&e, "zebra").await.len(), 1);
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("a.tar");
    let (code, err) = parla(e.srv.dir.path(), &["export", archive.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    // The extracted text is derived data: it is not in the archive.
    let raw = std::fs::read(&archive).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("excerpt"));
    let dst_dir = work.path().join("dst");
    std::fs::create_dir_all(&dst_dir).unwrap();
    let (code, err) = parla(&dst_dir, &["import", archive.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    let c = rusqlite::Connection::open(dst_dir.join("org.db")).unwrap();
    c.execute("UPDATE users SET deactivated = 0", []).unwrap();
    drop(c);
    let p: PathBuf = dst_dir.clone();
    let dst = TestServer::start_with(Opts {
        tweak: Box::new(move |c| c.data_dir = p),
        ..Opts::default()
    })
    .await;
    let a = dst.client("alice").await;
    for _ in 0..600 {
        idle(&dst).await;
        if hits(&a, "zebra").await.len() == 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the imported file was not read again");
}

struct Env {
    srv: TestServer,
    a: Client,
    general: String,
}

async fn env() -> Env {
    let srv = TestServer::start().await;
    env_of(srv).await
}

/// Uploads `bytes` and shares them in `conv`.
async fn share(c: &Client, conv: &str, name: &str, mime: &str, bytes: Vec<u8>) -> File {
    let f = c.upload(name, mime, bytes).await;
    c.post_with_files(conv, "", &[&f.id]).await.expect(201);
    f
}

/// Waits until no extraction job is queued or running.
async fn idle(srv: &TestServer) {
    for _ in 0..600 {
        if sql(&*srv.storage()).jobs_of_kind("file_text").unwrap() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("extraction jobs did not finish");
}

async fn hits(c: &Client, q: &str) -> Vec<Value> {
    c.search_resp("files", &format!("q={q}"))
        .await
        .expect(200)
        .json()["items"]
        .as_array()
        .unwrap()
        .clone()
}

/// Waits for the extraction queue, then returns the hits of `q`.
async fn hits_after_idle(e: &Env, q: &str) -> Vec<Value> {
    idle(&e.srv).await;
    hits(&e.a, q).await
}

async fn env_of(srv: TestServer) -> Env {
    let a = srv.client("alice").await;
    let general = a.conversation("general").await.id;
    Env { srv, a, general }
}
