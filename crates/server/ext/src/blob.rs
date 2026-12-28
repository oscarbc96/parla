//! The `BlobStore` seam: content-addressed bytes (spec 7, 11).
//!
//! Keys are SHA-256 digests of the plaintext in lower-case hex, produced by
//! the store itself. No path or key ever comes from a request.

use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Bytes;
use futures_util::Stream;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::BoxFuture;

/// Request or response body stream chunks.
pub type BlobBody = Pin<Box<dyn Stream<Item = Result<Bytes, io::Error>> + Send>>;

/// Bytes kept from the start of a blob for type sniffing and previews.
pub const HEAD_BYTES: usize = 8192;

#[derive(Debug, thiserror::Error)]
pub enum BlobError {
    /// More bytes arrived than the store was told to accept.
    #[error("the body is larger than allowed")]
    TooLarge,
    /// Fewer bytes arrived than declared.
    #[error("the body is shorter than declared")]
    SizeMismatch,
    #[error("no such blob")]
    NotFound,
    /// The store answered that the object is not there without saying whether
    /// the bucket or the file is missing (a 404 with no error code).
    #[error("the object store did not say whether the blob is missing")]
    Uncertain,
    #[error("invalid blob key")]
    BadKey,
    #[error("blob store i/o: {0}")]
    Io(#[from] io::Error),
}

/// What [`BlobStore::put`] learnt while storing.
#[derive(Clone, Debug)]
pub struct BlobPut {
    /// The key: SHA-256 of the content, lower-case hex.
    pub key: String,
    pub size: u64,
    /// The first [`HEAD_BYTES`] bytes (fewer for a small blob).
    pub head: Vec<u8>,
}

/// A readable blob (or a range of it).
pub struct BlobRead {
    /// The blob's full (plaintext) size.
    pub total: u64,
    /// First byte of `body`.
    pub start: u64,
    /// One past the last byte of `body`.
    pub end: u64,
    pub body: BlobBody,
}

/// A sequential writer for one archive. [`BlobStore::open_archive`] returns
/// one when the store can write a body that is still being produced, so no
/// complete archive is assembled anywhere first.
pub trait ArchiveWriter<'a>: Send {
    /// Appends a chunk. Refuses bytes beyond the limit the writer was opened
    /// with; the writer stays usable only for reporting the error.
    fn write<'b>(&'b mut self, chunk: &'b [u8]) -> BoxFuture<'b, Result<(), BlobError>>;

    /// Completes the archive: it becomes visible under its key and what was
    /// stored is returned.
    fn finish(self: Box<Self>) -> BoxFuture<'a, Result<BlobPut, BlobError>>;

    /// Discards a partial archive. Never fails in a way the caller must
    /// handle; call it instead of `finish` when the producer failed.
    fn abort(self: Box<Self>) -> BoxFuture<'a, ()>;
}

/// Content-addressed byte storage. `put` and `get` stream, so memory use per
/// request does not depend on the blob's size. `delete` and `exists` are quick
/// and blocking; the server calls them from its blocking pool.
pub trait BlobStore: Send + Sync + 'static {
    /// Stores a stream. Refuses more than `max` bytes, and when `exact` is
    /// set anything but exactly that many. The key is the content's SHA-256.
    /// Writing is atomic: nothing is visible under the key until complete.
    fn put<'a>(
        &'a self,
        body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> BoxFuture<'a, Result<BlobPut, BlobError>>;

    /// Reads `range` (`start..end`, clamped to the blob) or the whole blob.
    fn get<'a>(
        &'a self,
        key: &'a str,
        range: Option<(u64, u64)>,
    ) -> BoxFuture<'a, Result<BlobRead, BlobError>>;

    /// Removes a blob; a missing one is not an error.
    fn delete(&self, key: &str) -> Result<(), BlobError>;

    fn exists(&self, key: &str) -> Result<bool, BlobError>;

    /// Stores an export archive under `key`, a name the caller chose (64
    /// lower-case hex digits) in a space of its own: archives never share a
    /// name with a file, so removing one cannot remove the other. Limits as
    /// for [`put`](Self::put). A large body may be written straight to its
    /// final name. The default refuses.
    fn put_archive<'a>(
        &'a self,
        key: &'a str,
        body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        let _ = (key, body, max, exact);
        Box::pin(async { Err(unsupported_archives()) })
    }

    /// Starts writing an archive of unknown length under `key`, a name the
    /// caller chose (64 lower-case hex digits) in the archive space. `max`
    /// bounds the body. The archive appears under `key` only once the writer
    /// finishes. The default spools to a bounded temp file outside the data
    /// directory and then calls [`put_archive`](Self::put_archive); stores
    /// that can upload while the bytes are produced override it.
    fn open_archive<'a>(
        &'a self,
        key: &'a str,
        max: u64,
    ) -> BoxFuture<'a, Result<Box<dyn ArchiveWriter<'a> + 'a>, BlobError>> {
        Box::pin(async move {
            let writer = TempArchive::<Self>::open(self, key, max).await?;
            Ok(Box::new(writer) as Box<dyn ArchiveWriter<'a> + 'a>)
        })
    }

    /// Reads an archive stored by [`put_archive`](Self::put_archive).
    fn get_archive<'a>(
        &'a self,
        key: &'a str,
        range: Option<(u64, u64)>,
    ) -> BoxFuture<'a, Result<BlobRead, BlobError>> {
        let _ = (key, range);
        Box::pin(async { Err(unsupported_archives()) })
    }

    /// Removes an archive; a missing one is not an error.
    fn delete_archive(&self, key: &str) -> Result<(), BlobError> {
        let _ = key;
        Err(unsupported_archives())
    }
}

fn unsupported_archives() -> BlobError {
    BlobError::Io(io::Error::new(
        io::ErrorKind::Unsupported,
        "this blob store does not keep export archives",
    ))
}

fn valid_archive_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The default archive writer: a temp file in the operating system's temp
/// directory, fed in chunks, handed to [`BlobStore::put_archive`] at the end.
/// A store that can upload as it goes overrides
/// [`BlobStore::open_archive`].
struct TempArchive<'a, S: BlobStore + ?Sized> {
    store: &'a S,
    key: String,
    max: u64,
    path: PathBuf,
    file: tokio::fs::File,
    size: u64,
}

impl<'a, S: BlobStore + ?Sized> TempArchive<'a, S> {
    async fn open(store: &'a S, key: &str, max: u64) -> Result<Self, BlobError> {
        if !valid_archive_key(key) {
            return Err(BlobError::BadKey);
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("parla-archive-{}-{n}.part", std::process::id()));
            let mut opts = tokio::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            opts.mode(0o600);
            match opts.open(&path).await {
                Ok(file) => {
                    return Ok(Self {
                        store,
                        key: key.to_owned(),
                        max,
                        path,
                        file,
                        size: 0,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }

    async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), BlobError> {
        self.size += chunk.len() as u64;
        if self.size > self.max {
            return Err(BlobError::TooLarge);
        }
        self.file.write_all(chunk).await?;
        Ok(())
    }
}

impl<'a, S: BlobStore + ?Sized> ArchiveWriter<'a> for TempArchive<'a, S> {
    fn write<'b>(&'b mut self, chunk: &'b [u8]) -> BoxFuture<'b, Result<(), BlobError>> {
        Box::pin(self.write_chunk(chunk))
    }

    fn finish(self: Box<Self>) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        Box::pin(async move {
            let Self {
                store,
                key,
                max,
                path,
                mut file,
                size,
            } = *self;
            let result = async {
                file.flush().await?;
                file.sync_all().await?;
                file.seek(io::SeekFrom::Start(0)).await?;
                let body: BlobBody =
                    Box::pin(futures_util::stream::unfold(file, |mut f| async move {
                        let mut buf = vec![0u8; 64 * 1024];
                        match f.read(&mut buf).await {
                            Ok(0) => None,
                            Ok(n) => {
                                buf.truncate(n);
                                Some((Ok(Bytes::from(buf)), f))
                            }
                            Err(e) => Some((Err(e), f)),
                        }
                    }));
                store.put_archive(&key, body, max, Some(size)).await
            }
            .await;
            let _ = tokio::fs::remove_file(&path).await;
            result
        })
    }

    fn abort(self: Box<Self>) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let path = self.path.clone();
            drop(self.file);
            let _ = tokio::fs::remove_file(path).await;
        })
    }
}
