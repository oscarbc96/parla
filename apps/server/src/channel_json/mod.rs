//! Import of the generic "channel-json" layout: one folder per channel with
//! one JSON file per day, plus `users.json` and `channels.json`. See
//! `server/docs/import-channel-json.md`.
//!
//! The import runs in one transaction on the organisation database, SQLite or
//! PostgreSQL alike (rolled back by `--dry-run`), keeps the source `ts` order and authorship,
//! records every source id in `import_map` so a re-run adds nothing twice,
//! and ends with a new log epoch so clients reset instead of replaying
//! events. Imported people are deactivated until invited and have no
//! credentials. Files are never fetched: file references become links.

pub mod markup;
mod zip;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::store::db::{Connection, OptionalExtension, params};
use parla_protocol::{Block, Content, Inline, TextStyle};
use serde_json::Value;

use crate::Config;
use crate::store::{OpenOptions, SqliteStorage, Storage, StoreError, new_id, plain_text, prefix};

const SOURCE: &str = "channel-json";

/// How far past the import time a message may be dated (clock skew between
/// the source and this server); later ones are skipped and counted.
const MAX_FUTURE_SKEW_US: u64 = 3_600 * 1_000_000;

/// Bounds on what an import reads. The defaults suit a large organisation
/// and stop a hostile archive; tests lower them.
#[derive(Clone, Debug)]
pub struct Limits {
    /// Largest day file read; larger ones are skipped and counted.
    pub max_file_bytes: u64,
    /// Largest `users.json` or `channels.json`.
    pub max_meta_bytes: u64,
    /// Bytes unpacked from a zip in total.
    pub max_total_bytes: u64,
    /// Entries of a zip.
    pub max_entries: u64,
    pub max_messages: u64,
    pub max_users: u64,
    pub max_channels: u64,
    /// Day files read per channel.
    pub max_files_per_channel: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_file_bytes: 64 << 20,
            max_meta_bytes: 64 << 20,
            max_total_bytes: 4 << 30,
            max_entries: 1_000_000,
            max_messages: 5_000_000,
            max_users: 1_000_000,
            max_channels: 100_000,
            max_files_per_channel: 400_000,
        }
    }
}

/// Imports `src` (a directory or a zip) into the data directory's
/// organisation and returns the report. `dry_run` changes nothing. The
/// caller holds the data directory's lock (`cli::lock::DataLock`).
pub fn run(config: &Config, src: &Path, dry_run: bool) -> Result<String, String> {
    run_with(config, src, dry_run, &Limits::default())
}

pub fn run_with(
    config: &Config,
    src: &Path,
    dry_run: bool,
    lim: &Limits,
) -> Result<String, String> {
    let meta = std::fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let _tmp;
    let base: PathBuf = if meta.is_dir() {
        src.to_owned()
    } else if zip::is_zip(src) {
        let t = Scratch::new(&config.data_dir, ".import-unpack")?;
        zip::extract(src, &t.0, lim)?;
        let p = t.0.clone();
        _tmp = t;
        p
    } else {
        return Err(format!("{}: not a directory or a zip file", src.display()));
    };
    let root = find_root(&base)?;

    // A dry run into an organisation that does not exist yet works on a
    // throwaway SQLite database, so it leaves nothing behind on either back end.
    let (storage, _scratch) = open_storage(config, dry_run)?;
    let ws = match storage
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .first()
    {
        Some(w) => w.id.clone(),
        None => {
            storage
                .create_workspace("Main")
                .map_err(|e| e.to_string())?
                .id
        }
    };

    let mut fatal: Option<String> = None;
    let mut report = String::new();
    let max_text = config.limits.message_bytes as usize;
    let r = storage.write(|t| {
        let mut imp = Importer {
            tx: t.conn,
            ws: ws.clone(),
            lim,
            max_text,
            now: now_us(),
            users: HashMap::new(),
            convs: HashMap::new(),
            st: Stats::default(),
        };
        if let Err(e) = imp.import(&root) {
            fatal = Some(e);
            return Err(StoreError::Internal("import failed".into()));
        }
        report = imp.report(dry_run);
        if dry_run {
            return Err(StoreError::Internal("dry run".into()));
        }
        Ok(())
    });
    if let Some(e) = fatal {
        return Err(e);
    }
    match r {
        Ok(_) => {}
        Err(StoreError::Internal(m)) if dry_run && m == "dry run" => {}
        Err(e) => return Err(e.to_string()),
    }
    if !dry_run {
        storage.rotate_epoch().map_err(|e| e.to_string())?;
    }
    Ok(report)
}

/// The organisation's storage on the configured back end, created with its
/// organisation when empty. A dry run into an empty organisation gets a
/// scratch SQLite database instead (returned so it is removed afterwards).
fn open_storage(
    config: &Config,
    dry_run: bool,
) -> Result<(SqliteStorage, Option<Scratch>), String> {
    let open_real = || -> Result<SqliteStorage, String> {
        match (&config.storage.backend, &config.storage.postgres) {
            (crate::store::StorageBackend::Postgres, Some(pg)) => {
                SqliteStorage::open_pg(pg, OpenOptions::default()).map_err(|e| e.to_string())
            }
            (crate::store::StorageBackend::Postgres, None) => {
                Err("storage.postgres_url is not set".into())
            }
            _ => SqliteStorage::open(config.data_dir.join("org.db"), OpenOptions::default())
                .map_err(|e| e.to_string()),
        }
    };
    let sqlite = config.storage.backend != crate::store::StorageBackend::Postgres;
    // SQLite: do not even create the file for a dry run into an empty directory.
    if dry_run && sqlite && !config.data_dir.join("org.db").exists() {
        return scratch_storage(config);
    }
    let storage = open_real()?;
    match storage.get_org() {
        Ok(_) => {}
        Err(StoreError::NotFound(_)) if dry_run => {
            drop(storage);
            return scratch_storage(config);
        }
        Err(StoreError::NotFound(_)) => {
            storage
                .create_org(&config.org_name)
                .map_err(|e| e.to_string())?;
        }
        Err(e) => return Err(e.to_string()),
    }
    Ok((storage, None))
}

fn scratch_storage(config: &Config) -> Result<(SqliteStorage, Option<Scratch>), String> {
    let t = Scratch::file(&config.data_dir, ".import-dry.db")?;
    let storage = SqliteStorage::open(&t.0, OpenOptions::default()).map_err(|e| e.to_string())?;
    storage
        .create_org(&config.org_name)
        .map_err(|e| e.to_string())?;
    Ok((storage, Some(t)))
}

fn now_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64)
}

/// A directory or file under the data directory, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(data: &Path, name: &str) -> Result<Self, String> {
        let p = data.join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(Self(p))
    }
    fn file(data: &Path, name: &str) -> Result<Self, String> {
        crate::cli::lock::make_private_dir(data).map_err(|e| e.to_string())?;
        Ok(Self(data.join(format!("{name}-{}", std::process::id()))))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        for suffix in ["", "-wal", "-shm"] {
            let mut p = self.0.clone().into_os_string();
            p.push(suffix);
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The directory holding `users.json` and `channels.json`: `base` itself or
/// its only subdirectory.
fn find_root(base: &Path) -> Result<PathBuf, String> {
    let has = |d: &Path| d.join("users.json").is_file() || d.join("channels.json").is_file();
    if has(base) {
        return Ok(base.to_owned());
    }
    let subs: Vec<PathBuf> = std::fs::read_dir(base)
        .map_err(|e| format!("{}: {e}", base.display()))?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    if let [one] = subs.as_slice()
        && has(one)
    {
        return Ok(one.clone());
    }
    Err(format!(
        "{}: not a channel-json export (users.json and channels.json not found)",
        base.display()
    ))
}

#[derive(Default)]
struct Stats {
    users_in_source: u64,
    users_matched_email: u64,
    users_matched_import: u64,
    users_created: u64,
    users_placeholder: u64,
    channels_created: u64,
    channels_known: u64,
    channels_reused: u64,
    imported: u64,
    already: u64,
    system_notes: u64,
    replies: u64,
    orphan_replies: u64,
    reactions: u64,
    edited: u64,
    file_links: u64,
    files_unlinked: u64,
    truncated: u64,
    skipped: BTreeMap<String, u64>,
    files_skipped: u64,
    file_problems: Vec<String>,
    total_messages: u64,
}

struct Importer<'a> {
    tx: &'a Connection<'a>,
    ws: String,
    lim: &'a Limits,
    max_text: usize,
    now: u64,
    /// Source user id -> local user id.
    users: HashMap<String, String>,
    /// Source channel id -> local conversation id.
    convs: HashMap<String, String>,
    st: Stats,
}

fn sql<T>(r: rusqlite::Result<T>) -> Result<T, String> {
    r.map_err(|e| format!("database: {e}"))
}

fn str_of<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn clean(s: &str, max: usize) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `1704153600.000100` to microseconds.
fn parse_ts(s: &str) -> Option<u64> {
    let (secs, frac) = s.split_once('.').unwrap_or((s, ""));
    if secs.is_empty()
        || secs.len() > 11
        || frac.len() > 9
        || !secs.bytes().all(|b| b.is_ascii_digit())
        || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let mut micros: String = frac.chars().take(6).collect();
    while micros.len() < 6 {
        micros.push('0');
    }
    secs.parse::<u64>()
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(micros.parse().ok()?)
}

fn slug(s: &str, max: usize, allow_dot: bool) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        let ok = c.is_ascii_alphanumeric() || c == '_' || c == '-' || (allow_dot && c == '.');
        out.push(if ok { c } else { '-' });
        if out.len() >= max {
            break;
        }
    }
    out.trim_matches('-').to_owned()
}

impl Importer<'_> {
    fn mapped(&self, kind: &str, id: &str) -> Result<Option<String>, String> {
        sql(self
            .tx
            .query_row(
                "SELECT local_id FROM import_map WHERE source = ?1 AND kind = ?2 AND source_id = ?3",
                params![SOURCE, kind, id],
                |r| r.get(0),
            )
            .optional())
    }

    fn map(&self, kind: &str, id: &str, local: &str) -> Result<(), String> {
        sql(self.tx.execute(
            "INSERT OR REPLACE INTO import_map (source, kind, source_id, local_id) VALUES (?1, ?2, ?3, ?4)",
            params![SOURCE, kind, id, local],
        ))?;
        Ok(())
    }

    fn read_json(&mut self, path: &Path, max: u64, what: &str) -> Option<Value> {
        let r = (|| -> Result<Value, String> {
            let m = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
            if !m.is_file() {
                return Err("not a regular file".into());
            }
            if m.len() > max {
                return Err(format!("larger than {max} bytes"));
            }
            let b = std::fs::read(path).map_err(|e| e.to_string())?;
            serde_json::from_slice(&b).map_err(|e| format!("malformed JSON ({e})"))
        })();
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.st.files_skipped += 1;
                if self.st.file_problems.len() < 20 {
                    self.st.file_problems.push(format!("{what}: {e}"));
                }
                None
            }
        }
    }

    fn import(&mut self, root: &Path) -> Result<(), String> {
        let users = self.read_meta(root, "users.json", "users")?;
        let channels = self.read_meta(root, "channels.json", "channels")?;
        if users.len() as u64 > self.lim.max_users {
            return Err(format!("too many users (limit {})", self.lim.max_users));
        }
        if channels.len() as u64 > self.lim.max_channels {
            return Err(format!(
                "too many channels (limit {})",
                self.lim.max_channels
            ));
        }
        self.st.users_in_source = users.len() as u64;
        for u in &users {
            if let Some(id) = str_of(u, "id") {
                self.ensure_user(id, Some(u))?;
            }
        }
        // Channels listed, then folders that are not listed.
        let mut seen = std::collections::HashSet::new();
        let mut chans: Vec<(String, String, Value)> = Vec::new();
        for c in channels {
            let Some(name) = str_of(&c, "name").map(str::to_owned) else {
                continue;
            };
            let id = str_of(&c, "id").map_or_else(|| format!("dir:{name}"), str::to_owned);
            seen.insert(name.clone());
            chans.push((id, name, c));
        }
        let mut dirs: Vec<String> = std::fs::read_dir(root)
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| !seen.contains(n) && !n.starts_with('.'))
            .collect();
        dirs.sort();
        for d in dirs {
            let v = serde_json::json!({ "name": d });
            chans.push((format!("dir:{d}"), d, v));
        }
        if chans.len() as u64 > self.lim.max_channels {
            return Err(format!(
                "too many channels (limit {})",
                self.lim.max_channels
            ));
        }
        // Every conversation exists before any text is converted, so
        // channel mentions resolve.
        let mut local = Vec::new();
        for (id, name, v) in &chans {
            local.push(self.ensure_channel(id, name, v)?);
        }
        for ((id, name, _), conv) in chans.iter().zip(&local) {
            self.import_channel(root, id, name, conv)?;
        }
        Ok(())
    }

    fn read_meta(&mut self, root: &Path, file: &str, key: &str) -> Result<Vec<Value>, String> {
        let p = root.join(file);
        if !p.exists() {
            return Ok(Vec::new());
        }
        let max = self.lim.max_meta_bytes;
        let v = self.read_json(&p, max, file).ok_or_else(|| {
            format!(
                "{file}: unreadable ({})",
                self.st.file_problems.last().cloned().unwrap_or_default()
            )
        })?;
        match v {
            Value::Array(a) => Ok(a),
            Value::Object(mut o) => match o.remove(key) {
                Some(Value::Array(a)) => Ok(a),
                _ => Err(format!("{file}: expected a list")),
            },
            _ => Err(format!("{file}: expected a list")),
        }
    }

    // ---- people ----

    fn ensure_user(&mut self, src: &str, entry: Option<&Value>) -> Result<String, String> {
        if let Some(l) = self.users.get(src) {
            return Ok(l.clone());
        }
        let empty = Value::Null;
        let e = entry.unwrap_or(&empty);
        let local = if let Some(l) = self.mapped("user", src)? {
            if entry.is_some() {
                self.st.users_matched_import += 1;
            }
            l
        } else {
            let email = str_of(e, "email")
                .or_else(|| e.pointer("/profile/email").and_then(Value::as_str))
                .map(|s| s.trim().to_lowercase())
                .filter(|s| s.contains('@') && s.len() <= 254 && !s.chars().any(char::is_control));
            let found: Option<String> = match &email {
                Some(m) => sql(self
                    .tx
                    .query_row("SELECT id FROM users WHERE email = ?1", [m], |r| r.get(0))
                    .optional())?,
                None => None,
            };
            let id = match found {
                Some(id) => {
                    self.st.users_matched_email += 1;
                    id
                }
                None => self.create_user(src, e, email)?,
            };
            self.map("user", src, &id)?;
            id
        };
        sql(self.tx.execute(
            "INSERT OR IGNORE INTO memberships (workspace, user, role, joined) VALUES (?1, ?2, 'member', ?3)",
            params![self.ws, local, self.now as i64],
        ))?;
        self.users.insert(src.to_owned(), local.clone());
        Ok(local)
    }

    fn create_user(
        &mut self,
        src: &str,
        e: &Value,
        email: Option<String>,
    ) -> Result<String, String> {
        let real = e
            .get("real_name")
            .and_then(Value::as_str)
            .or_else(|| e.pointer("/profile/real_name").and_then(Value::as_str))
            .map(|s| clean(s, 100))
            .filter(|s| !s.is_empty());
        let name = str_of(e, "name").map(|s| clean(s, 100));
        let display = real
            .clone()
            .or(name.clone())
            .unwrap_or_else(|| format!("imported {src}"));
        let base = slug(
            &name.unwrap_or_else(|| {
                if e.is_null() {
                    format!("imported-{src}")
                } else {
                    format!("user-{src}")
                }
            }),
            40,
            true,
        );
        let base = if base.is_empty() {
            "user".to_owned()
        } else {
            base
        };
        let mut handle = base.clone();
        let mut n = 1;
        while sql(self
            .tx
            .query_row("SELECT 1 FROM users WHERE handle = ?1", [&handle], |_| {
                Ok(())
            })
            .optional())?
        .is_some()
        {
            n += 1;
            handle = format!("{base}-{n}");
        }
        let id = new_id(prefix::USER);
        let bot = e.get("is_bot").and_then(Value::as_bool).unwrap_or(false);
        sql(self.tx.execute(
            "INSERT INTO users (id, handle, email, display_name, real_name, is_bot, org_role, deactivated, created)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'member', 1, ?7)",
            params![id, handle, email, display, real, bot, self.now as i64],
        ))?;
        if e.is_null() {
            self.st.users_placeholder += 1;
        } else {
            self.st.users_created += 1;
        }
        Ok(id)
    }

    // ---- conversations ----

    fn ensure_channel(&mut self, src: &str, name: &str, v: &Value) -> Result<String, String> {
        if let Some(l) = self.mapped("conv", src)? {
            self.st.channels_known += 1;
            self.convs.insert(src.to_owned(), l.clone());
            self.add_members(&l, v)?;
            return Ok(l);
        }
        let private = ["is_private", "is_group", "is_mpim", "is_im"]
            .iter()
            .any(|k| v.get(k).and_then(Value::as_bool) == Some(true));
        let base = slug(name, 80, false);
        let base = if base.is_empty() {
            format!("channel-{}", self.st.channels_created + 1)
        } else {
            base
        };
        let mut cname = base.clone();
        let mut n = 1;
        while sql(self
            .tx
            .query_row(
                "SELECT 1 FROM conversations WHERE workspace = ?1 AND lower(name) = ?2 AND kind IN ('channel', 'private')",
                params![self.ws, cname],
                |_| Ok(()),
            )
            .optional())?
        .is_some()
        {
            n += 1;
            cname = format!("{base}-{n}");
        }
        if n > 1 {
            self.st.channels_reused += 1;
        }
        let text = |k: &str| -> String {
            match v.get(k) {
                Some(Value::String(s)) => clean(s, 250),
                Some(o) => o
                    .get("value")
                    .and_then(Value::as_str)
                    .map_or_else(String::new, |s| clean(s, 250)),
                None => String::new(),
            }
        };
        let created = v
            .get("created")
            .and_then(Value::as_u64)
            .filter(|s| *s < 100_000_000_000)
            .map_or(self.now, |s| s * 1_000_000);
        let creator = match str_of(v, "creator") {
            Some(c) if self.users.contains_key(c) => self.users.get(c).cloned(),
            _ => None,
        };
        let id = new_id(prefix::CONVERSATION);
        sql(self.tx.execute(
            "INSERT INTO conversations (id, workspace, kind, name, topic, purpose, created, creator, archived)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id, self.ws, if private { "private" } else { "channel" }, cname,
                text("topic"), text("purpose"), created as i64, creator,
                v.get("is_archived").and_then(Value::as_bool).unwrap_or(false)
            ],
        ))?;
        self.map("conv", src, &id)?;
        self.convs.insert(src.to_owned(), id.clone());
        self.st.channels_created += 1;
        self.add_members(&id, v)?;
        Ok(id)
    }

    fn add_members(&mut self, conv: &str, v: &Value) -> Result<(), String> {
        let members: Vec<String> = v
            .get("members")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .take(100_000)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        for m in members {
            let u = self.ensure_user(&m, None)?;
            self.join(conv, &u)?;
        }
        Ok(())
    }

    fn join(&self, conv: &str, user: &str) -> Result<(), String> {
        sql(self.tx.execute(
            "INSERT OR IGNORE INTO conversation_members (conversation, user, joined, last_read) VALUES (?1, ?2, ?3, 0)",
            params![conv, user, self.now as i64],
        ))?;
        Ok(())
    }

    // ---- messages ----

    fn import_channel(
        &mut self,
        root: &Path,
        src: &str,
        name: &str,
        conv: &str,
    ) -> Result<(), String> {
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
            return Ok(());
        }
        let dir = root.join(name);
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return Ok(());
        };
        let mut files: Vec<PathBuf> = rd
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("json"))
            .collect();
        files.sort();
        if files.len() as u64 > self.lim.max_files_per_channel {
            self.st.files_skipped += files.len() as u64 - self.lim.max_files_per_channel;
            files.truncate(self.lim.max_files_per_channel as usize);
        }
        let private: bool = sql(self.tx.query_row(
            "SELECT kind = 'private' FROM conversations WHERE id = ?1",
            [conv],
            |r| r.get(0),
        ))?;
        let before = self.st.imported;
        let mut last = 0u64;
        for f in files {
            let max = self.lim.max_file_bytes;
            let label = format!(
                "{name}/{}",
                f.file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            );
            let Some(v) = self.read_json(&f, max, &label) else {
                continue;
            };
            let list = match v {
                Value::Array(a) => a,
                Value::Object(mut o) => match o.remove("messages") {
                    Some(Value::Array(a)) => a,
                    _ => {
                        self.st.files_skipped += 1;
                        continue;
                    }
                },
                _ => {
                    self.st.files_skipped += 1;
                    continue;
                }
            };
            let mut items: Vec<(u64, &Value)> = Vec::new();
            for m in &list {
                self.st.total_messages += 1;
                if self.st.total_messages > self.lim.max_messages {
                    return Err(format!(
                        "too many messages (limit {})",
                        self.lim.max_messages
                    ));
                }
                match str_of(m, "ts").and_then(parse_ts) {
                    // A time in the future would push every later post of the
                    // conversation after it.
                    Some(t) if t > self.now.saturating_add(MAX_FUTURE_SKEW_US) => {
                        self.skip("timestamp in the future");
                    }
                    Some(t) => items.push((t, m)),
                    None => self.skip("bad timestamp"),
                }
            }
            items.sort_by_key(|(t, _)| *t);
            for (t, m) in items {
                if let Some(ts) = self.message(src, conv, private, t, m)? {
                    last = last.max(ts);
                }
            }
        }
        if last > 0 {
            sql(self.tx.execute(
                "UPDATE conversations SET last_ts = max(last_ts, ?2) WHERE id = ?1",
                params![conv, last as i64],
            ))?;
            // History is not unread.
            if self.st.imported > before {
                sql(self.tx.execute(
                    "UPDATE conversation_members SET last_read = max(last_read, ?2) WHERE conversation = ?1",
                    params![conv, last as i64],
                ))?;
            }
        }
        Ok(())
    }

    fn skip(&mut self, why: &str) {
        *self.st.skipped.entry(why.to_owned()).or_default() += 1;
    }

    /// Returns the local `ts` when the message was imported.
    fn message(
        &mut self,
        chan: &str,
        conv: &str,
        private: bool,
        ts: u64,
        m: &Value,
    ) -> Result<Option<u64>, String> {
        let ts_src = str_of(m, "ts").unwrap_or_default().to_owned();
        let key = format!("{chan}/{ts_src}");
        if self.mapped("msg", &key)?.is_some() {
            self.st.already += 1;
            return Ok(None);
        }
        let subtype = str_of(m, "subtype").unwrap_or("");
        let system = matches!(
            subtype,
            "channel_join"
                | "channel_leave"
                | "channel_topic"
                | "channel_purpose"
                | "channel_name"
                | "channel_archive"
                | "channel_unarchive"
                | "group_join"
                | "group_leave"
        );
        let normal = matches!(
            subtype,
            "" | "thread_broadcast" | "me_message" | "bot_message" | "file_share"
        );
        if !system && !normal {
            self.skip(&format!("subtype {}", clean(subtype, 40)));
            return Ok(None);
        }
        let author = match str_of(m, "user") {
            Some(u) => Some(self.ensure_user(&clean(u, 64), None)?),
            None => None,
        };
        if author.is_none() && !system {
            self.skip("no author");
            return Ok(None);
        }
        let mut text = m
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if text.len() > self.max_text {
            let mut n = self.max_text;
            while !text.is_char_boundary(n) {
                n -= 1;
            }
            text.truncate(n);
            self.st.truncated += 1;
        }
        // Reactions and files name people before the conversion borrows maps.
        let mut reactions: Vec<(String, Vec<String>)> = Vec::new();
        if let Some(rs) = m.get("reactions").and_then(Value::as_array) {
            for r in rs.iter().take(50) {
                let Some(name) = str_of(r, "name") else {
                    continue;
                };
                let name = name.split("::").next().unwrap_or(name);
                if name.is_empty()
                    || name.len() > 64
                    || !name.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || b"_+-".contains(&b)
                    })
                {
                    continue;
                }
                let mut us = Vec::new();
                for u in r
                    .get("users")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .take(1000)
                {
                    if let Some(u) = u.as_str() {
                        us.push(self.ensure_user(&clean(u, 64), None)?);
                    }
                }
                if !us.is_empty() {
                    reactions.push((format!(":{name}:"), us));
                }
            }
        }
        let mut links: Vec<(String, String)> = Vec::new();
        for f in m
            .get("files")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(20)
        {
            let url = ["url_private", "permalink", "url"]
                .iter()
                .find_map(|k| str_of(f, k))
                .filter(|u| {
                    (u.starts_with("https://") || u.starts_with("http://"))
                        && !u.chars().any(|c| c.is_whitespace() || c.is_control())
                });
            match url {
                Some(u) => {
                    let n = str_of(f, "name")
                        .or_else(|| str_of(f, "title"))
                        .map_or_else(|| "file".to_owned(), |n| clean(n, 120));
                    links.push((u.to_owned(), if n.is_empty() { "file".into() } else { n }));
                }
                None => self.st.files_unlinked += 1,
            }
        }
        if text.trim().is_empty() && links.is_empty() {
            self.skip("empty");
            return Ok(None);
        }
        let mut content = {
            let users = &self.users;
            let convs = &self.convs;
            let u = |id: &str| users.get(id).cloned();
            let c = |id: &str| convs.get(id).cloned();
            markup::convert(
                &text,
                &markup::Ctx {
                    user: &u,
                    conversation: &c,
                },
            )
        };
        if text.trim().is_empty() {
            content.blocks.clear();
        }
        if !links.is_empty() {
            let mut inlines = Vec::new();
            for (n, (url, name)) in links.iter().enumerate() {
                if n > 0 {
                    inlines.push(Inline::LineBreak {});
                }
                inlines.push(Inline::Link {
                    url: url.clone(),
                    inlines: vec![Inline::Text {
                        text: name.clone(),
                        style: TextStyle::default(),
                    }],
                });
            }
            content.blocks.push(Block::Paragraph { inlines });
            self.st.file_links += links.len() as u64;
        }
        let plain = plain_text(&content);
        // Thread parent.
        let mut root_ts: Option<u64> = None;
        if let Some(t) = str_of(m, "thread_ts")
            && t != ts_src
        {
            let parent = self
                .mapped("msg", &format!("{chan}/{t}"))?
                .and_then(|l| l.parse::<u64>().ok());
            match parent {
                Some(p) => root_ts = Some(p),
                None => self.st.orphan_replies += 1,
            }
        }
        // A free `ts` at or after the source one.
        let mut local = ts;
        while sql(self.tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE conversation = ?1 AND ts = ?2)",
            params![conv, local as i64],
            |r| r.get::<_, bool>(0),
        ))? {
            local += 1;
        }
        let edited = m.get("edited").filter(|e| !e.is_null()).map(|e| {
            e.get("ts")
                .and_then(Value::as_str)
                .and_then(parse_ts)
                .unwrap_or(local)
        });
        let broadcast = root_ts.is_some()
            && (subtype == "thread_broadcast"
                || m.get("reply_broadcast").and_then(Value::as_bool) == Some(true));
        sql(self.tx.execute(
            "INSERT INTO messages (conversation, ts, uuid, author, kind, content_json, text, thread_root, broadcast, edited)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                conv, local as i64, new_id(prefix::MESSAGE), author,
                if system { "system" } else { "user" },
                serde_json::to_string::<Content>(&content).map_err(|e| e.to_string())?,
                plain, root_ts.map(|r| r as i64), broadcast, edited.map(|e| e as i64)
            ],
        ))?;
        if let Some(r) = root_ts {
            sql(self.tx.execute(
                "UPDATE messages SET reply_count = reply_count + 1, latest_reply = max(coalesce(latest_reply, 0), ?3)
                 WHERE conversation = ?1 AND ts = ?2",
                params![conv, r as i64, local as i64],
            ))?;
            self.st.replies += 1;
        }
        for (emoji, users) in &reactions {
            for u in users {
                let n = sql(self.tx.execute(
                    "INSERT OR IGNORE INTO reactions (conversation, ts, emoji, user, created) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![conv, local as i64, emoji, u, local as i64],
                ))?;
                self.st.reactions += n as u64;
            }
        }
        if let (Some(a), true) = (&author, private) {
            self.join(conv, a)?;
        }
        if edited.is_some() {
            self.st.edited += 1;
        }
        if system {
            self.st.system_notes += 1;
        }
        self.map("msg", &key, &local.to_string())?;
        self.st.imported += 1;
        Ok(Some(local))
    }

    fn report(&self, dry: bool) -> String {
        let s = &self.st;
        let mut r = String::new();
        let mut line = |l: String| {
            r.push_str(&l);
            r.push('\n');
        };
        line(if dry {
            "channel-json import (dry run, nothing written)".into()
        } else {
            "channel-json import".into()
        });
        line(format!("users in source: {}", s.users_in_source));
        line(format!("users matched by email: {}", s.users_matched_email));
        line(format!(
            "users matched by an earlier import: {}",
            s.users_matched_import
        ));
        line(format!(
            "users created: {} (deactivated until invited, no credentials)",
            s.users_created
        ));
        line(format!(
            "users created for unknown ids: {}",
            s.users_placeholder
        ));
        line(format!("channels created: {}", s.channels_created));
        line(format!("channels already imported: {}", s.channels_known));
        if s.channels_reused > 0 {
            line(format!(
                "channels renamed because the name was taken: {}",
                s.channels_reused
            ));
        }
        line(format!("messages imported: {}", s.imported));
        line(format!("messages already imported: {}", s.already));
        line(format!(
            "  of which system notes: {}, thread replies: {}, edited: {}, reactions: {}, file links: {}",
            s.system_notes, s.replies, s.edited, s.reactions, s.file_links
        ));
        if s.orphan_replies > 0 {
            line(format!(
                "thread replies whose parent was not found (kept as messages): {}",
                s.orphan_replies
            ));
        }
        if s.files_unlinked > 0 {
            line(format!(
                "file references without a usable link: {}",
                s.files_unlinked
            ));
        }
        if s.truncated > 0 {
            line(format!("messages cut to the size limit: {}", s.truncated));
        }
        let total: u64 = s.skipped.values().sum();
        let detail: Vec<String> = s.skipped.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        line(format!(
            "messages skipped: {total}{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!(" ({})", detail.join(", "))
            }
        ));
        line(format!("files skipped: {}", s.files_skipped));
        for p in &s.file_problems {
            line(format!("  {p}"));
        }
        r
    }
}
