//! An object store that refuses: an export ends with an error instead of
//! leaving files out, and an import error names the file. A file that is
//! really gone, or damaged, is still only counted by an export.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::Method;
use common::http::TestServer;
use common::s3::FakeS3;
use server_http::archive::export::export;
use server_http::archive::import::{ImportOptions, import};
use server_http::archive::{ExportOptions, Manifest};
use server_http::blob::{BlobError, BlobStore, S3BlobStore};
use sha2::{Digest, Sha256};
use test_support as common;

use crate::pg_archive_idle::archive;
use crate::stalled_store::server;

const CONTENT: &[u8] = b"hello archive";

fn sha() -> String {
    Sha256::digest(CONTENT)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A server with one posted file, kept in `fake`.
async fn with_a_file(fake: &FakeS3, sealed: bool) -> TestServer {
    let srv = server(fake, Duration::from_secs(30), sealed).await;
    let alice = srv.client("alice").await;
    let general = alice.conversation("general").await;
    let file = alice
        .upload("notes.txt", "text/plain", CONTENT.to_vec())
        .await;
    alice
        .post_with_files(&general.id, "a file", &[&file.id])
        .await
        .expect(201);
    srv
}

async fn exported(srv: &TestServer, dir: &Path) -> (PathBuf, Result<Manifest, String>) {
    let out = dir.join("out");
    let done = export(srv.storage(), ExportOptions::default(), out.clone()).await;
    (out, done)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_whose_store_refuses_connections_is_an_error() {
    for sealed in [false, true] {
        let fake = FakeS3::start().await;
        let srv = with_a_file(&fake, sealed).await;
        let addr = fake.config().resolve_to.unwrap();
        drop(fake);
        while tokio::net::TcpStream::connect(addr).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let dir = tempfile::tempdir().unwrap();
        let (out, done) = exported(&srv, dir.path()).await;
        let e = done.expect_err("an export without its file");
        assert!(e.contains(&sha()), "sealed {sealed}: {e}");
        assert!(!out.exists(), "sealed {sealed}: a partial export stayed");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_whose_store_answers_an_error_is_an_error() {
    for sealed in [false, true] {
        for status in [500, 503, 403] {
            let fake = FakeS3::start().await;
            let srv = with_a_file(&fake, sealed).await;
            fake.refuse(Method::GET, status);
            let dir = tempfile::tempdir().unwrap();
            let (out, done) = exported(&srv, dir.path()).await;
            let e = done.expect_err("an export without its file");
            assert!(e.contains(&status.to_string()), "sealed {sealed}: {e}");
            assert!(e.contains(&sha()), "sealed {sealed}: {e}");
            assert!(!out.exists(), "sealed {sealed}: a partial export stayed");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_counts_a_file_that_is_gone_or_damaged() {
    for (sealed, damage) in [(false, false), (true, false), (true, true)] {
        let fake = FakeS3::start().await;
        let srv = with_a_file(&fake, sealed).await;
        for key in fake.object_keys() {
            if damage {
                let mut bytes = fake.object(&key).unwrap();
                *bytes.last_mut().unwrap() ^= 1;
                fake.overwrite(&key, bytes);
            } else {
                fake.refuse(Method::GET, 404);
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let (_, done) = exported(&srv, dir.path()).await;
        let m = done.expect("the export goes on");
        assert_eq!(m.blobs, 0, "sealed {sealed}, damage {damage}");
        assert_eq!(
            m.scope["missing_blobs"], 1,
            "sealed {sealed}, damage {damage}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_into_a_store_that_refuses_names_the_file() {
    let fake = FakeS3::start().await;
    let srv = server(&fake, Duration::from_secs(30), false).await;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    archive(&source).await;
    let files = std::fs::read_to_string(source.join("files.jsonl")).unwrap();
    let first: serde_json::Value = serde_json::from_str(files.lines().next().unwrap()).unwrap();
    let id = first["id"].as_str().unwrap();

    fake.refuse(Method::PUT, 500);
    let done = import(
        srv.storage(),
        dir.path().to_owned(),
        source.clone(),
        ImportOptions::default(),
    )
    .await;
    let e = match done {
        Ok(r) => panic!("the import kept a part: skipped {:?}", r.skipped),
        Err(e) => e,
    };
    assert!(e.contains(id), "no file id: {e}");
    assert!(e.contains(&sha()), "no hash: {e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_above_the_copy_limit_is_refused_with_the_limit() {
    let fake = FakeS3::start_limited(false, 0, 20 * 1024, 0).await;
    let mut cfg = fake.config();
    cfg.part_size = 8 * 1024;
    cfg.copy_limit = 20 * 1024;
    let store = S3BlobStore::new(cfg, None).unwrap();
    let body = Box::pin(futures_util::stream::iter([
        Ok(vec![7u8; 30 * 1024].into()),
    ]));
    let e = match store.put(body, 1 << 20, Some(30 * 1024)).await {
        Err(BlobError::Io(e)) => e.to_string(),
        other => panic!("{:?}", other.map(|p| p.size)),
    };
    assert!(e.contains("20480 bytes"), "the limit is not named: {e}");
    assert!(fake.object_keys().is_empty(), "{:?}", fake.object_keys());
    assert_eq!(fake.open_uploads(), 0);
}
