//! Exports and imports copy files while their PostgreSQL transaction is open
//! and runs no statement: the idle limit of the connection must not end them
//! (`PARLA_TEST_POSTGRES_URL`).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;
use server_http::archive::ExportOptions;
use server_http::archive::export::export;
use server_http::archive::import::{ImportOptions, import};
use server_http::blob::{BlobBody, BlobError, BlobPut, BlobRead, BlobStore, DiskBlobStore};
use server_http::store::{FileConfig, OpenOptions, SqlStorage, Storage};
use test_support as common;

use common::http::TestServer;
use common::pg::TempDb;

/// Longer than the idle limit the test database has.
const SLOW: Duration = Duration::from_millis(2500);

/// A blob store whose reads and writes take `delay_ms`.
struct SlowBlobs {
    inner: DiskBlobStore,
    delay_ms: AtomicU64,
}

impl SlowBlobs {
    fn slow(&self) {
        self.delay_ms
            .store(SLOW.as_millis() as u64, Ordering::SeqCst);
    }

    async fn wait(&self) {
        let ms = self.delay_ms.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

type Answer<'a, T> = std::pin::Pin<Box<dyn Future<Output = Result<T, BlobError>> + Send + 'a>>;

impl BlobStore for SlowBlobs {
    fn put<'a>(&'a self, body: BlobBody, max: u64, exact: Option<u64>) -> Answer<'a, BlobPut> {
        Box::pin(async move {
            self.wait().await;
            self.inner.put(body, max, exact).await
        })
    }

    fn get<'a>(&'a self, key: &'a str, range: Option<(u64, u64)>) -> Answer<'a, BlobRead> {
        Box::pin(async move {
            self.wait().await;
            self.inner.get(key, range).await
        })
    }

    fn delete(&self, key: &str) -> Result<(), BlobError> {
        self.inner.delete(key)
    }

    fn exists(&self, key: &str) -> Result<bool, BlobError> {
        self.inner.exists(key)
    }
}

/// An archive of the demo organisation with one attached file, in `dir`.
pub async fn archive(dir: &Path) {
    let srv = TestServer::start().await;
    let alice = srv.client("alice").await;
    let general = alice.conversation("general").await;
    let file = alice
        .upload("notes.txt", "text/plain", b"hello archive".to_vec())
        .await;
    alice
        .post_resp(
            &general.id,
            &json!({ "text": "a file", "files": [file.id] }),
        )
        .await
        .expect(201);
    export(srv.storage(), ExportOptions::default(), dir.to_owned())
        .await
        .expect("the source is exported");
}

/// An empty PostgreSQL organisation whose database ends a transaction that is
/// idle for a second.
fn destination(db: &TempDb, dir: &Path) -> (Arc<dyn Storage>, Arc<SlowBlobs>) {
    let cfg = db.cfg.clone();
    let name = db.name.clone();
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut c = cfg.connect().unwrap();
            c.batch_execute(&format!(
                "ALTER DATABASE {name} SET idle_in_transaction_session_timeout = '1s'"
            ))
            .unwrap();
        });
    });
    let storage = SqlStorage::open_pg(&db.cfg, OpenOptions::default()).unwrap();
    let blobs = Arc::new(SlowBlobs {
        inner: DiskBlobStore::open(dir).unwrap(),
        delay_ms: AtomicU64::new(0),
    });
    storage.create_org("Acme").unwrap();
    storage
        .configure_files(&FileConfig::default(), blobs.clone())
        .unwrap();
    (Arc::new(storage), blobs)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_outlasts_the_idle_limit_while_it_stores_files() {
    let Some(db) = TempDb::create() else { return };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    archive(&source).await;
    let (storage, blobs) = destination(&db, &dir.path().join("blobs"));
    blobs.slow();
    let done = import(
        storage,
        dir.path().to_owned(),
        source,
        ImportOptions::default(),
    )
    .await;
    assert!(done.is_ok(), "the import was cut: {:?}", done.err());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_outlasts_the_idle_limit_while_it_copies_files() {
    let Some(db) = TempDb::create() else { return };
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    archive(&source).await;
    let (storage, blobs) = destination(&db, &dir.path().join("blobs"));
    import(
        storage.clone(),
        dir.path().to_owned(),
        source,
        ImportOptions::default(),
    )
    .await
    .expect("the fast import");
    blobs.slow();
    let out = dir.path().join("out");
    let done = export(storage, ExportOptions::default(), out).await;
    assert!(done.is_ok(), "the export was cut: {:?}", done.err());
}
