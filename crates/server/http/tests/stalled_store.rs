//! An object store that stops in the middle of an answer: an import or export
//! ends with an error and leaves nothing behind, and a download whose client
//! left is freed.

use std::sync::Arc;
use std::time::Duration;

use axum::http::Method;
use common::http::TestServer;
use common::s3::FakeS3;
use server_http::archive::ExportOptions;
use server_http::archive::export::export;
use server_http::archive::import::{ImportOptions, import};
use server_http::blob::{BlobCrypto, S3BlobStore};
use server_http::{Part, Parts};
use test_support as common;

use crate::pg_archive_idle::archive;
use crate::s3_blobs::Fixed;

/// The longest anything may take here: far above the limit of the store.
const PATIENCE: Duration = Duration::from_secs(20);

/// A server whose files are in `fake`, which it gives up on after `limit`
/// without a byte. It runs no jobs: the one that reads the text of a new file
/// asks the store too, and may do so while a test holds its answers.
pub async fn server(fake: &FakeS3, limit: Duration, sealed: bool) -> TestServer {
    let mut cfg = fake.config();
    cfg.request_timeout = limit;
    let crypto = if sealed {
        BlobCrypto::new(Arc::new(Fixed(1)), "org_1")
    } else {
        None
    };
    let store = Arc::new(S3BlobStore::new(cfg, crypto).unwrap());
    TestServer::start_built(
        |_| {},
        |b| b.blob_store(store).parts(Parts::all().without(Part::Jobs)),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_from_which_the_store_stalls_leaves_nothing_behind() {
    let fake = FakeS3::start().await;
    let srv = server(&fake, Duration::from_secs(1), false).await;
    let alice = srv.client("alice").await;
    let general = alice.conversation("general").await;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    archive(&source).await;
    let run = || {
        import(
            srv.storage(),
            dir.path().to_owned(),
            source.clone(),
            ImportOptions::default(),
        )
    };

    fake.halt(Method::PUT);
    let done = tokio::time::timeout(PATIENCE, run()).await;
    // Without this a hung import would also hang the end of the test.
    fake.resume();
    match done.expect("the import still waits for the store") {
        Ok(r) => panic!("the import kept a part: skipped {:?}", r.skipped),
        Err(e) => assert!(e.contains("storing the blob"), "{e}"),
    }

    // The write lock is free.
    tokio::time::timeout(PATIENCE, alice.post(&general.id, "after the import"))
        .await
        .expect("the next write still waits");

    // Nothing of the first run is there: the second creates every record.
    let r = run().await.expect("the store works again");
    for kind in ["conversations", "files", "messages"] {
        assert_eq!(r.existing.get(kind), None, "{kind} stayed");
        assert!(r.created.get(kind).is_some_and(|n| *n > 0), "no {kind}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_from_which_the_store_stalls_is_an_error() {
    for sealed in [false, true] {
        let fake = FakeS3::start().await;
        let srv = server(&fake, Duration::from_secs(1), sealed).await;
        let alice = srv.client("alice").await;
        let general = alice.conversation("general").await;
        let file = alice
            .upload("notes.txt", "text/plain", b"hello archive".to_vec())
            .await;
        alice
            .post_with_files(&general.id, "a file", &[&file.id])
            .await
            .expect(201);
        let dir = tempfile::tempdir().unwrap();

        fake.halt(Method::GET);
        let out = dir.path().join("out");
        let done = tokio::time::timeout(
            PATIENCE,
            export(srv.storage(), ExportOptions::default(), out),
        )
        .await;
        fake.resume();
        let done = done.expect("the export still waits for the store");
        assert!(done.is_err(), "sealed {sealed}: an export without its file");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_leaves_a_stalled_download_frees_the_store_connection() {
    let fake = FakeS3::start().await;
    // The limit of the store plays no part: it is far above the wait below.
    let srv = server(&fake, Duration::from_secs(60), false).await;
    let alice = srv.client("alice").await;
    let file = alice
        .upload("big.bin", "application/octet-stream", vec![7u8; 1_000_000])
        .await;

    fake.halt(Method::GET);
    let url = alice.url(&alice.wpath(&format!("/files/{}/content", file.id)));
    let answer = tokio::time::timeout(
        PATIENCE,
        alice.http.get(url).bearer_auth(&alice.token).send(),
    )
    .await
    .expect("the download starts")
    .unwrap();
    assert_eq!(answer.status().as_u16(), 200);
    assert_eq!(
        fake.halted(),
        1,
        "the store is in the middle of the file: {:?}",
        fake.requests()
    );
    drop(answer);
    let freed = fake.all_closed().await;
    fake.resume();
    assert!(freed, "the connection to the store outlived the client");
}
