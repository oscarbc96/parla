//! The collector deletes the bytes of removed files from the object store. A
//! store that does not answer holds up neither other writes nor the collector
//! for long, nothing queued is forgotten, and bytes that come back into use
//! while their deletion is under way are never lost.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::Method;
use common::convs_people::{SEC, clock, retry_unavailable};
use common::files_search::png;
use common::http::{Client, TestServer};
use common::s3::FakeS3;
use protocol::{ErrorCode, Message, UploadTicket};
use serde_json::json;
use server_http::archive::import::{ImportOptions, import};
use server_http::blob::S3BlobStore;
use server_http::store::db::params;
use server_http::store::{KIND_BLOB_GC, ManualClock, sql};
use server_http::{Part, Parts};
use sha2::{Digest, Sha256};
use test_support as common;

use crate::pg_archive_idle::archive;

/// How long another write may take while a deletion hangs.
const SOON: Duration = Duration::from_secs(2);
/// A limit of the store no test waits for.
const LONG: Duration = Duration::from_secs(20);
/// A limit of the store the tests do wait for.
const SHORT: Duration = Duration::from_secs(1);

/// A server whose files are in `fake`, which it gives up on after `limit`
/// without a byte. With a clock it runs its jobs by that clock; without one it
/// runs none.
async fn server(fake: &FakeS3, limit: Duration, clock: Option<Arc<ManualClock>>) -> TestServer {
    let mut cfg = fake.config();
    cfg.request_timeout = limit;
    let store = Arc::new(S3BlobStore::new(cfg, None).unwrap());
    TestServer::start_built(
        |_| {},
        |b| {
            let b = b.blob_store(store);
            match clock {
                Some(c) => b.clock(c),
                None => b.parts(Parts::all().without(Part::Jobs)),
            }
        },
    )
    .await
}

fn sha(data: &[u8]) -> String {
    server_http::auth::tokens::hex(&Sha256::digest(data))
}

fn stored(fake: &FakeS3, data: &[u8]) -> bool {
    let name = sha(data);
    fake.object_keys().iter().any(|k| k.ends_with(&name))
}

/// Waits until `f` holds; false when it does not within ten seconds.
async fn eventually(mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..500 {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

/// A message in `conv` that carries one text file per body.
async fn message_with(a: &Client, conv: &str, bodies: &[&[u8]]) -> Message {
    let mut ids = vec![];
    for (n, b) in bodies.iter().enumerate() {
        let f = a
            .upload(&format!("f{n}.txt"), "text/plain", b.to_vec())
            .await;
        ids.push(f.id);
    }
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    a.post_with_files(conv, "files", &ids)
        .await
        .expect(201)
        .typed()
}

/// Deletes a file with these bytes and returns once its deletion waits for
/// the store, with the request that waits for it.
async fn deletion_under_way(
    fake: &FakeS3,
    a: &Client,
    bytes: &[u8],
) -> tokio::task::JoinHandle<u16> {
    let f = a.upload("old.txt", "text/plain", bytes.to_vec()).await;
    let b = a.clone();
    fake.hold(Method::DELETE);
    let gone = tokio::spawn(async move { b.delete_file(&f.id).await.status });
    assert!(eventually(|| fake.held() == 1).await, "no deletion began");
    gone
}

#[tokio::test(flavor = "multi_thread")]
async fn other_writes_go_on_while_the_store_holds_a_deletion() {
    let fake = FakeS3::start().await;
    let srv = server(&fake, LONG, None).await;
    let a = srv.client("alice").await;
    let general = a.conversation("general").await;
    let gone = deletion_under_way(&fake, &a, b"going").await;

    let wrote = tokio::time::timeout(SOON, a.post(&general.id, "meanwhile")).await;
    fake.resume();
    wrote.expect("another write waits for the store");
    assert_eq!(gone.await.unwrap(), 204);
    assert!(!stored(&fake, b"going"), "the bytes stayed");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_collector_stops_at_the_first_timeout() {
    let fake = FakeS3::start().await;
    let srv = server(&fake, SHORT, None).await;
    let a = srv.client("alice").await;
    let general = a.conversation("general").await;
    let bodies: [&[u8]; 4] = [b"one", b"two", b"three", b"four"];
    let m = message_with(&a, &general.id, &bodies).await;
    let other = a.upload("o.txt", "text/plain", b"other".to_vec()).await;

    fake.hold(Method::DELETE);
    let t = Instant::now();
    a.delete_message(&general.id, m.ts).await.expect(204);
    let took = t.elapsed();
    assert_eq!(fake.held(), 1, "it asked again after a timeout");
    assert!(took < SHORT * 3, "four files took {took:?}");

    // Until the wait is over nobody asks the store again.
    let t = Instant::now();
    a.delete_file(&other.id).await.expect(204);
    let took = t.elapsed();
    fake.resume();
    assert_eq!(fake.held(), 1, "the next deletion did not wait its turn");
    assert!(took < SHORT, "the next deletion took {took:?}");
    for b in bodies {
        assert!(stored(&fake, b), "deleted without an answer");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_stalled_store_kept_is_deleted_later() {
    let fake = FakeS3::start().await;
    let time = clock();
    let srv = server(&fake, SHORT, Some(time.clone())).await;
    let a = srv.client("alice").await;
    let general = a.conversation("general").await;
    let kept = a.upload("k.txt", "text/plain", b"kept".to_vec()).await;
    let bodies: [&[u8]; 3] = [b"one", b"two", b"three"];
    let m = message_with(&a, &general.id, &bodies).await;

    fake.hold(Method::DELETE);
    a.delete_message(&general.id, m.ts).await.expect(204);
    assert_eq!(fake.held(), 1);
    // The job tries again after half a minute, with no write to prompt it.
    srv.advance(&time, 31);
    assert!(eventually(|| fake.held() == 2).await, "no second try");

    fake.resume();
    let clean = eventually(|| {
        srv.advance(&time, 60);
        !bodies.iter().any(|b| stored(&fake, b))
    })
    .await;
    assert!(clean, "left behind: {:?}", fake.object_keys());
    assert_eq!(a.content_resp(&kept.id, "", &[]).await.body, b"kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_runs_before_its_wait_keeps_the_retry() {
    let fake = FakeS3::start().await;
    let time = clock();
    let srv = server(&fake, SHORT, Some(time.clone())).await;
    let a = srv.client("alice").await;
    let general = a.conversation("general").await;
    let bodies: [&[u8]; 2] = [b"one", b"two"];
    let m = message_with(&a, &general.id, &bodies).await;

    fake.hold(Method::DELETE);
    a.delete_message(&general.id, m.ts).await.expect(204);
    assert_eq!(fake.held(), 1);
    let storage = srv.storage();
    let s = sql(&*storage);
    assert_eq!(s.jobs_of_kind(KIND_BLOB_GC).unwrap(), 1, "no retry job");

    // What the race of an older arm leaves: the job is moved before the wait
    // of the failure (30 s), as after an upload of a doubted key reset the
    // wait and its own run failed again.
    let early = (s.now_us() + SEC) as i64;
    s.write(|t| {
        t.conn.execute(
            "UPDATE jobs SET due = ?2 WHERE kind = ?1 AND lease_owner IS NULL",
            params![KIND_BLOB_GC, early],
        )?;
        Ok(())
    })
    .unwrap();
    let retry = s.now_us() + 30 * SEC;
    srv.advance(&time, 1);
    // The early run has nothing to do; the job must still wait for the retry.
    let waiting = eventually(|| {
        let due: Option<i64> = s
            .read(|c| {
                Ok(c.query_row(
                    "SELECT MIN(due) FROM jobs WHERE kind = ?1 AND lease_owner IS NULL",
                    [KIND_BLOB_GC],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        due == Some(retry as i64)
    })
    .await;
    assert!(waiting, "the job that waits for the retry was lost");

    fake.resume();
    srv.advance(&time, 30);
    let clean = eventually(|| !bodies.iter().any(|b| stored(&fake, b))).await;
    assert!(clean, "left behind: {:?}", fake.object_keys());
}

#[tokio::test(flavor = "multi_thread")]
async fn one_object_the_store_refuses_to_delete_does_not_stop_the_others() {
    let fake = FakeS3::start().await;
    let time = clock();
    let srv = server(&fake, LONG, Some(time.clone())).await;
    let a = srv.client("alice").await;
    let general = a.conversation("general").await;
    let bodies: [&[u8]; 3] = [b"one", b"two", b"three"];
    let m = message_with(&a, &general.id, &bodies).await;

    fake.refuse_object(Method::DELETE, &sha(b"two"));
    a.delete_message(&general.id, m.ts).await.expect(204);
    assert!(!stored(&fake, b"one") && !stored(&fake, b"three"));
    assert!(stored(&fake, b"two"));

    fake.resume();
    let clean = eventually(|| {
        srv.advance(&time, 60);
        !stored(&fake, b"two")
    })
    .await;
    assert!(clean, "the refused object was forgotten");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_store_does_not_hold_the_deleting_request_until_all_is_gone() {
    let fake = FakeS3::start().await;
    let time = clock();
    let srv = server(&fake, LONG, Some(time.clone())).await;
    let a = srv.client("alice").await;
    let general = a.conversation("general").await;
    let mut ids = vec![];
    for n in 0..10 {
        let f = a.upload("i.png", "image/png", png(400 + 40 * n, 300)).await;
        retry_unavailable("the thumbnail", || a.content_resp(&f.id, "?w=64", &[]))
            .await
            .expect(200);
        ids.push(f.id);
    }
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let m: Message = a
        .post_with_files(&general.id, "images", &ids)
        .await
        .expect(201)
        .typed();
    let before = fake.object_keys().len();
    assert_eq!(before, 20, "ten images and their thumbnails");

    // Every deletion is answered, after more than a second: 27 s in all.
    fake.slow(Method::DELETE, Duration::from_millis(150));
    let t = Instant::now();
    a.delete_message(&general.id, m.ts).await.expect(204);
    let took = t.elapsed();
    assert!(took < Duration::from_secs(16), "the request took {took:?}");
    assert!(fake.object_keys().len() < before, "nothing was deleted");

    // The job does the rest.
    fake.resume();
    let clean = eventually(|| {
        srv.advance(&time, 1);
        fake.object_keys().is_empty()
    })
    .await;
    assert!(clean, "left behind: {:?}", fake.object_keys());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_error_leaves_open_whether_the_bytes_go() {
    let fake = FakeS3::start().await;
    let srv = server(&fake, LONG, None).await;
    let a = srv.client("alice").await;
    for status in [500, 502, 503] {
        let bytes = format!("answered {status}").into_bytes();
        let f = a.upload("old.txt", "text/plain", bytes.clone()).await;
        fake.refuse(Method::DELETE, status);
        a.delete_file(&f.id).await.expect(204);
        fake.resume();

        // A proxy may have passed the request on: as after a timeout, the
        // first upload asks for a definite answer.
        let t: UploadTicket = a
            .create_file_resp("new.txt", "text/plain", bytes.len(), None)
            .await
            .expect(201)
            .typed();
        a.put_bytes(&t, bytes.clone())
            .await
            .expect_error(409, ErrorCode::Conflict);
        let f = a.upload("new.txt", "text/plain", bytes.clone()).await;
        assert_eq!(a.content_resp(&f.id, "", &[]).await.body, bytes);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn bytes_that_come_back_while_they_are_deleted_are_not_lost() {
    let fake = FakeS3::start().await;
    let srv = server(&fake, LONG, None).await;
    let a = srv.client("alice").await;
    let bytes = b"back again".to_vec();
    let gone = deletion_under_way(&fake, &a, &bytes).await;

    // The store may drop the object at any moment: neither an upload nor a
    // snippet of the same bytes may count on it.
    let refused = tokio::time::timeout(SOON, async {
        let t: UploadTicket = a
            .create_file_resp("new.txt", "text/plain", bytes.len(), None)
            .await
            .expect(201)
            .typed();
        let up = a.put_bytes(&t, bytes.clone()).await;
        let snip = a
            .wpost("/snippets", &json!({"title": "s", "text": "back again"}))
            .await;
        (up, snip)
    })
    .await;
    fake.resume();
    let (up, snip) = refused.expect("the upload waits for the store");
    up.expect_error(409, ErrorCode::Conflict);
    snip.expect_error(409, ErrorCode::Conflict);
    assert_eq!(gone.await.unwrap(), 204);

    let f = a.upload("new.txt", "text/plain", bytes.clone()).await;
    assert_eq!(a.content_resp(&f.id, "", &[]).await.body, bytes);
    assert!(stored(&fake, &bytes));
}

#[tokio::test(flavor = "multi_thread")]
async fn bytes_whose_deletion_got_no_answer_can_come_back() {
    let fake = FakeS3::start().await;
    let srv = server(&fake, SHORT, None).await;
    let a = srv.client("alice").await;
    let bytes = b"in doubt".to_vec();
    let gone = deletion_under_way(&fake, &a, &bytes).await;
    assert_eq!(gone.await.unwrap(), 204);
    fake.resume();

    // Nobody knows whether the store will still carry out the deletion, so
    // the first upload asks for a definite answer and is refused.
    let t: UploadTicket = a
        .create_file_resp("new.txt", "text/plain", bytes.len(), None)
        .await
        .expect(201)
        .typed();
    a.put_bytes(&t, bytes.clone())
        .await
        .expect_error(409, ErrorCode::Conflict);
    let f = a.upload("new.txt", "text/plain", bytes.clone()).await;
    assert_eq!(a.content_resp(&f.id, "", &[]).await.body, bytes);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_never_counts_on_bytes_that_are_being_deleted() {
    let fake = FakeS3::start().await;
    let srv = server(&fake, LONG, None).await;
    let a = srv.client("alice").await;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    archive(&source).await;
    // The archive holds a file with the same bytes.
    let gone = deletion_under_way(&fake, &a, b"hello archive").await;

    let run = tokio::spawn(import(
        srv.storage(),
        dir.path().to_owned(),
        source,
        ImportOptions::default(),
    ));
    // Time enough for the import to look for the bytes, if nothing holds it.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let early = run.is_finished();
    fake.resume();
    assert!(!early, "the import did not wait for the deletion");
    let r = run.await.unwrap().expect("the import works");
    assert!(r.created.get("files").is_some_and(|n| *n > 0));
    assert_eq!(gone.await.unwrap(), 204);
    assert!(
        stored(&fake, b"hello archive"),
        "the imported file lost its bytes"
    );
}
