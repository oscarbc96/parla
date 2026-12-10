//! An export is written straight into the blob store as a stream. No scratch
//! tar (and no per-entity files) is built under the data directory, an archive
//! larger than one buffer still imports back unchanged, archives never share a
//! blob with files, and expired archives go after their rows.

use test_support as common;

use axum::body::Bytes;
use common::http::{Client, TestServer};
use common::s3::FakeS3;
use futures_util::StreamExt;
use parla_server::blob::{BlobBody, BlobRead, DiskBlobStore, S3BlobStore};
use parla_server_ext::{BlobError, BlobPut, BlobStore, BoxFuture};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn parla(data: &Path, args: &[&str]) -> Run {
    let o = Command::new(env!("CARGO_BIN_EXE_parla-server"))
        .env_clear()
        .current_dir(data.parent().unwrap())
        .env("PARLA_SERVER_DATA_DIR", data)
        .env("PARLA_SERVER_PUBLIC_URL", "http://127.0.0.1:1")
        .args(args)
        .output()
        .expect("run parla-server");
    Run {
        code: o.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

async fn wait_done(c: &Client, path: &str) -> Value {
    for _ in 0..400 {
        let v = c.get(path).await.expect(200).json();
        match v["state"].as_str() {
            Some("done") => return v,
            Some("failed") => panic!("export failed: {v}"),
            _ => tokio::time::sleep(Duration::from_millis(25)).await,
        }
    }
    panic!("export did not finish");
}

fn pseudo(n: usize) -> Vec<u8> {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Every path below `root`, without following links; empty when `root` does
/// not exist.
fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_under(&p));
        } else {
            out.push(p);
        }
    }
    out
}

async fn export_large(srv: &TestServer) -> (String, Vec<u8>, String) {
    let alice = srv.client("alice").await;
    let ch = alice.create_channel("big", "channel", &[]).await;
    let data = pseudo(300 * 1024);
    let f = alice
        .upload("big.bin", "application/octet-stream", data.clone())
        .await;
    alice
        .post_with_files(&ch.id, "large archive", &[&f.id])
        .await
        .expect(201);
    let started = alice.post_json("/v1/admin/exports", &json!({})).await;
    started.expect(202);
    let id = started.json()["id"].as_str().unwrap().to_owned();
    let done = wait_done(&alice, &format!("/v1/admin/exports/{id}")).await;
    assert!(
        done["size"].as_u64().unwrap() > 64 * 1024,
        "the archive is larger than one buffer: {done}"
    );
    let link = alice
        .post_json(&format!("/v1/admin/exports/{id}/link"), &json!({}))
        .await
        .expect(200)
        .json();
    let dl = srv
        .stranger()
        .get(&link["url"].as_str().unwrap().replace(&srv.base, ""))
        .await;
    dl.expect(200);
    (ch.id, dl.body, id)
}

#[tokio::test]
async fn no_scratch_is_written_while_a_streamed_export_runs() {
    use std::sync::Arc;

    use parla_server::blob::DiskBlobStore;
    use parla_server_ext::{
        ArchiveWriter, BlobBody, BlobError, BlobPut, BlobRead, BlobStore, BoxFuture,
    };
    use tokio::sync::Notify;

    struct PausingStore {
        inner: DiskBlobStore,
        started: Arc<Notify>,
        go: Arc<Notify>,
    }

    struct PausingWriter<'a> {
        inner: Box<dyn ArchiveWriter<'a> + 'a>,
        started: Arc<Notify>,
        go: Arc<Notify>,
        paused: bool,
    }

    impl<'a> ArchiveWriter<'a> for PausingWriter<'a> {
        fn write<'b>(&'b mut self, chunk: &'b [u8]) -> BoxFuture<'b, Result<(), BlobError>> {
            Box::pin(async move {
                if !self.paused {
                    self.paused = true;
                    self.started.notify_one();
                    self.go.notified().await;
                }
                self.inner.write(chunk).await
            })
        }

        fn finish(self: Box<Self>) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
            let me = *self;
            me.inner.finish()
        }

        fn abort(self: Box<Self>) -> BoxFuture<'a, ()> {
            let me = *self;
            me.inner.abort()
        }
    }

    impl BlobStore for PausingStore {
        fn put<'a>(
            &'a self,
            body: BlobBody,
            max: u64,
            exact: Option<u64>,
        ) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
            self.inner.put(body, max, exact)
        }

        fn get<'a>(
            &'a self,
            key: &'a str,
            range: Option<(u64, u64)>,
        ) -> BoxFuture<'a, Result<BlobRead, BlobError>> {
            self.inner.get(key, range)
        }

        fn delete(&self, key: &str) -> Result<(), BlobError> {
            self.inner.delete(key)
        }

        fn exists(&self, key: &str) -> Result<bool, BlobError> {
            self.inner.exists(key)
        }

        fn put_archive<'a>(
            &'a self,
            key: &'a str,
            body: BlobBody,
            max: u64,
            exact: Option<u64>,
        ) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
            self.inner.put_archive(key, body, max, exact)
        }

        fn open_archive<'a>(
            &'a self,
            key: &'a str,
            max: u64,
        ) -> BoxFuture<'a, Result<Box<dyn ArchiveWriter<'a> + 'a>, BlobError>> {
            Box::pin(async move {
                let inner = self.inner.open_archive(key, max).await?;
                Ok(Box::new(PausingWriter {
                    inner,
                    started: self.started.clone(),
                    go: self.go.clone(),
                    paused: false,
                }) as Box<dyn ArchiveWriter<'a> + 'a>)
            })
        }

        fn get_archive<'a>(
            &'a self,
            key: &'a str,
            range: Option<(u64, u64)>,
        ) -> BoxFuture<'a, Result<BlobRead, BlobError>> {
            self.inner.get_archive(key, range)
        }

        fn delete_archive(&self, key: &str) -> Result<(), BlobError> {
            self.inner.delete_archive(key)
        }
    }

    let blobs = tempfile::tempdir().unwrap();
    let started = Arc::new(Notify::new());
    let go = Arc::new(Notify::new());
    let store = Arc::new(PausingStore {
        inner: DiskBlobStore::open(blobs.path()).unwrap(),
        started: started.clone(),
        go: go.clone(),
    });
    let srv =
        TestServer::start_built(|_| {}, move |b| b.blob_store(store as Arc<dyn BlobStore>)).await;
    let alice = srv.client("alice").await;
    let started_export = alice
        .post_json("/v1/admin/exports", &json!({ "no_files": true }))
        .await;
    started_export.expect(202);
    let id = started_export.json()["id"].as_str().unwrap().to_owned();

    tokio::time::timeout(Duration::from_secs(10), started.notified())
        .await
        .expect("the export never started writing");
    assert!(
        !srv.dir.path().join("exports").exists(),
        "an export directory exists during the run: {:?}",
        files_under(&srv.dir.path().join("exports"))
    );
    assert!(
        files_under(&srv.dir.path().join("tmp")).is_empty(),
        "a temporary file exists during the run: {:?}",
        files_under(&srv.dir.path().join("tmp"))
    );

    go.notify_one();
    wait_done(&alice, &format!("/v1/admin/exports/{id}")).await;
    assert!(files_under(&srv.dir.path().join("exports")).is_empty());
}

#[tokio::test]
async fn an_export_larger_than_one_chunk_lands_in_the_blob_store_and_imports_back() {
    let srv = TestServer::start().await;
    let (conv, archive, _id) = export_large(&srv).await;
    assert!(archive.len() > 300 * 1024, "{} bytes", archive.len());
    assert_eq!(&archive[257..262], b"ustar");

    // The job never stages a tar or an entity file under the data directory:
    // the blob store's own space is the only place a byte is written.
    assert!(
        !srv.dir.path().join("exports").exists(),
        "an export directory was created: {:?}",
        files_under(&srv.dir.path().join("exports"))
    );
    assert!(
        files_under(&srv.dir.path().join("tmp")).is_empty(),
        "a temporary file was left: {:?}",
        files_under(&srv.dir.path().join("tmp"))
    );

    if common::pg::sqlite_only("the archive importer runs on a SQLite data directory") {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let file = work.path().join("streamed.tar");
    std::fs::write(&file, &archive).unwrap();
    let dst_dir = work.path().join("dst");
    std::fs::create_dir_all(&dst_dir).unwrap();
    let r = parla(&dst_dir, &["import", file.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);

    let c = rusqlite::Connection::open(dst_dir.join("org.db")).unwrap();
    c.execute("UPDATE users SET deactivated = 0", []).unwrap();
    drop(c);
    let dst = {
        let p: PathBuf = dst_dir.clone();
        TestServer::start_with(common::http::Opts {
            tweak: Box::new(move |c| c.data_dir = p),
            ..common::http::Opts::default()
        })
        .await
    };
    let a = dst.client("alice").await;
    let h = a
        .get(&a.wpath(&format!("/conversations/{conv}/messages?limit=50")))
        .await
        .expect(200)
        .json();
    let with_file = h["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["text"] == "large archive")
        .expect("the message came back")
        .clone();
    let fid = with_file["files"][0]["id"].as_str().unwrap();
    let content = a.content_resp(fid, "", &[]).await;
    content.expect(200);
    assert_eq!(content.body, pseudo(300 * 1024), "the file came back whole");
}

fn chunks(data: &[u8], size: usize) -> BlobBody {
    let v: Vec<std::io::Result<Bytes>> = data
        .chunks(size.max(1))
        .map(|c| Ok(Bytes::copy_from_slice(c)))
        .collect();
    Box::pin(futures_util::stream::iter(v))
}

async fn read_all(r: BlobRead) -> Vec<u8> {
    let mut out = vec![];
    let mut b = r.body;
    while let Some(c) = b.next().await {
        out.extend_from_slice(&c.unwrap());
    }
    out
}

fn archive_key(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

/// The streaming writer sends an archive's bytes as parts to its final
/// name while they are produced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_streamed_archive_uploads_parts_to_its_final_name() {
    let fake = FakeS3::start_limited(false, 0, 20 * 1024, 8).await;
    let mut cfg = fake.config();
    cfg.part_size = 1024;
    cfg.max_parts = 8;
    let store = S3BlobStore::new(cfg, None).unwrap();
    let data = pseudo(30 * 1024);
    let key = archive_key(8);

    let mut writer = store.open_archive(&key, 60 * 1024).await.unwrap();
    for chunk in data.chunks(700) {
        writer.write(chunk).await.unwrap();
    }
    let put = writer.finish().await.unwrap();
    assert_eq!(put.key, key);
    assert_eq!(put.size, data.len() as u64);
    assert_eq!(put.head, data[..parla_server_ext::HEAD_BYTES]);
    assert_eq!(fake.open_uploads(), 0);
    assert_eq!(
        fake.object(&format!("archives/{key}")).as_deref(),
        Some(&data[..]),
        "written at the final name"
    );
    assert!(
        fake.object_keys().iter().all(|k| !k.starts_with("tmp/")),
        "no temporary object: {:?}",
        fake.object_keys()
    );
    let parts = fake
        .requests()
        .iter()
        .filter(|r| r.contains("partNumber=") && r.contains("/archives/"))
        .count();
    assert!((1..=8).contains(&parts), "{parts} parts");
    let got = store.get_archive(&key, None).await.unwrap();
    assert_eq!(read_all(got).await, data);
    store.delete_archive(&key).unwrap();
    assert!(fake.object(&format!("archives/{key}")).is_none());
}

/// A writer refused for size leaves no upload behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_streamed_archive_over_its_limit_is_aborted() {
    let fake = FakeS3::start_limited(false, 0, 20 * 1024, 8).await;
    let mut cfg = fake.config();
    cfg.part_size = 1024;
    cfg.max_parts = 8;
    let store = S3BlobStore::new(cfg, None).unwrap();
    let key = archive_key(6);
    let mut writer = store.open_archive(&key, 2048).await.unwrap();
    let err = writer.write(&pseudo(4096)).await.unwrap_err();
    assert!(matches!(err, BlobError::TooLarge), "{err:?}");
    writer.abort().await;
    assert_eq!(fake.open_uploads(), 0);
    assert!(fake.object(&format!("archives/{key}")).is_none());
    assert!(store.get_archive(&key, None).await.is_err());
}

// The multi-thread flavour: the store's synchronous methods block a worker
// while its own runtime talks to the fake server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_archive_completes_at_its_final_name_within_the_part_limit() {
    // A store that copies at most 20 KiB and takes at most 8 parts.
    let fake = FakeS3::start_limited(false, 0, 20 * 1024, 8).await;
    let mut cfg = fake.config();
    cfg.part_size = 1024;
    cfg.max_parts = 8;
    let store = S3BlobStore::new(cfg, None).unwrap();
    let data = pseudo(30 * 1024);

    // The content-addressed path cannot hold it: the copy is refused.
    let refused = store
        .put(chunks(&data, 700), 1 << 20, Some(data.len() as u64))
        .await;
    assert!(refused.is_err(), "the temporary copy is limited");

    let key = archive_key(7);
    let put = store
        .put_archive(&key, chunks(&data, 700), 1 << 20, Some(data.len() as u64))
        .await
        .unwrap();
    assert_eq!(put.key, key);
    assert_eq!(put.size, data.len() as u64);
    assert_eq!(fake.open_uploads(), 0);
    assert_eq!(
        fake.object(&format!("archives/{key}")).as_deref(),
        Some(&data[..]),
        "written at the final name"
    );
    assert!(
        fake.object_keys().iter().all(|k| !k.starts_with("tmp/")),
        "no temporary object: {:?}",
        fake.object_keys()
    );
    let parts = fake
        .requests()
        .iter()
        .filter(|r| r.contains("partNumber=") && r.contains("/archives/"))
        .count();
    assert!(parts <= 8, "{parts} parts");
    let got = store.get_archive(&key, None).await.unwrap();
    assert_eq!(read_all(got).await, data);
    store.delete_archive(&key).unwrap();
    assert!(fake.object(&format!("archives/{key}")).is_none());
}

#[tokio::test]
async fn an_archive_and_a_file_with_the_same_bytes_do_not_share_a_blob() {
    let dir = tempfile::tempdir().unwrap();
    let store = DiskBlobStore::open(dir.path()).unwrap();
    let data = pseudo(4096);
    let file = store.put(chunks(&data, 512), 1 << 20, None).await.unwrap();
    let key = archive_key(9);
    store
        .put_archive(&key, chunks(&data, 512), 1 << 20, Some(4096))
        .await
        .unwrap();
    assert_ne!(file.key, key);
    // Removing the archive leaves the file, and the other way round.
    store.delete_archive(&key).unwrap();
    assert_eq!(
        read_all(store.get(&file.key, None).await.unwrap()).await,
        data
    );
    store
        .put_archive(&key, chunks(&data, 512), 1 << 20, Some(4096))
        .await
        .unwrap();
    store.delete(&file.key).unwrap();
    assert_eq!(
        read_all(store.get_archive(&key, None).await.unwrap()).await,
        data
    );
    assert!(store.get_archive(&archive_key(1), None).await.is_err());
    assert!(matches!(
        store.get_archive("../x", None).await,
        Err(BlobError::BadKey)
    ));
}

/// A disk store that notes, when an archive is deleted, whether the row that
/// named it was still visible to a second connection (that is, not yet
/// committed away).
struct Spy {
    inner: DiskBlobStore,
    db: std::sync::OnceLock<PathBuf>,
    seen: Mutex<BTreeMap<String, bool>>,
}

impl BlobStore for Spy {
    fn put<'a>(
        &'a self,
        body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        self.inner.put(body, max, exact)
    }
    fn get<'a>(
        &'a self,
        key: &'a str,
        range: Option<(u64, u64)>,
    ) -> BoxFuture<'a, Result<BlobRead, BlobError>> {
        self.inner.get(key, range)
    }
    fn delete(&self, key: &str) -> Result<(), BlobError> {
        self.inner.delete(key)
    }
    fn exists(&self, key: &str) -> Result<bool, BlobError> {
        self.inner.exists(key)
    }
    fn put_archive<'a>(
        &'a self,
        key: &'a str,
        body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        self.inner.put_archive(key, body, max, exact)
    }
    fn get_archive<'a>(
        &'a self,
        key: &'a str,
        range: Option<(u64, u64)>,
    ) -> BoxFuture<'a, Result<BlobRead, BlobError>> {
        self.inner.get_archive(key, range)
    }
    fn delete_archive(&self, key: &str) -> Result<(), BlobError> {
        let c = rusqlite::Connection::open_with_flags(
            self.db.get().expect("database path set"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let rows: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM export_jobs WHERE path = ?1",
                [format!("archive:{key}")],
                |r| r.get(0),
            )
            .unwrap();
        self.seen.lock().unwrap().insert(key.to_owned(), rows > 0);
        self.inner.delete_archive(key)
    }
}

#[tokio::test]
async fn expired_archives_are_deleted_after_their_rows_are_committed() {
    if common::pg::sqlite_only("it reads the SQLite file") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let spy = Arc::new(Spy {
        inner: DiskBlobStore::open(dir.path().join("spy")).unwrap(),
        db: std::sync::OnceLock::new(),
        seen: Mutex::default(),
    });
    let spy2 = spy.clone();
    let srv = common::http::TestServer::start_built(
        |_| {},
        move |b| b.blob_store(spy2 as Arc<dyn BlobStore>),
    )
    .await;
    let db = srv.dir.path().join("org.db");
    spy.db.set(db.clone()).unwrap();
    let key = archive_key(3);
    spy.inner
        .put_archive(&key, chunks(b"old archive", 4), 1 << 20, Some(11))
        .await
        .unwrap();
    let c = rusqlite::Connection::open(&db).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let alice: String = c
        .query_row("SELECT id FROM users WHERE handle = 'alice'", [], |r| {
            r.get(0)
        })
        .unwrap();
    c.execute(
        "INSERT INTO export_jobs (id, requester, scope, state, created, finished, path) \
         VALUES ('old', ?1, 'admin', 'done', 1, 1, ?2)",
        rusqlite::params![alice, format!("archive:{key}")],
    )
    .unwrap();
    c.execute(
        "INSERT INTO export_jobs (id, requester, scope, options_json, state, created) \
         VALUES ('new', ?1, 'admin', '{\"no_files\":true}', 'queued', 2)",
        [&alice],
    )
    .unwrap();
    drop(c);
    let org = srv.state.resolver.resolve(None, "/").expect("org");
    parla_server::archive::job::run(&srv.state, &org, &serde_json::json!({ "id": "new" }))
        .await
        .unwrap();
    let seen = spy.seen.lock().unwrap().clone();
    assert_eq!(
        seen.get(&key),
        Some(&false),
        "deleted after the commit: {seen:?}"
    );
    assert!(
        spy.inner.get_archive(&key, None).await.is_err(),
        "blob gone"
    );
}
