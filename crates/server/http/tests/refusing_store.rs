//! An object store that refuses: an export ends with an error instead of
//! leaving files out, and an import error names the file. A file that is
//! really gone, or damaged, is still only counted by an export.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::http::Method;
use common::http::TestServer;
use common::s3::FakeS3;
use parla_server_ext::{DataKey, KeyError, KeyProvider};
use server_http::archive::export::export;
use server_http::archive::import::{ImportOptions, import};
use server_http::archive::{ExportOptions, Manifest};
use server_http::blob::{BlobCrypto, BlobError, BlobStore, S3BlobStore};
use server_http::{Part, Parts};
use sha2::{Digest, Sha256};
use test_support as common;

use crate::pg_archive_idle::archive;
use crate::s3_blobs::Fixed;
use crate::stalled_store::server;

const CONTENT: &[u8] = b"hello archive";

fn sha() -> String {
    Sha256::digest(CONTENT)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Posts one file carrying [`CONTENT`] in `srv` and returns its id.
async fn post_a_file(srv: &TestServer) -> String {
    let alice = srv.client("alice").await;
    let general = alice.conversation("general").await;
    let file = alice
        .upload("notes.txt", "text/plain", CONTENT.to_vec())
        .await;
    alice
        .post_with_files(&general.id, "a file", &[&file.id])
        .await
        .expect(201);
    file.id
}

/// A server with one posted file, kept in `fake`.
async fn with_a_file(fake: &FakeS3, sealed: bool) -> TestServer {
    let srv = server(fake, Duration::from_secs(30), sealed).await;
    post_a_file(&srv).await;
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
                fake.refuse_code(Method::GET, 404, Some("NoSuchKey"));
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
async fn an_export_with_the_wrong_bucket_is_an_error() {
    for sealed in [false, true] {
        let fake = FakeS3::start().await;
        let srv = with_a_file(&fake, sealed).await;
        fake.refuse_code(Method::GET, 404, Some("NoSuchBucket"));
        let dir = tempfile::tempdir().unwrap();
        let (out, done) = exported(&srv, dir.path()).await;
        let e = done.expect_err("an export from a bucket that is not there");
        assert!(e.contains("NoSuchBucket"), "sealed {sealed}: {e}");
        assert!(!out.exists(), "sealed {sealed}: a partial export stayed");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_whose_404_does_not_say_what_is_missing_is_an_error() {
    for sealed in [false, true] {
        let fake = FakeS3::start().await;
        let srv = with_a_file(&fake, sealed).await;
        fake.refuse_code(Method::GET, 404, None);
        let dir = tempfile::tempdir().unwrap();
        let (out, done) = exported(&srv, dir.path()).await;
        let e = done.expect_err("an export whose files are all missing");
        assert!(e.contains("404"), "sealed {sealed}: {e}");
        assert!(!out.exists(), "sealed {sealed}: a partial export stayed");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_with_a_missing_blob_folder_is_an_error() {
    let srv = TestServer::start_built(|_| {}, |b| b.parts(Parts::all().without(Part::Jobs))).await;
    post_a_file(&srv).await;
    let blobs = srv.dir.path().join("files/blobs");
    let aside = srv.dir.path().join("files/blobs-aside");
    std::fs::rename(&blobs, &aside).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (out, done) = exported(&srv, dir.path()).await;
    let e = done.expect_err("an export without its blob folder");
    assert!(e.contains("blob"), "{e}");
    assert!(!out.exists(), "a partial export stayed");
}

/// 0: keys as usual, 1: the provider fails, 2: the file's key is unknown.
struct SwitchKeys(AtomicUsize);

impl KeyProvider for SwitchKeys {
    fn enabled(&self) -> bool {
        true
    }
    fn current(&self, _org: &str) -> Option<u32> {
        Some(1)
    }
    fn data_key(&self, _org: &str, id: u32, purpose: &str) -> Result<DataKey, KeyError> {
        match self.0.load(Ordering::SeqCst) {
            0 => {
                let mut k = [1u8; 32];
                k[0] = purpose.len() as u8;
                Ok(DataKey::new(k))
            }
            1 => Err(KeyError::Failed("the key store is unreachable".into())),
            _ => Err(KeyError::UnknownKey(id)),
        }
    }
    fn stable_key(&self, _org: &str, purpose: &str) -> Result<DataKey, KeyError> {
        if self.0.load(Ordering::SeqCst) == 1 {
            return Err(KeyError::Failed("the key store is unreachable".into()));
        }
        let mut k = [7u8; 32];
        k[0] = purpose.len() as u8;
        Ok(DataKey::new(k))
    }
}

/// A server whose files are sealed in `fake` with `keys`.
async fn sealed_server(fake: &FakeS3, keys: Arc<SwitchKeys>) -> TestServer {
    let mut cfg = fake.config();
    cfg.request_timeout = Duration::from_secs(30);
    let crypto = BlobCrypto::new(keys, "org_1");
    let store = Arc::new(S3BlobStore::new(cfg, crypto).unwrap());
    TestServer::start_built(
        |_| {},
        |b| b.blob_store(store).parts(Parts::all().without(Part::Jobs)),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_whose_key_provider_is_unreachable_is_an_error() {
    let fake = FakeS3::start().await;
    let keys = Arc::new(SwitchKeys(AtomicUsize::new(0)));
    let srv = sealed_server(&fake, keys.clone()).await;
    post_a_file(&srv).await;
    keys.0.store(1, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let (out, done) = exported(&srv, dir.path()).await;
    let e = done.expect_err("an export without its keys");
    assert!(e.contains("unreachable"), "{e}");
    assert!(!out.exists(), "a partial export stayed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_file_survives_a_404_that_has_no_code() {
    let fake = FakeS3::start().await;
    fake.missing_without_code();
    let keys = Arc::new(SwitchKeys(AtomicUsize::new(0)));
    let srv = sealed_server(&fake, keys).await;
    let id = post_a_file(&srv).await;
    // Written before encryption was turned on: only the plain object stays.
    for key in fake.object_keys() {
        fake.remove(&key);
    }
    let plain = format!("blobs/{}/{}", &sha()[..2], sha());
    fake.overwrite(&plain, CONTENT.to_vec());

    let alice = srv.client("alice").await;
    let got = alice.content_resp(&id, "", &[]).await;
    assert_eq!(got.status, 200, "{}", String::from_utf8_lossy(&got.body));
    assert_eq!(got.body, CONTENT);

    let dir = tempfile::tempdir().unwrap();
    let (out, done) = exported(&srv, dir.path()).await;
    let m = done.expect("the export goes on");
    assert_eq!(m.blobs, 1);
    assert_eq!(
        std::fs::read(out.join("blobs").join(sha())).unwrap(),
        CONTENT
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_counts_a_file_sealed_with_an_unknown_key() {
    let fake = FakeS3::start().await;
    let keys = Arc::new(SwitchKeys(AtomicUsize::new(0)));
    let srv = sealed_server(&fake, keys.clone()).await;
    post_a_file(&srv).await;
    keys.0.store(2, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let (_, done) = exported(&srv, dir.path()).await;
    let m = done.expect("the export goes on");
    assert_eq!(m.blobs, 0);
    assert_eq!(m.scope["missing_blobs"], 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sealed_file_just_under_the_copy_limit_is_refused_with_the_limit() {
    // Four chunks of the sealed format: 36 bytes of header and a 16 byte tag
    // each, so the stored object is 100 bytes larger than its plaintext.
    let size = 200_000usize;
    let sealed = 36 + size + 4 * 16;
    let limit = 200_050usize;
    let fake = FakeS3::start_limited(false, 0, limit, 0).await;
    let mut cfg = fake.config();
    cfg.part_size = 16 * 1024;
    cfg.copy_limit = limit as u64;
    let crypto = BlobCrypto::new(Arc::new(Fixed(1)), "org_1");
    let store = S3BlobStore::new(cfg, crypto).unwrap();
    let body = Box::pin(futures_util::stream::iter([Ok(vec![7u8; size].into())]));
    let e = match store.put(body, 1 << 20, Some(size as u64)).await {
        Err(BlobError::Io(e)) => e.to_string(),
        other => panic!("{:?}", other.map(|p| p.size)),
    };
    assert!(e.contains("200050 bytes"), "the limit is not named: {e}");
    assert!(
        e.contains(&sealed.to_string()),
        "the stored size is not named: {e}"
    );
    assert!(fake.object_keys().is_empty(), "{:?}", fake.object_keys());
    assert_eq!(fake.open_uploads(), 0);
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
