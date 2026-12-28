//! Export: one read transaction per organisation database, streamed to JSON
//! Lines (one file per entity) and blobs decrypted into `blobs/<sha256>`.
//! Memory is bounded by one row and one copy buffer.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::store::db::{Connection, OptionalExtension, params};
use futures_util::StreamExt;
use parla_server_ext::{ArchiveWriter, BlobPut, BlobStore};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::tar::TarWriter;
use super::{ENTITIES, ExportOptions, FORMAT, Manifest, VERSION};
use crate::store::{SqliteStorage, Storage, files_of};

/// A JSON Lines file, written through any `Write`: a file, a tar entry, or a
/// probe that only counts and hashes. `bytes` is what the entries took.
struct Jsonl<'a> {
    w: &'a mut dyn Write,
    hash: Sha256,
    count: u64,
    bytes: u64,
}

impl<'a> Jsonl<'a> {
    fn new(w: &'a mut dyn Write) -> Self {
        Self {
            w,
            hash: Sha256::new(),
            count: 0,
            bytes: 0,
        }
    }

    fn put(&mut self, v: &Value) -> Result<(), String> {
        let mut line = serde_json::to_vec(v).map_err(|e| e.to_string())?;
        line.push(b'\n');
        self.hash.update(&line);
        self.bytes += line.len() as u64;
        self.w.write_all(&line).map_err(|e| e.to_string())?;
        self.count += 1;
        Ok(())
    }

    /// The count, the bytes they took and their SHA-256 (hex).
    fn finish(self) -> Result<(u64, u64, String), String> {
        self.w.flush().map_err(|e| e.to_string())?;
        Ok((self.count, self.bytes, hex(&self.hash.finalize())))
    }
}

/// Forwards an entity file's bytes into a tar entry whose size was declared.
struct TarEntry<'a, W: Write>(&'a mut TarWriter<W>);

impl<W: Write> Write for TarEntry<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A synchronous `Write` over an async [`ArchiveWriter`]: export runs on the
/// blocking pool, so each chunk is driven to completion there.
struct BlobSink<'a> {
    writer: Option<Box<dyn ArchiveWriter<'a> + 'a>>,
    handle: tokio::runtime::Handle,
}

impl<'a> BlobSink<'a> {
    fn new(writer: Box<dyn ArchiveWriter<'a> + 'a>, handle: tokio::runtime::Handle) -> Self {
        Self {
            writer: Some(writer),
            handle,
        }
    }

    fn finish(mut self) -> Result<BlobPut, String> {
        let writer = self.writer.take().ok_or("the archive writer is closed")?;
        self.handle
            .block_on(writer.finish())
            .map_err(|e| e.to_string())
    }

    fn abort(mut self) {
        if let Some(writer) = self.writer.take() {
            self.handle.block_on(writer.abort());
        }
    }
}

impl Write for BlobSink<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| io::Error::other("the archive writer is closed"))?;
        self.handle
            .block_on(writer.write(buf))
            .map_err(io::Error::other)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn hex(b: &[u8]) -> String {
    use std::fmt::Write as _;
    b.iter()
        .fold(String::with_capacity(b.len() * 2), |mut s, x| {
            let _ = write!(s, "{x:02x}");
            s
        })
}

enum Sink<'a> {
    Dir(PathBuf),
    Tar {
        tar: TarWriter<BufWriter<File>>,
    },
    /// Streams the tar straight into the blob store's archive space.
    Archive {
        tar: TarWriter<BlobSink<'a>>,
    },
}

impl Sink<'_> {
    /// Discards a writer that was opened but never finished.
    fn abort(self) {
        if let Sink::Archive { tar } = self {
            tar.into_inner().abort();
        }
    }
}

fn private_dir(p: &Path) -> Result<(), String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(p)
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// Writes the archive. `dest` ending in `.tar` is a tar file, anything else a
/// directory (new or empty).
pub async fn export(
    storage: Arc<dyn Storage>,
    opts: ExportOptions,
    dest: PathBuf,
) -> Result<Manifest, String> {
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let sq = storage
            .as_any()
            .downcast_ref::<SqliteStorage>()
            .ok_or("export needs the SQLite storage")?;
        let blobs = files_of(&*storage).and_then(|f| f.blobs()).ok();
        export_sync(sq, blobs, &handle, &opts, &dest)
    })
    .await
    .map_err(|e| format!("export task: {e}"))?
}

/// Streams a tar archive straight into the blob store's archive space under
/// `key`, without a scratch tar or per-entity file on local disk.
pub async fn export_to_blob(
    storage: Arc<dyn Storage>,
    opts: ExportOptions,
    store: Arc<dyn BlobStore>,
    key: String,
    max: u64,
) -> Result<(Manifest, BlobPut), String> {
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let sq = storage
            .as_any()
            .downcast_ref::<SqliteStorage>()
            .ok_or("export needs the SQLite storage")?;
        let writer = handle
            .block_on(store.open_archive(&key, max))
            .map_err(|e| format!("opening the archive: {e}"))?;
        let sink = Sink::Archive {
            tar: TarWriter::new(BlobSink::new(writer, handle.clone())),
        };
        let (manifest, put) = export_with_sink(sq, Some(store.clone()), &handle, &opts, sink)?;
        let put = put.ok_or("the archive writer did not finish")?;
        Ok((manifest, put))
    })
    .await
    .map_err(|e| format!("export task: {e}"))?
}

fn export_sync(
    sq: &SqliteStorage,
    blobs: Option<Arc<dyn BlobStore>>,
    handle: &tokio::runtime::Handle,
    opts: &ExportOptions,
    dest: &Path,
) -> Result<Manifest, String> {
    let is_tar = dest.extension().is_some_and(|e| e == "tar");
    let sink = if is_tar {
        if dest.exists() {
            return Err(format!(
                "{} exists; refusing to overwrite it",
                dest.display()
            ));
        }
        let f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dest)
            .map_err(|e| format!("{}: {e}", dest.display()))?;
        Sink::Tar {
            tar: TarWriter::new(BufWriter::new(f)),
        }
    } else {
        if dest.exists() && dest.read_dir().map_err(|e| e.to_string())?.next().is_some() {
            return Err(format!("{} is not empty", dest.display()));
        }
        private_dir(dest)?;
        private_dir(&dest.join("blobs"))?;
        Sink::Dir(dest.to_owned())
    };
    let result = export_with_sink(sq, blobs, handle, opts, sink);
    if result.is_err() {
        let _ = if is_tar {
            fs::remove_file(dest)
        } else {
            fs::remove_dir_all(dest)
        };
    }
    result.map(|(manifest, _)| manifest)
}

fn export_with_sink(
    sq: &SqliteStorage,
    blobs: Option<Arc<dyn BlobStore>>,
    handle: &tokio::runtime::Handle,
    opts: &ExportOptions,
    mut sink: Sink<'_>,
) -> Result<(Manifest, Option<BlobPut>), String> {
    let r = sq
        .read_across_io(|c| {
            run(c, &mut sink, blobs, handle, opts).map_err(crate::store::StoreError::Internal)
        })
        .map_err(|e| e.to_string());
    match r {
        Ok(v) => Ok(v),
        Err(e) => {
            sink.abort();
            Err(e)
        }
    }
}

thread_local! {
    /// Set while a public-only export runs (see `ExportOptions::public_only`).
    static PUBLIC_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn public_only() -> bool {
    PUBLIC_ONLY.with(std::cell::Cell::get)
}

/// A condition on the joined `conversations c`: public channels only.
fn pub_conv() -> &'static str {
    if public_only() {
        "AND c.kind = 'channel'"
    } else {
        ""
    }
}

/// A condition on a table with a `conversation` column (`alias` may be empty):
/// attached to a public channel, when the export is public only.
fn pub_attached(alias: &str) -> String {
    if public_only() {
        let col = if alias.is_empty() {
            "conversation".to_owned()
        } else {
            format!("{alias}.conversation")
        };
        format!("AND {col} IN (SELECT id FROM conversations WHERE kind = 'channel')")
    } else {
        String::new()
    }
}

type Q<'a> = (&'a Connection<'a>, Option<&'a str>, i64, Option<&'a str>);

fn run(
    c: &Connection,
    sink: &mut Sink<'_>,
    blobs: Option<Arc<dyn BlobStore>>,
    handle: &tokio::runtime::Handle,
    opts: &ExportOptions,
) -> Result<(Manifest, Option<BlobPut>), String> {
    let ws = opts.workspace.as_deref();
    let since = opts.since.unwrap_or(0).min(i64::MAX as u64) as i64;
    let user = opts.user.as_deref();
    let q: Q = (c, ws, since, user);
    let org: (String, String) = c
        .query_row("SELECT id, settings_json FROM org", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut m = Manifest {
        format: FORMAT.into(),
        version: VERSION,
        created: now_us(),
        server_version: env!("CARGO_PKG_VERSION").into(),
        source: org.0.clone(),
        scope: json!({
            "workspace": opts.workspace, "since": opts.since,
            "no_files": opts.no_files, "member_export": opts.user.is_some(),
            "public_only": opts.public_only
        }),
        ..Manifest::default()
    };
    let _guard = PublicGuard::set(opts.public_only);
    for name in ENTITIES {
        let file = format!("{name}.jsonl");
        // The tar header needs a size before its bytes, and no entity file is
        // staged on disk: one pass measures (and hashes) the lines, the
        // second writes them.
        let (count, bytes, hash) = probe_entity(name, q, opts, &org.1)?;
        write_entity(sink, name, q, opts, &org.1, bytes)?;
        m.counts.insert((*name).to_owned(), count);
        m.files.insert(file, hash);
    }
    if !opts.no_files {
        let store = blobs.ok_or("no blob store configured")?;
        blob_pass(q, sink, &*store, handle, &mut m)?;
    }
    let bytes = serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?;
    match sink {
        Sink::Dir(d) => fs::write(d.join("manifest.json"), &bytes).map_err(|e| e.to_string())?,
        Sink::Tar { tar } => write_manifest_tar(tar, &bytes)?,
        Sink::Archive { tar } => write_manifest_tar(tar, &bytes)?,
    }
    let put = match std::mem::replace(sink, Sink::Dir(PathBuf::new())) {
        Sink::Tar { tar } => {
            tar.finish()
                .map_err(|e| e.to_string())?
                .flush()
                .map_err(|e| e.to_string())?;
            None
        }
        Sink::Archive { tar } => {
            let archive = tar.finish().map_err(|e| e.to_string())?;
            Some(archive.finish()?)
        }
        Sink::Dir(_) => None,
    };
    Ok((m, put))
}

fn write_manifest_tar<W: Write>(tar: &mut TarWriter<W>, bytes: &[u8]) -> Result<(), String> {
    let size = bytes.len() as u64;
    tar.begin("manifest.json", size)
        .map_err(|e| e.to_string())?;
    tar.write(bytes).map_err(|e| e.to_string())?;
    tar.end(size).map_err(|e| e.to_string())
}

/// One entity file into a `Jsonl` writer, on the selection `run` makes.
fn emit(
    name: &str,
    q: Q,
    out: &mut Jsonl<'_>,
    opts: &ExportOptions,
    org_settings: &str,
) -> Result<(), String> {
    let member_only = opts.user.is_some();
    match name {
        "workspaces" => workspaces(q, out),
        "users" => users(q, out),
        "memberships" => memberships(q, out),
        "conversations" => conversations(q, out),
        "conversation_members" => conv_members(q, out),
        "files" if !opts.no_files => files(q, out),
        "messages" => messages(q, out, opts.no_files),
        "reactions" => reactions(q, out),
        "pins" if !member_only => pins(q, out),
        "emoji" if !member_only => emoji(q, out, opts.no_files),
        "user_groups" if !member_only => user_groups(q, out),
        "bookmarks" if !member_only => bookmarks(q, out),
        "documents" if !member_only => documents(q, out),
        "document_revisions" if !member_only => document_revisions(q, out),
        "lists" if !member_only => lists(q, out),
        "list_rows" if !member_only => list_rows(q, out),
        "list_row_comments" if !member_only => list_row_comments(q, out),
        "link_domains" if !member_only => link_domains(q, out),
        "settings" if !member_only => settings(q, out, org_settings),
        _ => Ok(()),
    }
}

/// Measures one entity file without storing it: count, bytes and SHA-256.
fn probe_entity(
    name: &str,
    q: Q,
    opts: &ExportOptions,
    org_settings: &str,
) -> Result<(u64, u64, String), String> {
    let mut discard = std::io::sink();
    let mut out = Jsonl::new(&mut discard);
    emit(name, q, &mut out, opts, org_settings)?;
    out.finish()
}

/// Writes one entity file into the sink after its size is known.
fn write_entity(
    sink: &mut Sink<'_>,
    name: &str,
    q: Q,
    opts: &ExportOptions,
    org_settings: &str,
    size: u64,
) -> Result<(), String> {
    match sink {
        Sink::Dir(d) => {
            let path = d.join(format!("{name}.jsonl"));
            let f = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let mut w = BufWriter::new(f);
            let mut out = Jsonl::new(&mut w);
            emit(name, q, &mut out, opts, org_settings)?;
            out.finish()?;
        }
        Sink::Tar { tar } => write_tar_entity(tar, name, size, q, opts, org_settings)?,
        Sink::Archive { tar } => write_tar_entity(tar, name, size, q, opts, org_settings)?,
    }
    Ok(())
}

fn write_tar_entity<W: Write>(
    tar: &mut TarWriter<W>,
    name: &str,
    size: u64,
    q: Q,
    opts: &ExportOptions,
    org_settings: &str,
) -> Result<(), String> {
    let file = format!("{name}.jsonl");
    tar.begin(&file, size).map_err(|e| e.to_string())?;
    {
        let mut entry = TarEntry(tar);
        let mut out = Jsonl::new(&mut entry);
        emit(name, q, &mut out, opts, org_settings)?;
        out.finish()?;
    }
    tar.end(size).map_err(|e| e.to_string())
}

/// Sets the public-only flag for the length of an export.
struct PublicGuard;

impl PublicGuard {
    fn set(on: bool) -> Self {
        PUBLIC_ONLY.with(|f| f.set(on));
        Self
    }
}

impl Drop for PublicGuard {
    fn drop(&mut self) {
        PUBLIC_ONLY.with(|f| f.set(false));
    }
}

fn now_us() -> u64 {
    jiff::Timestamp::now().as_microsecond().max(0) as u64
}

fn e(x: rusqlite::Error) -> String {
    x.to_string()
}

fn jval(s: Option<String>) -> Value {
    s.and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

fn workspaces(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, user) = q;
    let mut st = c
        .prepare(
            "SELECT id, name, created, archived, retention_days, retention_public_days,
                    retention_private_days, retention_direct_days, retention_files_days FROM workspaces
             WHERE deleted_at IS NULL AND (?1 IS NULL OR id = ?1)
               AND (?2 IS NULL OR id IN (SELECT workspace FROM memberships WHERE user = ?2))
             ORDER BY id",
        )
        .map_err(e)?;
    let mut rows = st.query(params![ws, user]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "id": r.get::<_, String>(0).map_err(e)?, "name": r.get::<_, String>(1).map_err(e)?,
            "created": r.get::<_, i64>(2).map_err(e)?, "archived": r.get::<_, i64>(3).map_err(e)? != 0,
            "retention_days": r.get::<_, Option<i64>>(4).map_err(e)?,
            "retention_public_days": r.get::<_, Option<i64>>(5).map_err(e)?,
            "retention_private_days": r.get::<_, Option<i64>>(6).map_err(e)?,
            "retention_direct_days": r.get::<_, Option<i64>>(7).map_err(e)?,
            "retention_files_days": r.get::<_, Option<i64>>(8).map_err(e)?,
        }))?;
    }
    Ok(())
}

/// The ids of the profile fields a workspace defines.
fn defined_field_ids(c: &Connection, ws: &str) -> Result<Vec<String>, String> {
    let json: Option<String> = c
        .query_row(
            "SELECT settings_json FROM workspaces WHERE id = ?1",
            [ws],
            |r| r.get(0),
        )
        .optional()
        .map_err(e)?;
    let v: Value = json
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or(Value::Null);
    Ok(v["profile_fields"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|f| f["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default())
}

fn users(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, user) = q;
    let mut vips = c
        .prepare("SELECT vip FROM dnd_vips WHERE user = ?1 ORDER BY vip")
        .map_err(e)?;
    let mut st = c
        .prepare(
            "SELECT id, handle, email, display_name, real_name, title, pronouns, tz, locale,
                    is_bot, org_role, created, fields_json,
                    pronunciation, (SELECT doc_json FROM user_prefs p WHERE p.user = users.id) FROM users
             WHERE (?2 IS NULL OR id = ?2)
               AND id IN (SELECT user FROM memberships WHERE ?1 IS NULL OR workspace = ?1)
             ORDER BY id",
        )
        .map_err(e)?;
    let mut rows = st.query(params![ws, user]).map_err(e)?;
    // A public-only export carries what the workspace's own directory shows:
    // no preferences, no VIP list, and only the fields the workspace defines.
    let public = public_only();
    let defined: Vec<String> = match (public, ws) {
        (true, Some(w)) => defined_field_ids(c, w)?,
        _ => vec![],
    };
    while let Some(r) = rows.next().map_err(e)? {
        let id: String = r.get(0).map_err(e)?;
        let v: Vec<String> = if public {
            vec![]
        } else {
            vips.query_map([&id], |x| x.get(0))
                .map_err(e)?
                .collect::<Result<_, _>>()
                .map_err(e)?
        };
        // Values of the custom fields, per workspace (they belong to one
        // each).
        let mut by_ws = serde_json::Map::new();
        {
            let mut vals = c
                .prepare(
                    "SELECT workspace, field, value FROM user_field_values
                     WHERE user = ?1 AND (?2 IS NULL OR workspace = ?2) ORDER BY workspace, field",
                )
                .map_err(e)?;
            let found: Vec<(String, String, String)> = vals
                .query_map(params![id, ws], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?)))
                .map_err(e)?
                .collect::<Result<_, _>>()
                .map_err(e)?;
            for (w, k, val) in found {
                if public && !defined.contains(&k) {
                    continue;
                }
                by_ws
                    .entry(w)
                    .or_insert_with(|| Value::Object(Default::default()))
                    .as_object_mut()
                    .expect("an object")
                    .insert(k, Value::String(val));
            }
        }
        let line = json!({
            "vips": v,
            "id": id, "handle": r.get::<_, String>(1).map_err(e)?,
            "email": r.get::<_, Option<String>>(2).map_err(e)?,
            "display_name": r.get::<_, String>(3).map_err(e)?,
            "real_name": r.get::<_, Option<String>>(4).map_err(e)?,
            "title": r.get::<_, Option<String>>(5).map_err(e)?,
            "pronouns": r.get::<_, Option<String>>(6).map_err(e)?,
            "tz": r.get::<_, Option<String>>(7).map_err(e)?,
            "locale": r.get::<_, Option<String>>(8).map_err(e)?,
            "is_bot": r.get::<_, i64>(9).map_err(e)? != 0,
            "org_role": r.get::<_, String>(10).map_err(e)?,
            "created": r.get::<_, i64>(11).map_err(e)?,
            "workspace_fields": by_ws,
            "pronunciation": r.get::<_, Option<String>>(13).map_err(e)?,
            "preferences": if public { Value::Null } else { jval(r.get(14).map_err(e)?) },
        });
        out.put(&line)?;
    }
    Ok(())
}

fn memberships(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, user) = q;
    let mut st = c
        .prepare(
            "SELECT workspace, user, role, joined, guest_kind, guest_conv FROM memberships
             WHERE (?1 IS NULL OR workspace = ?1) AND (?2 IS NULL OR user = ?2)
             ORDER BY workspace, user",
        )
        .map_err(e)?;
    let mut rows = st.query(params![ws, user]).map_err(e)?;
    let mut public_conv = c
        .prepare(
            "SELECT 1 FROM conversations WHERE id = ?1 AND kind = 'channel' AND workspace = ?2",
        )
        .map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        // The conversation a guest is bound to is named only when it is a
        // public channel, in a public-only export.
        let mut guest_conv: Option<String> = r.get(5).map_err(e)?;
        if public_only()
            && let Some(g) = &guest_conv
            && !public_conv
                .exists([g.as_str(), r.get::<_, String>(0).map_err(e)?.as_str()])
                .map_err(e)?
        {
            guest_conv = None;
        }
        out.put(&json!({
            "workspace": r.get::<_, String>(0).map_err(e)?, "user": r.get::<_, String>(1).map_err(e)?,
            "role": r.get::<_, String>(2).map_err(e)?, "joined": r.get::<_, i64>(3).map_err(e)?,
            "guest_kind": r.get::<_, String>(4).map_err(e)?,
            "guest_conv": guest_conv,
        }))?;
    }
    Ok(())
}

const CONV_SCOPE: &str = "(?1 IS NULL OR c.workspace = ?1)
    AND (?2 IS NULL OR c.id IN (SELECT conversation FROM conversation_members WHERE user = ?2))";

fn conversations(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, user) = q;
    let sql = format!(
        "SELECT c.id, c.workspace, c.kind, c.name, c.topic, c.purpose, c.created, c.creator,
                c.archived, c.last_ts, c.is_general, c.posting, c.is_default, c.retention_days,
                c.thread_replies, c.calls_allowed, c.broadcast
         FROM conversations c WHERE {CONV_SCOPE} {} ORDER BY c.id",
        pub_conv()
    );
    let mut posters = c
        .prepare("SELECT kind, subject FROM conversation_posters WHERE conversation = ?1 ORDER BY kind, subject")
        .map_err(e)?;
    let mut st = c.prepare(&sql).map_err(e)?;
    let mut rows = st.query(params![ws, user]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        let id: String = r.get(0).map_err(e)?;
        let allow: Vec<Value> = posters
            .query_map([&id], |x| {
                Ok(json!({ "kind": x.get::<_, String>(0)?, "subject": x.get::<_, String>(1)? }))
            })
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)?;
        out.put(&json!({
            "posters": allow, "thread_replies": r.get::<_, i64>(14).map_err(e)? != 0,
            "calls_allowed": r.get::<_, i64>(15).map_err(e)? != 0,
            "broadcast": r.get::<_, String>(16).map_err(e)?,
            "id": id, "workspace": r.get::<_, String>(1).map_err(e)?,
            "kind": r.get::<_, String>(2).map_err(e)?, "name": r.get::<_, Option<String>>(3).map_err(e)?,
            "topic": r.get::<_, String>(4).map_err(e)?, "purpose": r.get::<_, String>(5).map_err(e)?,
            "created": r.get::<_, i64>(6).map_err(e)?, "creator": r.get::<_, Option<String>>(7).map_err(e)?,
            "archived": r.get::<_, i64>(8).map_err(e)? != 0, "last_ts": r.get::<_, i64>(9).map_err(e)?,
            "is_general": r.get::<_, i64>(10).map_err(e)? != 0, "posting": r.get::<_, String>(11).map_err(e)?,
            "is_default": r.get::<_, i64>(12).map_err(e)? != 0,
            "retention_days": r.get::<_, Option<i64>>(13).map_err(e)?,
        }))?;
    }
    Ok(())
}

fn conv_members(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, user) = q;
    let sql = format!(
        "SELECT m.conversation, m.user, m.joined, m.last_read, m.is_open, m.is_muted, m.notify_level, m.role,
                m.push_level, m.ignore_broadcasts
         FROM conversation_members m JOIN conversations c ON c.id = m.conversation
         WHERE {CONV_SCOPE} AND (?2 IS NULL OR m.user = ?2) {} ORDER BY m.conversation, m.user",
        pub_conv()
    );
    let mut st = c.prepare(&sql).map_err(e)?;
    let mut rows = st.query(params![ws, user]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        // A public-only export names who is in a channel, not what each
        // person did there: no read position, muting or notification level.
        if public_only() {
            out.put(&json!({
                "conversation": r.get::<_, String>(0).map_err(e)?, "user": r.get::<_, String>(1).map_err(e)?,
                "joined": r.get::<_, i64>(2).map_err(e)?,
                "role": r.get::<_, String>(7).map_err(e)?,
            }))?;
            continue;
        }
        out.put(&json!({
            "conversation": r.get::<_, String>(0).map_err(e)?, "user": r.get::<_, String>(1).map_err(e)?,
            "joined": r.get::<_, i64>(2).map_err(e)?, "last_read": r.get::<_, i64>(3).map_err(e)?,
            "is_open": r.get::<_, i64>(4).map_err(e)? != 0, "is_muted": r.get::<_, i64>(5).map_err(e)? != 0,
            "notify_level": r.get::<_, String>(6).map_err(e)?,
            "role": r.get::<_, String>(7).map_err(e)?,
            "push_level": r.get::<_, String>(8).map_err(e)?,
            "ignore_channel_mentions": r.get::<_, i64>(9).map_err(e)? != 0,
        }))?;
    }
    Ok(())
}

const FILE_SCOPE: &str = "deleted = 0 AND state IN ('uploaded', 'attached') AND sha256 IS NOT NULL
    AND (?1 IS NULL OR workspace = ?1) AND (?2 IS NULL OR uploader = ?2)";

/// [`FILE_SCOPE`], and for a public-only export just the files public
/// channels carry, plus avatars and custom emoji images.
fn file_scope() -> String {
    if public_only() {
        format!(
            "{FILE_SCOPE} AND (id IN (SELECT mf.file FROM message_files mf
                  JOIN conversations c ON c.id = mf.conversation WHERE c.kind = 'channel')
               OR id IN (SELECT avatar_file FROM users WHERE avatar_file IS NOT NULL)
               OR id IN (SELECT file FROM emoji WHERE file IS NOT NULL))"
        )
    } else {
        FILE_SCOPE.to_owned()
    }
}

fn files(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, user) = q;
    let sql = format!(
        "SELECT id, workspace, uploader, name, title, mime, size, kind, sha256, width, height,
                duration_ms, created, preview FROM files WHERE {} ORDER BY id",
        file_scope()
    );
    let mut st = c.prepare(&sql).map_err(e)?;
    let mut rows = st.query(params![ws, user]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "id": r.get::<_, String>(0).map_err(e)?, "workspace": r.get::<_, Option<String>>(1).map_err(e)?,
            "uploader": r.get::<_, Option<String>>(2).map_err(e)?, "name": r.get::<_, String>(3).map_err(e)?,
            "title": r.get::<_, Option<String>>(4).map_err(e)?, "mime": r.get::<_, String>(5).map_err(e)?,
            "size": r.get::<_, i64>(6).map_err(e)?, "kind": r.get::<_, String>(7).map_err(e)?,
            "sha256": r.get::<_, String>(8).map_err(e)?, "width": r.get::<_, Option<i64>>(9).map_err(e)?,
            "height": r.get::<_, Option<i64>>(10).map_err(e)?, "duration_ms": r.get::<_, Option<i64>>(11).map_err(e)?,
            "created": r.get::<_, i64>(12).map_err(e)?, "preview": r.get::<_, Option<String>>(13).map_err(e)?,
        }))?;
    }
    Ok(())
}

fn messages(q: Q, out: &mut Jsonl, no_files: bool) -> Result<(), String> {
    let (c, ws, since, user) = q;
    let sql = format!(
        "SELECT m.conversation, m.ts, m.uuid, m.author, m.kind, m.content_json, m.text,
                m.thread_root, m.broadcast, m.edited, m.fwd_conversation, m.fwd_ts, m.webhook, h.name
         FROM messages m JOIN conversations c ON c.id = m.conversation
         LEFT JOIN webhooks h ON h.id = m.webhook
         WHERE m.deleted = 0 AND m.ts >= ?3 AND (?2 IS NULL OR m.author = ?2)
           AND (?1 IS NULL OR c.workspace = ?1) {}
         ORDER BY m.conversation, m.ts",
        pub_conv()
    );
    let mut files = c
        .prepare(
            "SELECT f.id FROM message_files mf JOIN files f ON f.id = mf.file
                  WHERE mf.conversation = ?1 AND mf.ts = ?2 AND f.deleted = 0
                    AND f.state IN ('uploaded', 'attached') AND f.sha256 IS NOT NULL
                  ORDER BY mf.position",
        )
        .map_err(e)?;
    let mut public_conv = c
        .prepare(
            "SELECT 1 FROM conversations WHERE id = ?1 AND kind = 'channel'
               AND workspace = (SELECT workspace FROM conversations WHERE id = ?2)",
        )
        .map_err(e)?;
    let mut st = c.prepare(&sql).map_err(e)?;
    let mut rows = st.query(params![ws, user, since]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        let conv: String = r.get(0).map_err(e)?;
        let ts: i64 = r.get(1).map_err(e)?;
        let fids: Vec<String> = if no_files {
            vec![]
        } else {
            files
                .query_map(params![conv, ts], |x| x.get(0))
                .map_err(e)?
                .collect::<Result<_, _>>()
                .map_err(e)?
        };
        let fwd: Option<String> = r.get(10).map_err(e)?;
        let fwd_ts: Option<i64> = r.get(11).map_err(e)?;
        let hook: Option<String> = r.get(12).map_err(e)?;
        let hook_name: Option<String> = r.get(13).map_err(e)?;
        let mut rec = json!({
            "conversation": conv, "ts": ts, "uuid": r.get::<_, String>(2).map_err(e)?,
            "author": r.get::<_, Option<String>>(3).map_err(e)?, "kind": r.get::<_, String>(4).map_err(e)?,
            "content": jval(r.get(5).map_err(e)?), "text": r.get::<_, String>(6).map_err(e)?,
            "thread_root": r.get::<_, Option<i64>>(7).map_err(e)?,
            "broadcast": r.get::<_, i64>(8).map_err(e)? != 0,
            "edited": r.get::<_, Option<i64>>(9).map_err(e)?, "files": fids,
        });
        // A forwarded message names its source; a webhook message names the
        // webhook (its secret is never exported).
        // (A public-only export names the source only when it is a public channel.)
        let fwd = match fwd {
            Some(f) if public_only() && !public_conv.exists([&f, &conv]).map_err(e)? => None,
            f => f,
        };
        if let (Some(c), Some(t)) = (fwd, fwd_ts) {
            rec["forwarded"] = json!({ "conversation": c, "ts": t });
        }
        if let Some(id) = hook {
            rec["webhook"] = json!({ "id": id, "name": hook_name.unwrap_or_default() });
        }
        out.put(&rec)?;
    }
    Ok(())
}

fn reactions(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, since, user) = q;
    let mut st = c
        .prepare(&format!(
            "SELECT r.conversation, r.ts, r.emoji, r.user, r.created
             FROM reactions r JOIN messages m ON m.conversation = r.conversation AND m.ts = r.ts
             JOIN conversations c ON c.id = r.conversation
             WHERE m.deleted = 0 AND m.ts >= ?3 AND (?1 IS NULL OR c.workspace = ?1)
               AND (?2 IS NULL OR r.user = ?2) {}
             ORDER BY r.conversation, r.ts, r.emoji, r.user",
            pub_conv()
        ))
        .map_err(e)?;
    let mut rows = st.query(params![ws, user, since]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "conversation": r.get::<_, String>(0).map_err(e)?, "ts": r.get::<_, i64>(1).map_err(e)?,
            "emoji": r.get::<_, String>(2).map_err(e)?, "user": r.get::<_, String>(3).map_err(e)?,
            "created": r.get::<_, i64>(4).map_err(e)?,
        }))?;
    }
    Ok(())
}

fn pins(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, since, _) = q;
    let mut st = c
        .prepare(&format!(
            "SELECT p.conversation, p.ts, p.pinned_by, p.pinned_at
             FROM pins p JOIN conversations c ON c.id = p.conversation
             WHERE p.ts >= ?2 AND (?1 IS NULL OR c.workspace = ?1) {} ORDER BY p.conversation, p.ts",
            pub_conv()
        ))
        .map_err(e)?;
    let mut rows = st.query(params![ws, since]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "conversation": r.get::<_, String>(0).map_err(e)?, "ts": r.get::<_, i64>(1).map_err(e)?,
            "pinned_by": r.get::<_, String>(2).map_err(e)?, "pinned_at": r.get::<_, i64>(3).map_err(e)?,
        }))?;
    }
    Ok(())
}

fn emoji(q: Q, out: &mut Jsonl, no_files: bool) -> Result<(), String> {
    let (c, ws, _, _) = q;
    let mut st = c
        .prepare(
            "SELECT workspace, name, file, alias_for, creator, created FROM emoji
             WHERE (?1 IS NULL OR workspace = ?1) AND (?2 = 0 OR file IS NULL)
               AND (file IS NULL OR file IN (SELECT id FROM files WHERE sha256 IS NOT NULL AND deleted = 0))
             ORDER BY workspace, name",
        )
        .map_err(e)?;
    let mut rows = st.query(params![ws, no_files]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "workspace": r.get::<_, String>(0).map_err(e)?, "name": r.get::<_, String>(1).map_err(e)?,
            "file": r.get::<_, Option<String>>(2).map_err(e)?, "alias_for": r.get::<_, Option<String>>(3).map_err(e)?,
            "creator": r.get::<_, Option<String>>(4).map_err(e)?, "created": r.get::<_, i64>(5).map_err(e)?,
        }))?;
    }
    Ok(())
}

fn user_groups(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, _) = q;
    let mut members = c
        .prepare("SELECT user FROM user_group_members WHERE \"group\" = ?1 ORDER BY user")
        .map_err(e)?;
    let mut channels = c
        .prepare(
            "SELECT conversation FROM user_group_channels WHERE \"group\" = ?1
               AND (?2 = 0 OR conversation IN (SELECT id FROM conversations WHERE kind = 'channel'
                   AND workspace = (SELECT workspace FROM user_groups WHERE id = ?1)))
             ORDER BY conversation",
        )
        .map_err(e)?;
    let mut st = c
        .prepare(
            "SELECT id, workspace, handle, name, description, disabled FROM user_groups
             WHERE ?1 IS NULL OR workspace = ?1 ORDER BY id",
        )
        .map_err(e)?;
    let mut rows = st.query(params![ws]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        let id: String = r.get(0).map_err(e)?;
        let m: Vec<String> = members
            .query_map([&id], |x| x.get(0))
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)?;
        let ch: Vec<String> = channels
            .query_map(params![id, i64::from(public_only())], |x| x.get(0))
            .map_err(e)?
            .collect::<Result<_, _>>()
            .map_err(e)?;
        out.put(&json!({
            "id": id, "workspace": r.get::<_, String>(1).map_err(e)?,
            "handle": r.get::<_, String>(2).map_err(e)?, "name": r.get::<_, String>(3).map_err(e)?,
            "description": r.get::<_, String>(4).map_err(e)?,
            "disabled": r.get::<_, i64>(5).map_err(e)? != 0,
            "default_conversations": ch,
            "members": m,
        }))?;
    }
    Ok(())
}

fn bookmarks(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, _) = q;
    let mut st = c
        .prepare(&format!(
            "SELECT b.id, b.conversation, b.title, b.url, b.emoji, b.position
             FROM bookmarks b JOIN conversations c ON c.id = b.conversation
             WHERE (?1 IS NULL OR c.workspace = ?1) {} ORDER BY b.conversation, b.position, b.id",
            pub_conv()
        ))
        .map_err(e)?;
    let mut rows = st.query(params![ws]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "id": r.get::<_, String>(0).map_err(e)?, "conversation": r.get::<_, String>(1).map_err(e)?,
            "title": r.get::<_, String>(2).map_err(e)?, "url": r.get::<_, String>(3).map_err(e)?,
            "emoji": r.get::<_, Option<String>>(4).map_err(e)?, "position": r.get::<_, i64>(5).map_err(e)?,
        }))?;
    }
    Ok(())
}

fn documents(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, _) = q;
    let mut st = c
        .prepare(&format!(
            "SELECT id, workspace, title, conversation, author, created, updated, updated_by, revision,
                    content_json, body, block_meta, edit_mode, share_by, uuid FROM documents
             WHERE (?1 IS NULL OR workspace = ?1) {} ORDER BY id",
            pub_attached("")
        ))
        .map_err(e)?;
    let mut rows = st.query(params![ws]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "id": r.get::<_, String>(0).map_err(e)?, "workspace": r.get::<_, String>(1).map_err(e)?,
            "title": r.get::<_, String>(2).map_err(e)?, "conversation": r.get::<_, Option<String>>(3).map_err(e)?,
            "author": r.get::<_, String>(4).map_err(e)?, "created": r.get::<_, i64>(5).map_err(e)?,
            "updated": r.get::<_, i64>(6).map_err(e)?, "updated_by": r.get::<_, String>(7).map_err(e)?,
            "revision": r.get::<_, i64>(8).map_err(e)?, "content": jval(r.get(9).map_err(e)?),
            "body": r.get::<_, String>(10).map_err(e)?, "block_meta": jval(r.get(11).map_err(e)?),
            "edit_mode": r.get::<_, String>(12).map_err(e)?, "share_by": r.get::<_, String>(13).map_err(e)?,
            "uuid": r.get::<_, Option<String>>(14).map_err(e)?,
            "editors": editors_of(c, &r.get::<_, String>(0).map_err(e)?)?,
        }))?;
    }
    Ok(())
}

fn editors_of(c: &crate::store::db::Connection, doc: &str) -> Result<Vec<String>, String> {
    let mut st = c
        .prepare("SELECT user FROM document_editors WHERE document = ?1 ORDER BY user")
        .map_err(e)?;
    st.query_map([doc], |r| r.get(0))
        .map_err(e)?
        .collect::<Result<_, _>>()
        .map_err(e)
}

fn card_orders(c: &crate::store::db::Connection, row: &str) -> Result<Vec<Value>, String> {
    let mut st = c
        .prepare("SELECT view_id, group_key, pos FROM list_card_order WHERE row_id = ?1 ORDER BY view_id")
        .map_err(e)?;
    st.query_map([row], |r| {
        Ok(json!({ "view": r.get::<_, String>(0)?, "group": r.get::<_, String>(1)?, "pos": r.get::<_, i64>(2)? }))
    })
    .map_err(e)?
    .collect::<Result<_, _>>()
    .map_err(e)
}

fn document_revisions(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, _) = q;
    let mut st = c
        .prepare(&format!(
            "SELECT r.document, r.revision, r.author, r.created, r.content_json, r.block_meta, r.ops_json, r.client_op
             FROM document_revisions r JOIN documents d ON d.id = r.document
             WHERE (?1 IS NULL OR d.workspace = ?1) {} ORDER BY r.document, r.revision",
            pub_attached("d")
        ))
        .map_err(e)?;
    let mut rows = st.query(params![ws]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "document": r.get::<_, String>(0).map_err(e)?, "revision": r.get::<_, i64>(1).map_err(e)?,
            "author": r.get::<_, String>(2).map_err(e)?, "created": r.get::<_, i64>(3).map_err(e)?,
            "content": jval(r.get(4).map_err(e)?), "block_meta": jval(r.get(5).map_err(e)?),
            "ops": jval(r.get(6).map_err(e)?), "client_op": r.get::<_, String>(7).map_err(e)?,
        }))?;
    }
    Ok(())
}

fn lists(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, _) = q;
    let mut st = c
        .prepare(&format!(
            "SELECT id, workspace, title, conversation, author, created, updated, updated_by, revision,
                    columns_json, views_json, uuid FROM lists
             WHERE (?1 IS NULL OR workspace = ?1) {} ORDER BY id",
            pub_attached("")
        ))
        .map_err(e)?;
    let mut rows = st.query(params![ws]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "id": r.get::<_, String>(0).map_err(e)?, "workspace": r.get::<_, String>(1).map_err(e)?,
            "title": r.get::<_, String>(2).map_err(e)?, "conversation": r.get::<_, Option<String>>(3).map_err(e)?,
            "author": r.get::<_, String>(4).map_err(e)?, "created": r.get::<_, i64>(5).map_err(e)?,
            "updated": r.get::<_, i64>(6).map_err(e)?, "updated_by": r.get::<_, String>(7).map_err(e)?,
            "revision": r.get::<_, i64>(8).map_err(e)?, "columns": jval(r.get(9).map_err(e)?),
            "views": jval(r.get(10).map_err(e)?),
            "uuid": r.get::<_, Option<String>>(11).map_err(e)?,
        }))?;
    }
    Ok(())
}

fn list_rows(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, _) = q;
    let mut st = c
        .prepare(&format!(
            "SELECT r.id, r.list, r.cells_json, r.body, r.revision, r.created, r.updated, r.updated_by, r.created_by
             FROM list_rows r JOIN lists l ON l.id = r.list
             WHERE (?1 IS NULL OR l.workspace = ?1) {} ORDER BY r.list, r.created, r.id",
            pub_attached("l")
        ))
        .map_err(e)?;
    let mut rows = st.query(params![ws]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "id": r.get::<_, String>(0).map_err(e)?, "list": r.get::<_, String>(1).map_err(e)?,
            "cells": jval(r.get(2).map_err(e)?), "body": r.get::<_, String>(3).map_err(e)?,
            "revision": r.get::<_, i64>(4).map_err(e)?, "created": r.get::<_, i64>(5).map_err(e)?,
            "updated": r.get::<_, i64>(6).map_err(e)?, "updated_by": r.get::<_, String>(7).map_err(e)?,
            "created_by": r.get::<_, Option<String>>(8).map_err(e)?,
            "card_order": card_orders(c, &r.get::<_, String>(0).map_err(e)?)?,
        }))?;
    }
    Ok(())
}

fn list_row_comments(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, _) = q;
    let mut st = c
        .prepare(&format!(
            "SELECT k.id, k.list, k.row_id, k.author, k.text, k.created, k.edited
             FROM list_row_comments k JOIN lists l ON l.id = k.list
             WHERE (?1 IS NULL OR l.workspace = ?1) {} ORDER BY k.list, k.row_id, k.seq",
            pub_attached("l")
        ))
        .map_err(e)?;
    let mut rows = st.query(params![ws]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "id": r.get::<_, String>(0).map_err(e)?, "list": r.get::<_, String>(1).map_err(e)?,
            "row": r.get::<_, String>(2).map_err(e)?, "author": r.get::<_, String>(3).map_err(e)?,
            "text": r.get::<_, String>(4).map_err(e)?, "created": r.get::<_, i64>(5).map_err(e)?,
            "edited": r.get::<_, Option<i64>>(6).map_err(e)?,
        }))?;
    }
    Ok(())
}

fn link_domains(q: Q, out: &mut Jsonl) -> Result<(), String> {
    let (c, ws, _, _) = q;
    let mut st = c
        .prepare(
            "SELECT workspace, bot, domain, state, created FROM link_domains
             WHERE ?1 IS NULL OR workspace = ?1 ORDER BY workspace, bot, domain",
        )
        .map_err(e)?;
    let mut rows = st.query(params![ws]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "workspace": r.get::<_, String>(0).map_err(e)?, "bot": r.get::<_, String>(1).map_err(e)?,
            "domain": r.get::<_, String>(2).map_err(e)?, "state": r.get::<_, String>(3).map_err(e)?,
            "created": r.get::<_, i64>(4).map_err(e)?,
        }))?;
    }
    Ok(())
}

fn settings(q: Q, out: &mut Jsonl, org_settings: &str) -> Result<(), String> {
    let (c, ws, _, _) = q;
    let mut org: Value = serde_json::from_str(org_settings).unwrap_or(Value::Null);
    if let Some(o) = org.as_object_mut() {
        o.remove("epoch");
    }
    if !public_only() {
        out.put(&json!({ "scope": "org", "settings": org }))?;
    }
    let mut st = c
        .prepare("SELECT id, settings_json FROM workspaces WHERE deleted_at IS NULL AND (?1 IS NULL OR id = ?1) ORDER BY id")
        .map_err(e)?;
    let mut rows = st.query(params![ws]).map_err(e)?;
    while let Some(r) = rows.next().map_err(e)? {
        out.put(&json!({
            "scope": "workspace", "id": r.get::<_, String>(0).map_err(e)?,
            "settings": jval(r.get(1).map_err(e)?),
        }))?;
    }
    Ok(())
}

fn blob_pass(
    q: Q,
    sink: &mut Sink<'_>,
    store: &dyn BlobStore,
    handle: &tokio::runtime::Handle,
    m: &mut Manifest,
) -> Result<(), String> {
    let (c, ws, _, user) = q;
    let sql = format!(
        "SELECT DISTINCT sha256 FROM files WHERE {} ORDER BY sha256",
        file_scope()
    );
    let mut st = c.prepare(&sql).map_err(e)?;
    let keys: crate::store::db::Rows = st.query(params![ws, user]).map_err(e)?;
    let mut keys = keys;
    let mut buf_missing = 0u64;
    let mut unclear = 0u64;
    let mut seen = 0u64;
    while let Some(r) = keys.next().map_err(e)? {
        seen += 1;
        let key: String = r.get(0).map_err(e)?;
        let read = match handle.block_on(store.get(&key, None)) {
            Ok(r) => r,
            // The file is gone or damaged; a retry would not bring it back.
            Err(crate::blob::BlobError::NotFound | crate::blob::BlobError::BadKey) => {
                buf_missing += 1;
                continue;
            }
            Err(crate::blob::BlobError::Io(x)) if x.kind() == std::io::ErrorKind::InvalidData => {
                buf_missing += 1;
                continue;
            }
            // A 404 the store does not explain: it may be the bucket, so it
            // counts only while another file shows the store is there.
            Err(crate::blob::BlobError::Uncertain) => {
                buf_missing += 1;
                unclear += 1;
                continue;
            }
            // The store refuses or does not answer: the file may well be there.
            Err(x) => return Err(format!("blob {key}: {x}")),
        };
        let total = read.total;
        let name = format!("blobs/{key}");
        let body = read.body;
        match sink {
            Sink::Tar { tar } => blob_to_tar(tar, &name, total, body, &key, handle)?,
            Sink::Archive { tar } => blob_to_tar(tar, &name, total, body, &key, handle)?,
            Sink::Dir(d) => {
                let mut body = body;
                let mut f = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(d.join(&name))
                    .map_err(|x| x.to_string())?;
                while let Some(chunk) = handle.block_on(body.next()) {
                    let chunk = chunk.map_err(|x| format!("blob {key}: {x:?}"))?;
                    f.write_all(&chunk).map_err(|x| x.to_string())?;
                }
            }
        }
        m.blobs += 1;
        m.blob_bytes += total;
    }
    if unclear > 0 && buf_missing == seen {
        return Err(format!(
            "the blob store answers 404 without saying whether the bucket or the file \
             is missing: all {seen} files are missing"
        ));
    }
    if buf_missing > 0 {
        m.scope["missing_blobs"] = json!(buf_missing);
    }
    Ok(())
}

fn blob_to_tar<W: Write>(
    tar: &mut TarWriter<W>,
    name: &str,
    total: u64,
    mut body: crate::blob::BlobBody,
    key: &str,
    handle: &tokio::runtime::Handle,
) -> Result<(), String> {
    tar.begin(name, total).map_err(|x| x.to_string())?;
    let mut sent = 0u64;
    while let Some(chunk) = handle.block_on(body.next()) {
        let chunk = chunk.map_err(|x| format!("blob {key}: {x:?}"))?;
        sent += chunk.len() as u64;
        tar.write(&chunk).map_err(|x| x.to_string())?;
    }
    if sent != total {
        return Err(format!("blob {key} changed size while it was read"));
    }
    tar.end(total).map_err(|x| x.to_string())
}
