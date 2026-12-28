//! Blob storage (spec 5.1, 7): content-addressed bytes behind the
//! [`BlobStore`] trait (defined in `parla_server_ext`), with a directory
//! implementation for single mode.
//!
//! Keys are SHA-256 digests of the plaintext in lower-case hex, produced by
//! the store itself. No path or key ever comes from a request: callers hold
//! keys read from the database, and the disk store still refuses anything
//! that is not 64 hex digits.
//!
//! With encryption at rest the disk store writes files encrypted
//! by [`seal`] under a keyed file name; files written before encryption was
//! turned on stay readable under their plain name.

pub mod media;
pub mod s3;
pub mod seal;
pub mod sigv4;

use std::io;
use std::path::{Path, PathBuf};

use axum::body::Bytes;
use futures_util::StreamExt;
use parla_server_ext::BoxFuture;
pub use parla_server_ext::{
    ArchiveWriter, BlobBody, BlobError, BlobPut, BlobRead, BlobStore, HEAD_BYTES,
};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

pub use s3::{BlobsConfig, S3BlobStore, S3Config};
pub use seal::BlobCrypto;

/// Wraps bytes as a one-chunk body.
pub fn body_of(bytes: Vec<u8>) -> BlobBody {
    Box::pin(futures_util::stream::once(
        async move { Ok(Bytes::from(bytes)) },
    ))
}

/// Reads at most `max` bytes of a blob into memory (thumbnailing, header
/// parsing); `TooLarge` when the blob is bigger.
pub async fn read_bounded(
    store: &dyn BlobStore,
    key: &str,
    max: u64,
) -> Result<Vec<u8>, BlobError> {
    let r = store.get(key, None).await?;
    if r.total > max {
        return Err(BlobError::TooLarge);
    }
    let mut out = Vec::with_capacity(r.total as usize);
    let mut body = r.body;
    while let Some(chunk) = body.next().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

/// A directory tree `root/blobs/ab/<name>` with temporary files in
/// `root/tmp`. Never follows symbolic links. Without a [`BlobCrypto`] the
/// name is the key; with one, new files are encrypted and named by a keyed
/// hash of the key.
pub struct DiskBlobStore {
    blobs: PathBuf,
    /// Export archives, apart from the content-addressed blobs.
    archives: PathBuf,
    tmp: PathBuf,
    crypto: Option<BlobCrypto>,
}

const CHUNK: usize = 64 * 1024;

fn valid_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_plain_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn is_plain_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
}

/// Whether `p` is a plain file; a missing path is `false`, any other error is
/// reported (an unreadable or unmounted folder is not a missing file).
fn plain_file_or_err(p: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(p) {
        Ok(m) => Ok(m.is_file()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

/// What a directory of blobs holds, by header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Census {
    pub encrypted: u64,
    pub plain: u64,
}

impl DiskBlobStore {
    /// Creates directories under `root` and clears leftovers of interrupted
    /// uploads. Files are stored as they are.
    pub fn open(root: impl AsRef<Path>) -> io::Result<Self> {
        Self::open_with(root, None)
    }

    /// [`open`](Self::open) with encryption at rest for new files.
    pub fn open_encrypted(root: impl AsRef<Path>, crypto: Option<BlobCrypto>) -> io::Result<Self> {
        Self::open_with(root, crypto)
    }

    fn open_with(root: impl AsRef<Path>, crypto: Option<BlobCrypto>) -> io::Result<Self> {
        let root = root.as_ref();
        let (blobs, tmp) = (root.join("blobs"), root.join("tmp"));
        let archives = root.join("archives");
        for d in [&blobs, &tmp, &archives] {
            std::fs::create_dir_all(d)?;
            if !is_plain_dir(d) {
                return Err(io::Error::other("blob directory is a symbolic link"));
            }
        }
        for e in std::fs::read_dir(&tmp)?.flatten() {
            if is_plain_file(&e.path()) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        // A streamed archive that was interrupted leaves a partial file in
        // the archive space; it was never visible under its key.
        for e in std::fs::read_dir(&archives)?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.contains(".part-") && is_plain_file(&e.path()) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        Ok(Self {
            blobs,
            archives,
            tmp,
            crypto,
        })
    }

    /// The blob folder must still be there: an unmounted volume is not an
    /// empty store.
    fn check_present(&self) -> Result<(), BlobError> {
        match std::fs::symlink_metadata(&self.blobs) {
            Ok(m) if m.is_dir() => Ok(()),
            Ok(_) => Err(io::Error::other("the blob directory is not a directory").into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Err(io::Error::other("the blob directory is missing").into())
            }
            Err(e) => Err(e.into()),
        }
    }

    /// The directory and file of the plain (unencrypted) name of `key`.
    fn plain_path(&self, key: &str) -> Result<(PathBuf, PathBuf), BlobError> {
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        let dir = self.blobs.join(&key[..2]);
        let file = dir.join(key);
        Ok((dir, file))
    }

    /// The directory and file where `key` is stored now: the keyed name when
    /// encrypting, the plain name otherwise.
    fn path_of(&self, key: &str) -> Result<(PathBuf, PathBuf), BlobError> {
        let Some(c) = &self.crypto else {
            return self.plain_path(key);
        };
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        let name = c.name_of(key)?;
        let dir = self.blobs.join(&name[..2]);
        let file = dir.join(&name);
        Ok((dir, file))
    }

    /// Counts the files under `root` by header, without any key.
    pub fn census(root: impl AsRef<Path>) -> io::Result<Census> {
        let mut out = Census::default();
        let blobs = root.as_ref().join("blobs");
        let Ok(shards) = std::fs::read_dir(&blobs) else {
            return Ok(out);
        };
        for shard in shards.flatten() {
            if !is_plain_dir(&shard.path()) {
                continue;
            }
            for f in std::fs::read_dir(shard.path())?.flatten() {
                if !is_plain_file(&f.path()) {
                    continue;
                }
                let mut head = [0u8; 8];
                let n = std::fs::File::open(f.path())
                    .and_then(|mut h| io::Read::read(&mut h, &mut head))
                    .unwrap_or(0);
                if seal::is_encrypted(&head[..n]) {
                    out.encrypted += 1;
                } else {
                    out.plain += 1;
                }
            }
        }
        Ok(out)
    }

    /// Encrypts every plain file in place (a new keyed file, then the plain
    /// one is removed). Used by `admin rotate-key` after encryption was
    /// turned on. Returns how many files were converted; files whose content
    /// does not match their name are left alone.
    pub fn encrypt_plain(&self) -> io::Result<u64> {
        let Some(crypto) = &self.crypto else {
            return Ok(0);
        };
        let mut done = 0;
        for shard in std::fs::read_dir(&self.blobs)?.flatten() {
            if !is_plain_dir(&shard.path()) {
                continue;
            }
            for f in std::fs::read_dir(shard.path())?.flatten() {
                let name = f.file_name().to_string_lossy().into_owned();
                let src = f.path();
                if !valid_key(&name) || !is_plain_file(&src) {
                    continue;
                }
                let (dir, dest) = self.path_of(&name).map_err(io::Error::other)?;
                if !is_plain_file(&dest) {
                    let tmp = self.tmp.join(uuid::Uuid::now_v7().simple().to_string());
                    let mut enc = crypto.encryptor().map_err(io::Error::other)?;
                    let ok = (|| -> io::Result<bool> {
                        let mut input = std::fs::File::open(&src)?;
                        let mut out = std::fs::File::create_new(&tmp)?;
                        io::Write::write_all(&mut out, enc.header())?;
                        let mut hasher = Sha256::new();
                        let mut buf = vec![0u8; CHUNK];
                        loop {
                            let n = io::Read::read(&mut input, &mut buf)?;
                            if n == 0 {
                                break;
                            }
                            hasher.update(&buf[..n]);
                            io::Write::write_all(&mut out, &enc.push(&buf[..n]))?;
                        }
                        io::Write::write_all(&mut out, &enc.finish())?;
                        out.sync_all()?;
                        Ok(crate::auth::tokens::hex(&hasher.finalize()) == name)
                    })();
                    match ok {
                        Ok(true) => {
                            std::fs::create_dir_all(&dir)?;
                            std::fs::rename(&tmp, &dest)?;
                        }
                        Ok(false) | Err(_) => {
                            let _ = std::fs::remove_file(&tmp);
                            continue;
                        }
                    }
                }
                std::fs::remove_file(&src)?;
                done += 1;
            }
        }
        Ok(done)
    }

    async fn get_plain(
        &self,
        path: PathBuf,
        range: Option<(u64, u64)>,
    ) -> Result<BlobRead, BlobError> {
        let mut f = tokio::fs::File::open(&path).await.map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                BlobError::NotFound
            } else {
                BlobError::Io(e)
            }
        })?;
        let total = f.metadata().await?.len();
        let (start, end) = match range {
            Some((s, e)) => (s.min(total), e.min(total)),
            None => (0, total),
        };
        let end = end.max(start);
        if start > 0 {
            f.seek(io::SeekFrom::Start(start)).await?;
        }
        let body = futures_util::stream::unfold((f, end - start), |(mut f, left)| async move {
            if left == 0 {
                return None;
            }
            let mut buf = vec![0u8; CHUNK.min(left as usize)];
            match f.read(&mut buf).await {
                Ok(0) => Some((Err(io::Error::from(io::ErrorKind::UnexpectedEof)), (f, 0))),
                Ok(n) => {
                    buf.truncate(n);
                    Some((Ok(Bytes::from(buf)), (f, left - n as u64)))
                }
                Err(e) => Some((Err(e), (f, 0))),
            }
        });
        Ok(BlobRead {
            total,
            start,
            end,
            body: Box::pin(body),
        })
    }

    async fn get_sealed(
        &self,
        crypto: &BlobCrypto,
        path: PathBuf,
        range: Option<(u64, u64)>,
    ) -> Result<BlobRead, BlobError> {
        let mut f = tokio::fs::File::open(&path).await.map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                BlobError::NotFound
            } else {
                BlobError::Io(e)
            }
        })?;
        let file_len = f.metadata().await?.len();
        let mut header = [0u8; seal::HEADER_LEN];
        f.read_exact(&mut header)
            .await
            .map_err(|_| BlobError::Io(invalid("truncated encrypted blob")))?;
        let dec = crypto.decryptor(&header)?;
        let total = dec.plain_len(file_len)?;
        let (start, end) = match range {
            Some((s, e)) => (s.min(total), e.min(total)),
            None => (0, total),
        };
        let end = end.max(start);
        let chunk = dec.chunk();
        let mut reader = SealedReader {
            f,
            dec,
            file_len,
            index: start / chunk,
            skip: (start % chunk) as usize,
            left: end - start,
            positioned: false,
        };
        // The first chunk is decrypted before answering, so a wrong key or a
        // damaged file is an error here and not a truncated download.
        let first = reader.next().await;
        let (first, reader) = match first {
            Some(Err(e)) => return Err(BlobError::Io(e)),
            other => (other, reader),
        };
        let rest = futures_util::stream::unfold(reader, |mut r| async move {
            r.next().await.map(|item| (item, r))
        });
        let body = futures_util::stream::iter(first).chain(rest);
        Ok(BlobRead {
            total,
            start,
            end,
            body: Box::pin(body),
        })
    }
}

/// Decrypts the chunks a range covers, one at a time.
struct SealedReader {
    f: tokio::fs::File,
    dec: seal::Decryptor,
    file_len: u64,
    index: u64,
    skip: usize,
    left: u64,
    positioned: bool,
}

impl SealedReader {
    async fn next(&mut self) -> Option<io::Result<Bytes>> {
        if self.left == 0 {
            return None;
        }
        let r = self.step().await;
        if r.is_err() {
            self.left = 0;
        }
        Some(r)
    }

    async fn step(&mut self) -> io::Result<Bytes> {
        let (off, len, last) = self
            .dec
            .locate(self.index, self.file_len)
            .map_err(|_| invalid("damaged encrypted blob"))?;
        if !self.positioned {
            self.f.seek(io::SeekFrom::Start(off)).await?;
            self.positioned = true;
        }
        let mut ct = vec![0u8; len];
        self.f.read_exact(&mut ct).await?;
        let plain = self
            .dec
            .open(self.index, last, &ct)
            .map_err(|_| invalid("an encrypted blob failed authentication"))?;
        let from = self.skip.min(plain.len());
        let take = ((plain.len() - from) as u64).min(self.left) as usize;
        self.skip = 0;
        self.index += 1;
        self.left -= take as u64;
        if take == 0 && self.left > 0 {
            return Err(invalid("damaged encrypted blob"));
        }
        Ok(Bytes::from(plain[from..from + take].to_vec()))
    }
}

impl DiskBlobStore {
    /// Streams `body` into a temporary file, hashing it: the file, the
    /// content's SHA-256, its size and its first bytes.
    async fn write_tmp(
        &self,
        mut body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> Result<(PathBuf, String, u64, Vec<u8>), BlobError> {
        let mut enc = self.crypto.as_ref().map(|c| c.encryptor()).transpose()?;
        let tmp_path = self.tmp.join(uuid::Uuid::now_v7().simple().to_string());
        let mut f = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .await?;
        let result: Result<(String, u64, Vec<u8>), BlobError> = async {
            if let Some(e) = &enc {
                f.write_all(e.header()).await?;
            }
            let mut hasher = Sha256::new();
            let mut size = 0u64;
            let mut head = Vec::new();
            while let Some(chunk) = body.next().await {
                let chunk = chunk?;
                size += chunk.len() as u64;
                if size > max || exact.is_some_and(|e| size > e) {
                    return Err(BlobError::TooLarge);
                }
                if head.len() < HEAD_BYTES {
                    let take = (HEAD_BYTES - head.len()).min(chunk.len());
                    head.extend_from_slice(&chunk[..take]);
                }
                hasher.update(&chunk);
                match &mut enc {
                    Some(e) => f.write_all(&e.push(&chunk)).await?,
                    None => f.write_all(&chunk).await?,
                }
            }
            if exact.is_some_and(|e| size != e) {
                return Err(BlobError::SizeMismatch);
            }
            if let Some(e) = enc.take() {
                f.write_all(&e.finish()).await?;
            }
            f.flush().await?;
            f.sync_all().await?;
            Ok((crate::auth::tokens::hex(&hasher.finalize()), size, head))
        }
        .await;
        drop(f);
        match result {
            Ok((key, size, head)) => Ok((tmp_path, key, size, head)),
            Err(e) => {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                Err(e)
            }
        }
    }

    fn archive_path(&self, key: &str) -> Result<PathBuf, BlobError> {
        if !valid_key(key) {
            return Err(BlobError::BadKey);
        }
        Ok(self.archives.join(key))
    }

    /// Opens a writer that streams straight into the archive space: a partial
    /// file beside the final name, renamed into place only when complete.
    async fn open_archive_writer(
        &self,
        key: &str,
        max: u64,
    ) -> Result<DiskArchiveWriter, BlobError> {
        let dest = self.archive_path(key)?;
        let part = self
            .archives
            .join(format!("{key}.part-{}", uuid::Uuid::now_v7().simple()));
        let mut opts = tokio::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        opts.mode(0o600);
        let mut file = opts.open(&part).await?;
        let enc = self.crypto.as_ref().map(|c| c.encryptor()).transpose()?;
        if let Some(e) = &enc
            && let Err(err) = file.write_all(e.header()).await
        {
            drop(file);
            let _ = tokio::fs::remove_file(&part).await;
            return Err(err.into());
        }
        Ok(DiskArchiveWriter {
            key: key.to_owned(),
            dest,
            part,
            archives: self.archives.clone(),
            file: Some(file),
            enc,
            max,
            size: 0,
            head: Vec::new(),
        })
    }
}

/// A streaming writer for the disk store's archive space. Bytes (encrypted
/// when the store has a key) go to a partial file in bounded chunks; the
/// complete file is renamed to its key.
struct DiskArchiveWriter {
    key: String,
    dest: PathBuf,
    part: PathBuf,
    archives: PathBuf,
    file: Option<tokio::fs::File>,
    enc: Option<seal::Encryptor>,
    max: u64,
    size: u64,
    head: Vec<u8>,
}

impl DiskArchiveWriter {
    async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), BlobError> {
        self.size += chunk.len() as u64;
        if self.size > self.max {
            return Err(BlobError::TooLarge);
        }
        if self.head.len() < HEAD_BYTES {
            let take = (HEAD_BYTES - self.head.len()).min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("archive writer is closed"))?;
        match &mut self.enc {
            Some(e) => file.write_all(&e.push(chunk)).await?,
            None => file.write_all(chunk).await?,
        }
        Ok(())
    }
}

impl<'a> ArchiveWriter<'a> for DiskArchiveWriter {
    fn write<'b>(&'b mut self, chunk: &'b [u8]) -> BoxFuture<'b, Result<(), BlobError>> {
        Box::pin(self.write_chunk(chunk))
    }

    fn finish(self: Box<Self>) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        Box::pin(async move {
            let mut me = *self;
            let result: Result<(), BlobError> = async {
                if let Some(e) = me.enc.take() {
                    let file = me.file.as_mut().expect("open until here");
                    file.write_all(&e.finish()).await?;
                }
                let mut file = me.file.take().expect("open until here");
                file.flush().await?;
                file.sync_all().await?;
                drop(file);
                tokio::fs::rename(&me.part, &me.dest).await?;
                if let Ok(d) = tokio::fs::File::open(&me.archives).await {
                    let _ = d.sync_all().await;
                }
                Ok(())
            }
            .await;
            match result {
                Ok(()) => Ok(BlobPut {
                    key: me.key,
                    size: me.size,
                    head: me.head,
                }),
                Err(e) => {
                    let _ = tokio::fs::remove_file(&me.part).await;
                    Err(e)
                }
            }
        })
    }

    fn abort(self: Box<Self>) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let me = *self;
            drop(me.file);
            let _ = tokio::fs::remove_file(&me.part).await;
        })
    }
}

impl BlobStore for DiskBlobStore {
    fn put<'a>(
        &'a self,
        body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        Box::pin(async move {
            let (tmp_path, key, size, head) = self.write_tmp(body, max, exact).await?;
            let (dir, dest) = match self.path_of(&key) {
                Ok(p) => p,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return Err(e);
                }
            };
            let finish = async {
                tokio::fs::create_dir_all(&dir).await?;
                if !is_plain_dir(&dir) {
                    return Err(io::Error::other("blob shard is a symbolic link"));
                }
                if is_plain_file(&dest) {
                    // Same content already stored.
                    tokio::fs::remove_file(&tmp_path).await?;
                } else {
                    tokio::fs::rename(&tmp_path, &dest).await?;
                    if let Ok(d) = tokio::fs::File::open(&dir).await {
                        let _ = d.sync_all().await;
                    }
                }
                Ok::<_, io::Error>(())
            }
            .await;
            if let Err(e) = finish {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(e.into());
            }
            Ok(BlobPut { key, size, head })
        })
    }

    fn get<'a>(
        &'a self,
        key: &'a str,
        range: Option<(u64, u64)>,
    ) -> BoxFuture<'a, Result<BlobRead, BlobError>> {
        Box::pin(async move {
            self.check_present()?;
            if let Some(c) = &self.crypto {
                let (_, sealed) = self.path_of(key)?;
                if plain_file_or_err(&sealed)? {
                    return self.get_sealed(c, sealed, range).await;
                }
            }
            // A file written before encryption was turned on (or by a store
            // without it) lives under its plain name.
            let (_, path) = self.plain_path(key)?;
            if !plain_file_or_err(&path)? {
                return Err(BlobError::NotFound);
            }
            self.get_plain(path, range).await
        })
    }

    fn delete(&self, key: &str) -> Result<(), BlobError> {
        let mut paths = vec![self.plain_path(key)?.1];
        if self.crypto.is_some() {
            paths.push(self.path_of(key)?.1);
        }
        for path in paths {
            if !is_plain_file(&path) {
                continue;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn put_archive<'a>(
        &'a self,
        key: &'a str,
        body: BlobBody,
        max: u64,
        exact: Option<u64>,
    ) -> BoxFuture<'a, Result<BlobPut, BlobError>> {
        Box::pin(async move {
            let dest = self.archive_path(key)?;
            let (tmp_path, _, size, head) = self.write_tmp(body, max, exact).await?;
            if let Err(e) = tokio::fs::rename(&tmp_path, &dest).await {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(e.into());
            }
            if let Ok(d) = tokio::fs::File::open(&self.archives).await {
                let _ = d.sync_all().await;
            }
            Ok(BlobPut {
                key: key.to_owned(),
                size,
                head,
            })
        })
    }

    fn open_archive<'a>(
        &'a self,
        key: &'a str,
        max: u64,
    ) -> BoxFuture<'a, Result<Box<dyn ArchiveWriter<'a> + 'a>, BlobError>> {
        Box::pin(async move {
            let writer = self.open_archive_writer(key, max).await?;
            Ok(Box::new(writer) as Box<dyn ArchiveWriter<'a> + 'a>)
        })
    }

    fn get_archive<'a>(
        &'a self,
        key: &'a str,
        range: Option<(u64, u64)>,
    ) -> BoxFuture<'a, Result<BlobRead, BlobError>> {
        Box::pin(async move {
            let path = self.archive_path(key)?;
            self.check_present()?;
            if !plain_file_or_err(&path)? {
                return Err(BlobError::NotFound);
            }
            let mut head = [0u8; 8];
            let n = std::fs::File::open(&path)
                .and_then(|mut h| io::Read::read(&mut h, &mut head))
                .unwrap_or(0);
            match &self.crypto {
                Some(c) if seal::is_encrypted(&head[..n]) => self.get_sealed(c, path, range).await,
                _ => self.get_plain(path, range).await,
            }
        })
    }

    fn delete_archive(&self, key: &str) -> Result<(), BlobError> {
        let path = self.archive_path(key)?;
        if !is_plain_file(&path) {
            return Ok(());
        }
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    fn exists(&self, key: &str) -> Result<bool, BlobError> {
        let legacy = self.plain_path(key)?.1;
        if is_plain_file(&legacy) {
            return Ok(true);
        }
        if self.crypto.is_some() {
            return Ok(is_plain_file(&self.path_of(key)?.1));
        }
        Ok(false)
    }
}
