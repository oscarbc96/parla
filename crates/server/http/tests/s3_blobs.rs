//! The object-store blob store against an in-process S3 (`common/s3.rs`),
//! which recomputes every signature and body hash: path-style and
//! virtual-host addressing, prefix, multipart upload for large bodies,
//! ranged reads, delete and exists, the optional encryption header, and
//! client-side sealing on top.

use test_support as common;

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::http::Method;
use common::s3::FakeS3;
use futures_util::StreamExt;
use parla_server_ext::{DataKey, KeyError, KeyProvider};
use server_http::blob::{
    BlobBody, BlobCrypto, BlobError, BlobRead, BlobStore, S3BlobStore, S3Config,
};
use sha2::{Digest, Sha256};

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

fn sha(data: &[u8]) -> String {
    server_http::auth::tokens::hex(&Sha256::digest(data))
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

macro_rules! mt {
    ($(#[$m:meta])* async fn $n:ident() $b:block) => {
        // The synchronous trait methods block a worker while the store's own
        // runtime talks to the fake server, which needs another worker.
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        $(#[$m])*
        async fn $n() $b
    };
}

mt! { async fn every_operation_on_a_small_blob() {
    let fake = FakeS3::start().await;
    let store = S3BlobStore::new(fake.config(), None).unwrap();
    let put = store.put(chunks(b"hello object store", 4), 1 << 20, Some(18)).await.unwrap();
    assert_eq!(put.key, sha(b"hello object store"));
    assert_eq!(put.size, 18);
    assert_eq!(put.head, b"hello object store");
    // Finished blobs live under blobs/<first two>/<key>; nothing else is left.
    assert_eq!(fake.object_keys(), vec![format!("blobs/{}/{}", &put.key[..2], put.key)]);
    assert!(store.exists(&put.key).unwrap());
    let whole = store.get(&put.key, None).await.unwrap();
    assert_eq!((whole.total, whole.start, whole.end), (18, 0, 18));
    assert_eq!(read_all(whole).await, b"hello object store");
    let part = store.get(&put.key, Some((6, 12))).await.unwrap();
    assert_eq!((part.total, part.start, part.end), (18, 6, 12));
    assert_eq!(read_all(part).await, b"object");
    // Ranges clamp like the disk store's.
    let tail = store.get(&put.key, Some((10, 999))).await.unwrap();
    assert_eq!((tail.total, tail.start, tail.end), (18, 10, 18));
    assert_eq!(read_all(tail).await, b"ct store");
    let past = store.get(&put.key, Some((500, 600))).await.unwrap();
    assert_eq!((past.total, past.start, past.end), (18, 18, 18));
    assert!(read_all(past).await.is_empty());
    let empty = store.get(&put.key, Some((5, 5))).await.unwrap();
    assert_eq!((empty.start, empty.end), (5, 5));
    // The same bytes again: same key, still one object.
    let again = store.put(chunks(b"hello object store", 100), 1 << 20, None).await.unwrap();
    assert_eq!(again.key, put.key);
    assert_eq!(fake.object_keys().len(), 1);
    store.delete(&put.key).unwrap();
    assert!(!store.exists(&put.key).unwrap());
    assert!(matches!(store.get(&put.key, None).await, Err(BlobError::NotFound)));
    store.delete(&put.key).unwrap();
    assert!(matches!(store.exists("../x"), Err(BlobError::BadKey)));
    assert!(matches!(store.get("zz", None).await, Err(BlobError::BadKey)));
    let (ok, refused) = fake.verdicts();
    assert!(ok > 8);
    assert_eq!(refused, 0, "every request was signed correctly");
}}

mt! { async fn an_empty_blob() {
    let fake = FakeS3::start().await;
    let store = S3BlobStore::new(fake.config(), None).unwrap();
    let put = store.put(chunks(b"", 1), 10, Some(0)).await.unwrap();
    assert_eq!(put.key, sha(b""));
    let r = store.get(&put.key, None).await.unwrap();
    assert_eq!(r.total, 0);
    assert!(read_all(r).await.is_empty());
}}

mt! { async fn large_bodies_go_up_as_a_multipart_upload() {
    let part = 16 * 1024;
    let fake = FakeS3::start_with(false, part).await;
    let mut cfg = fake.config();
    cfg.part_size = part;
    let store = S3BlobStore::new(cfg, None).unwrap();
    for size in [3 * part + 123, 2 * part, part, part - 1] {
        let data = pseudo(size);
        // Awkward chunk sizes: parts do not line up with chunks.
        let put = store.put(chunks(&data, 5000), 1 << 30, Some(size as u64)).await.unwrap();
        assert_eq!(put.key, sha(&data));
        let key = format!("blobs/{}/{}", &put.key[..2], put.key);
        assert_eq!(fake.object(&key).as_deref(), Some(&data[..]));
        let r = store.get(&put.key, Some((part as u64 - 7, part as u64 + 9))).await.unwrap();
        assert_eq!(read_all(r).await, data[part - 7..(part + 9).min(size)]);
        let r = store.get(&put.key, None).await.unwrap();
        assert_eq!(read_all(r).await, data);
    }
    // Temporary objects and unfinished uploads are cleaned up.
    assert!(fake.object_keys().iter().all(|k| k.starts_with("blobs/")), "{:?}", fake.object_keys());
    assert_eq!(fake.open_uploads(), 0);
    let log = fake.requests().join("\n");
    assert!(log.contains("POST /parla-test/tmp/") && log.contains("?uploads"), "{log}");
    assert!(log.contains("partNumber=2"), "{log}");
    assert!(log.contains("uploadId="), "{log}");
    assert_eq!(fake.verdicts().1, 0);
}}

mt! { async fn a_refused_body_leaves_nothing_behind() {
    let part = 16 * 1024;
    let fake = FakeS3::start_with(false, part).await;
    let mut cfg = fake.config();
    cfg.part_size = part;
    let store = S3BlobStore::new(cfg, None).unwrap();
    let data = pseudo(5 * part);
    let r = store.put(chunks(&data, 1000), 2 * part as u64, None).await;
    assert!(matches!(r, Err(BlobError::TooLarge)));
    let r = store.put(chunks(&data, 1000), 1 << 30, Some(data.len() as u64 + 1)).await;
    assert!(matches!(r, Err(BlobError::SizeMismatch)));
    let r = store.put(chunks(&data, 1000), 1 << 30, Some(10)).await;
    assert!(matches!(r, Err(BlobError::TooLarge)));
    assert!(fake.object_keys().is_empty(), "{:?}", fake.object_keys());
    assert_eq!(fake.open_uploads(), 0, "unfinished uploads were aborted");
}}

mt! { async fn virtual_host_addressing_and_a_prefix() {
    let fake = FakeS3::start_with(true, 0).await;
    let mut cfg = fake.config();
    cfg.prefix = "parla/org1/".into();
    let store = S3BlobStore::new(cfg, None).unwrap();
    let put = store.put(chunks(b"vhost", 10), 100, None).await.unwrap();
    assert_eq!(fake.object_keys(), vec![format!("parla/org1/blobs/{}/{}", &put.key[..2], put.key)]);
    assert_eq!(read_all(store.get(&put.key, None).await.unwrap()).await, b"vhost");
    assert!(store.exists(&put.key).unwrap());
    // The bucket is in the host name, not in the path.
    assert!(fake.requests().iter().all(|r| r.contains(" /parla/org1/")), "{:?}", fake.requests());
    assert_eq!(fake.verdicts().1, 0);
}}

mt! { async fn the_encryption_header_is_sent_when_configured() {
    let part = 16 * 1024;
    let fake = FakeS3::start_with(false, part).await;
    let mut cfg = fake.config();
    cfg.part_size = part;
    cfg.sse = Some("AES256".into());
    let store = S3BlobStore::new(cfg, None).unwrap();
    store.put(chunks(b"small", 10), 100, None).await.unwrap();
    store.put(chunks(&pseudo(3 * part), 4000), 1 << 20, None).await.unwrap();
    let seen = fake.sse_values();
    // The small put, the multipart start and the copy.
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert!(seen.iter().all(|v| v == "AES256"));
    assert_eq!(fake.verdicts().1, 0);
    // Without it nothing is sent.
    let plain = FakeS3::start().await;
    S3BlobStore::new(plain.config(), None)
        .unwrap()
        .put(chunks(b"x", 1), 10, None)
        .await
        .unwrap();
    assert!(plain.sse_values().is_empty());
}}

mt! { async fn a_wrong_secret_is_refused_and_never_echoed() {
    let fake = FakeS3::start().await;
    let mut cfg = fake.config();
    cfg.secret_key = "not-the-secret-0123456789".into();
    let store = S3BlobStore::new(cfg, None).unwrap();
    let err = store.put(chunks(b"data", 4), 100, None).await.unwrap_err().to_string();
    assert!(err.contains("403") && err.contains("SignatureDoesNotMatch"), "{err}");
    assert!(!err.contains("not-the-secret"), "{err}");
    assert!(!format!("{:?}", fake.config()).contains(common::s3::SECRET));
    assert_eq!(fake.verdicts().1, 1);
    assert!(fake.object_keys().is_empty());
}}

mt! { async fn a_dead_endpoint_is_an_error_not_a_hang() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    drop(l);
    let mut cfg = S3Config::new(format!("http://{addr}"), "r", "b", "a", "s");
    cfg.request_timeout = std::time::Duration::from_secs(5);
    let store = S3BlobStore::new(cfg, None).unwrap();
    assert!(store.put(chunks(b"x", 1), 10, None).await.is_err());
    assert!(store.exists(&sha(b"x")).is_err());
}}

#[test]
fn bad_configuration_is_rejected_up_front() {
    let ok = || S3Config::new("https://objects.example.org", "r", "bucket", "a", "s");
    assert!(S3BlobStore::new(ok(), None).is_ok());
    for bad in [
        S3Config {
            endpoint: "ftp://x".into(),
            ..ok()
        },
        S3Config {
            endpoint: "not a url".into(),
            ..ok()
        },
        S3Config {
            bucket: "a/b".into(),
            ..ok()
        },
        S3Config {
            bucket: String::new(),
            ..ok()
        },
        S3Config {
            prefix: "no-slash".into(),
            ..ok()
        },
        S3Config {
            prefix: "/abs/".into(),
            ..ok()
        },
    ] {
        assert!(S3BlobStore::new(bad, None).is_err());
    }
    let shown = format!(
        "{:?}",
        S3Config::new("https://h", "r", "b", "ACCESSID", "SECRETVALUE")
    );
    assert!(
        !shown.contains("SECRETVALUE") && !shown.contains("ACCESSID"),
        "{shown}"
    );
}

/// Data keys that differ by `byte`.
pub struct Fixed(pub u8);

impl KeyProvider for Fixed {
    fn enabled(&self) -> bool {
        true
    }
    fn current(&self, _org: &str) -> Option<u32> {
        Some(1)
    }
    fn data_key(&self, _org: &str, id: u32, purpose: &str) -> Result<DataKey, KeyError> {
        if id != 1 {
            return Err(KeyError::UnknownKey(id));
        }
        let mut k = [self.0; 32];
        k[0] = purpose.len() as u8;
        Ok(DataKey::new(k))
    }
    fn stable_key(&self, _org: &str, _purpose: &str) -> Result<DataKey, KeyError> {
        Ok(DataKey::new([self.0.wrapping_add(6); 32]))
    }
}

mt! { async fn client_side_sealing_works_on_top_unchanged() {
    let part = 16 * 1024;
    let fake = FakeS3::start_with(false, part).await;
    let mut cfg = fake.config();
    cfg.part_size = part;
    let crypto = || BlobCrypto::new(Arc::new(Fixed(1)), "org_1");
    let store = S3BlobStore::new(cfg.clone(), crypto()).unwrap();
    for size in [11, part * 3 + 5, 200_000] {
        let data = pseudo(size);
        let put = store.put(chunks(&data, 7000), 1 << 30, Some(size as u64)).await.unwrap();
        assert_eq!(put.key, sha(&data), "the key names the plaintext");
        // The store holds ciphertext under a keyed name: neither the plaintext
        // nor the plain key name appears.
        let stored: Vec<(String, Vec<u8>)> = fake
            .object_keys()
            .into_iter()
            .map(|k| (k.clone(), fake.object(&k).unwrap()))
            .collect();
        assert!(stored.iter().all(|(k, v)| !k.contains(&put.key) && !v.windows(11).any(|w| data.len() >= 11 && w == &data[..11])));
        assert!(store.exists(&put.key).unwrap());
        assert_eq!(read_all(store.get(&put.key, None).await.unwrap()).await, data);
        // Ranges decrypt only what they cover.
        let (a, b) = (size as u64 / 3, (size as u64 / 3) * 2);
        let r = store.get(&put.key, Some((a, b))).await.unwrap();
        assert_eq!((r.total, r.start, r.end), (size as u64, a, b));
        assert_eq!(read_all(r).await, data[a as usize..b as usize]);
        store.delete(&put.key).unwrap();
        assert!(!store.exists(&put.key).unwrap());
        assert!(matches!(store.get(&put.key, None).await, Err(BlobError::NotFound)));
    }
    assert!(fake.object_keys().is_empty(), "{:?}", fake.object_keys());
    // A blob written before encryption was turned on stays readable.
    let plain = S3BlobStore::new(cfg.clone(), None).unwrap();
    let old = plain.put(chunks(b"older plain blob", 5), 100, None).await.unwrap();
    assert_eq!(read_all(store.get(&old.key, None).await.unwrap()).await, b"older plain blob");
    assert!(store.exists(&old.key).unwrap());
    // Another key cannot read sealed data.
    let sealed = store.put(chunks(b"for the owner only", 5), 100, None).await.unwrap();
    let other = S3BlobStore::new(cfg, BlobCrypto::new(Arc::new(Fixed(9)), "org_1")).unwrap();
    assert!(!other.exists(&sealed.key).unwrap());
    assert_eq!(fake.verdicts().1, 0);
}}

/// A store that sends nothing for this long is given up on, in these tests.
const LIMIT: Duration = Duration::from_secs(1);

/// [`FakeS3`]'s configuration with [`LIMIT`].
fn impatient(fake: &FakeS3) -> S3Config {
    let mut c = fake.config();
    c.request_timeout = LIMIT;
    c
}

/// Fails, instead of hanging, when `f` does not end.
async fn within<T>(what: &str, f: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), f)
        .await
        .unwrap_or_else(|_| panic!("{what} still waits"))
}

mt! { async fn a_body_that_stops_halfway_ends_with_an_error() {
    let fake = FakeS3::start().await;
    let store = S3BlobStore::new(impatient(&fake), None).unwrap();
    let data = pseudo(100_000);
    let key = store.put(chunks(&data, 9000), 1 << 20, None).await.unwrap().key;

    fake.halt(Method::GET);
    for range in [None, Some((10_000, 90_000))] {
        let from = range.map_or(0, |(a, _)| a as usize);
        let read = store.get(&key, range).await.unwrap();
        let expected = (read.end - read.start) as usize;
        let mut body = read.body;
        let mut got = vec![];
        let err = within("the read", async {
            loop {
                match body.next().await {
                    Some(Ok(b)) => got.extend_from_slice(&b),
                    Some(Err(e)) => break e,
                    None => panic!("a cut body ended as if it were whole"),
                }
            }
        })
        .await;
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut, "{err}");
        assert_eq!(got, data[from..from + expected / 2]);
        assert!(within("the end", body.next()).await.is_none());
        assert!(fake.all_closed().await, "the connection is still open");
    }

    // The store works again: so does the next read.
    fake.resume();
    assert_eq!(read_all(store.get(&key, None).await.unwrap()).await, data);
}}

mt! { async fn a_sealed_body_that_stops_halfway_ends_with_an_error() {
    let fake = FakeS3::start().await;
    let crypto = BlobCrypto::new(Arc::new(Fixed(1)), "org_1");
    let store = S3BlobStore::new(impatient(&fake), Some(crypto)).unwrap();
    let key = store.put(chunks(&pseudo(100_000), 9000), 1 << 20, None).await.unwrap().key;

    fake.halt(Method::GET);
    let got = within("the read", store.get(&key, None)).await;
    match got.err() {
        Some(BlobError::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::TimedOut, "{e}"),
        e => panic!("not a time limit: {e:?}"),
    }
    assert!(fake.all_closed().await, "the connection is still open");
}}

mt! { async fn an_upload_whose_answer_stops_halfway_ends_with_an_error() {
    let fake = FakeS3::start().await;
    let store = S3BlobStore::new(impatient(&fake), None).unwrap();
    fake.halt(Method::PUT);
    let put = within("the upload", store.put(chunks(b"hello", 5), 100, Some(5))).await;
    assert!(put.is_err(), "nobody said the upload was stored");
    assert!(fake.all_closed().await, "the connection is still open");
}}

mt! { async fn a_slow_body_that_keeps_moving_is_read_whole() {
    let fake = FakeS3::start().await;
    let store = S3BlobStore::new(impatient(&fake), None).unwrap();
    let data = pseudo(100_000);
    let key = store.put(chunks(&data, 9000), 1 << 20, None).await.unwrap().key;

    // Three times the limit in all, but never the limit without a byte.
    fake.slow(Method::GET, LIMIT * 3 / 10);
    let started = std::time::Instant::now();
    let got = within("the read", read_all(store.get(&key, None).await.unwrap())).await;
    assert_eq!(got, data);
    assert!(started.elapsed() > LIMIT * 2, "the store was not slow");
}}

mt! { async fn a_reader_slower_than_the_limit_still_gets_the_body() {
    let fake = FakeS3::start().await;
    let mut cfg = fake.config();
    // Enough for the fake to hash the object.
    cfg.request_timeout = LIMIT * 3;
    let store = S3BlobStore::new(cfg, None).unwrap();
    // More than the socket buffers hold, so the store waits for the reader.
    let data = pseudo(8 << 20);
    let key = store.put(chunks(&data, 1 << 20), 64 << 20, None).await.unwrap().key;
    let mut body = store.get(&key, None).await.unwrap().body;
    let mut got = body.next().await.unwrap().unwrap().to_vec();
    tokio::time::sleep(LIMIT * 4).await;
    while let Some(b) = within("the read", body.next()).await {
        got.extend_from_slice(&b.unwrap());
    }
    assert!(got == data, "{} of {} bytes", got.len(), data.len());
}}
