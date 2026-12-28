//! Import of an archive (a directory or a `.tar`) into an empty or existing
//! organisation. One write transaction: either everything lands or nothing.
//! Source ids are recorded in `import_map`, so a second run finds what the
//! first created and adds nothing.
//!
//! Hostile input is expected: a tar is extracted into a staging directory
//! under the data directory by the strict reader of [`super::tar`] (safe
//! names, no links, bounded sizes), every JSON line is bounded and parsed,
//! every record is validated, and a bad record is skipped and counted. A file
//! the blob store does not take is not a bad record: it ends the import.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::store::db::{Connection, OptionalExtension, params};
use parla_server_ext::{BlobBody, BlobStore};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::tar::is_hex64;
use super::{
    ArchiveError, ENTITIES, FORMAT, MAX_COUNT, MAX_ENTRY_BYTES, MAX_LINE, Manifest, VERSION,
};
use crate::store::{SqliteStorage, Storage, StoreError, files_of, new_id};

/// How far past the import time a message may be dated (clock skew between
/// the source and this server); later ones are skipped and counted.
const MAX_FUTURE_SKEW_US: u64 = 3_600 * 1_000_000;

#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    pub dry_run: bool,
    /// A JSON object mapping a source user (id, email or handle) to a local
    /// user (id or email).
    pub map_users: Option<PathBuf>,
    /// Keep the roles of the archive for accounts the import creates.
    pub keep_roles: bool,
    /// The label of the id mapping; the default derives from the archive.
    pub source: Option<String>,
    /// Keep the `approved` state of imported link domains; without it they
    /// arrive pending and an admin approves them again.
    pub approve_link_domains: bool,
}

#[derive(Debug, Default)]
pub struct Report {
    pub dry_run: bool,
    pub created: BTreeMap<String, u64>,
    pub existing: BTreeMap<String, u64>,
    pub skipped: BTreeMap<String, u64>,
    /// The first few reasons, for the operator.
    pub reasons: Vec<String>,
    /// Things dropped from records that were imported all the same.
    pub notes: Vec<String>,
}

impl Report {
    fn add(map: &mut BTreeMap<String, u64>, k: &str) {
        *map.entry(k.to_owned()).or_default() += 1;
    }
    fn skip(&mut self, entity: &str, line: u64, why: &str) {
        Self::add(&mut self.skipped, entity);
        if self.reasons.len() < 50 {
            self.reasons.push(format!("{entity} line {line}: {why}"));
        }
    }
    /// A note for the operator about something dropped from a record that
    /// was otherwise imported.
    fn warn(&mut self, msg: &str) {
        if self.notes.len() < 50 {
            self.notes.push(msg.to_owned());
        }
    }
    pub fn total_created(&self) -> u64 {
        self.created.values().sum()
    }
    pub fn summary(&self) -> String {
        let mut s = String::new();
        if self.dry_run {
            s.push_str("dry run: nothing was written\n");
        }
        for name in ENTITIES.iter().copied().chain(["blobs"]) {
            let (c, e, k) = (
                self.created.get(name).copied().unwrap_or(0),
                self.existing.get(name).copied().unwrap_or(0),
                self.skipped.get(name).copied().unwrap_or(0),
            );
            if c + e + k > 0 {
                s.push_str(&format!(
                    "{name}: {c} created, {e} already present, {k} skipped\n"
                ));
            }
        }
        for r in &self.reasons {
            s.push_str(&format!("skipped {r}\n"));
        }
        for n in &self.notes {
            s.push_str(&format!("warning {n}\n"));
        }
        s
    }
}

enum Outcome {
    Created,
    Existing,
}

struct Staging(Option<PathBuf>);
impl Drop for Staging {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_dir_all(p);
        }
    }
}

pub async fn import(
    storage: Arc<dyn Storage>,
    data_dir: PathBuf,
    src: PathBuf,
    opts: ImportOptions,
) -> Result<Report, ArchiveError> {
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let sq = storage
            .as_any()
            .downcast_ref::<SqliteStorage>()
            .ok_or("import needs the SQLite storage")?;
        let blobs = files_of(&*storage).and_then(|f| f.blobs()).ok();
        import_sync(sq, blobs, &handle, &data_dir, &src, &opts)
    })
    .await
    .map_err(|e| format!("import task: {e}"))?
}

fn read_manifest(root: &Path) -> Result<Manifest, ArchiveError> {
    let p = root.join("manifest.json");
    let meta = fs::metadata(&p).map_err(|_| "the archive has no manifest.json".to_owned())?;
    if meta.len() > 64 * 1024 * 1024 {
        return Err("the archive manifest is too large".into());
    }
    let m: Manifest = serde_json::from_slice(&fs::read(&p).map_err(|e| e.to_string())?)
        .map_err(|e| format!("the archive manifest is not valid: {e}"))?;
    if m.format != FORMAT {
        return Err(format!(
            "not a parla archive (format `{}`)",
            m.format.escape_debug()
        ));
    }
    if m.version == 0 || m.version > VERSION {
        return Err(format!(
            "unsupported archive version {} (this server reads up to {VERSION})",
            m.version
        ));
    }
    for (k, n) in &m.counts {
        if *n > MAX_COUNT {
            return Err(format!(
                "absurd record count for `{}` in the manifest: {n}",
                k.escape_debug()
            ));
        }
    }
    for (name, want) in &m.files {
        let known = ENTITIES.iter().any(|e| *name == format!("{e}.jsonl"));
        if !known {
            return Err(format!(
                "the manifest names an unknown file `{}`",
                name.escape_debug()
            ));
        }
        let path = root.join(name);
        if !path.exists() {
            continue;
        }
        let mut f = File::open(&path).map_err(|e| e.to_string())?;
        let got = hash_reader(&mut f)?;
        if &got != want {
            return Err(format!(
                "hash mismatch for {name}: the archive is damaged or was altered"
            ));
        }
    }
    Ok(m)
}

fn hash_reader(r: &mut impl Read) -> Result<String, ArchiveError> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(super::export::hex(&h.finalize()))
}

fn import_sync(
    sq: &SqliteStorage,
    blobs: Option<Arc<dyn BlobStore>>,
    handle: &tokio::runtime::Handle,
    data_dir: &Path,
    src: &Path,
    opts: &ImportOptions,
) -> Result<Report, ArchiveError> {
    let meta = fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?;
    let mut stage = Staging(None);
    let root: PathBuf = if meta.is_dir() {
        src.to_owned()
    } else {
        let p = data_dir.join(format!("import-{}", new_id("t_")));
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&p)
            .map_err(|e| format!("{}: {e}", p.display()))?;
        stage.0 = Some(p.clone());
        super::tar::extract(src, &p)?;
        p
    };
    let manifest = read_manifest(&root)?;
    let user_map = match &opts.map_users {
        Some(p) => load_user_map(p)?,
        None => HashMap::new(),
    };
    // The label of the id mapping is the operator's (`--source`) or derived
    // from the archive's own manifest hash, never a name the archive claims:
    // an archive must not be able to land on another import's mapping.
    let label = match &opts.source {
        Some(l) => {
            if l.is_empty() || l.len() > 64 || l.chars().any(char::is_control) {
                return Err("--source is 1 to 64 printable characters".into());
            }
            l.clone()
        }
        None => {
            let mut f = File::open(root.join("manifest.json")).map_err(|e| e.to_string())?;
            hash_reader(&mut f)?[..16].to_owned()
        }
    };
    let source = format!("archive:{label}");
    let mut fatal: Option<ArchiveError> = None;
    let mut report = Report {
        dry_run: opts.dry_run,
        ..Report::default()
    };
    let r = sq.write_across_io(|t| {
        let mut cx = Cx {
            c: t.conn,
            now: t.now,
            source: &source,
            root: &root,
            manifest: &manifest,
            rep: &mut report,
            user_map: &user_map,
            blobs: blobs.clone(),
            handle,
            store_failed: false,
            dry: opts.dry_run,
            fresh_org: false,
            keep_roles: opts.keep_roles,
            approve_link_domains: opts.approve_link_domains,
            limits: t.limits,
        };
        match cx.run() {
            Ok(()) => {}
            Err(e) => {
                fatal = Some(e);
                return Err(StoreError::Internal("import failed".into()));
            }
        }
        if opts.dry_run {
            return Err(StoreError::Internal("dry run".into()));
        }
        Ok(())
    });
    if let Some(e) = fatal {
        return Err(e);
    }
    match r {
        Ok(_) => Ok(report),
        Err(StoreError::Internal(m)) if opts.dry_run && m == "dry run" => Ok(report),
        Err(e) => Err(e.to_string()),
    }
}

fn load_user_map(p: &Path) -> Result<HashMap<String, String>, ArchiveError> {
    let meta = fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if meta.len() > 16 * 1024 * 1024 {
        return Err("--map-users file is too large".into());
    }
    let v: Value = serde_json::from_slice(&fs::read(p).map_err(|e| e.to_string())?)
        .map_err(|e| format!("--map-users: malformed JSON: {e}"))?;
    let o = v.as_object().ok_or("--map-users must be a JSON object")?;
    o.iter()
        .map(|(k, v)| {
            v.as_str()
                .map(|s| (k.to_lowercase(), s.to_owned()))
                .ok_or_else(|| "--map-users values must be strings".to_owned())
        })
        .collect()
}

struct Cx<'a> {
    c: &'a Connection<'a>,
    now: u64,
    source: &'a str,
    root: &'a Path,
    manifest: &'a Manifest,
    rep: &'a mut Report,
    user_map: &'a HashMap<String, String>,
    blobs: Option<Arc<dyn BlobStore>>,
    handle: &'a tokio::runtime::Handle,
    /// The blob store refused or lost a file: the whole import fails.
    store_failed: bool,
    dry: bool,
    fresh_org: bool,
    keep_roles: bool,
    approve_link_domains: bool,
    limits: &'a crate::store::StoreLimits,
}

fn s<'v>(v: &'v Value, k: &str) -> Option<&'v str> {
    v.get(k).and_then(Value::as_str)
}
fn n(v: &Value, k: &str) -> Option<i64> {
    v.get(k).and_then(Value::as_i64)
}
fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}
/// A retention period in days, bounded to what the API accepts (1 to 36500);
/// zero or less means none.
fn days(v: &Value, k: &str) -> Option<i64> {
    n(v, k).filter(|d| *d >= 1).map(|d| d.min(36_500))
}
fn req<'v>(v: &'v Value, k: &str) -> Result<&'v str, String> {
    s(v, k)
        .filter(|x| !x.is_empty() && x.len() <= 4096)
        .ok_or_else(|| format!("missing or invalid `{k}`"))
}
fn db(e: rusqlite::Error) -> String {
    e.to_string()
}

impl Cx<'_> {
    fn map_get(&self, kind: &str, id: &str) -> Option<String> {
        self.c
            .prepare_cached("SELECT local_id FROM import_map WHERE source = ?1 AND kind = ?2 AND source_id = ?3")
            .ok()?
            .query_row(params![self.source, kind, id], |r| r.get(0))
            .optional()
            .ok()?
    }

    fn map_put(&self, kind: &str, id: &str, local: &str) -> Result<(), String> {
        self.c
            .prepare_cached("INSERT OR REPLACE INTO import_map (source, kind, source_id, local_id) VALUES (?1, ?2, ?3, ?4)")
            .and_then(|mut st| st.execute(params![self.source, kind, id, local]))
            .map(|_| ())
            .map_err(db)
    }

    /// Whether a document or list of workspace `ws` may sit in `conv`: a
    /// conversation of the same workspace that the import just created or a
    /// public channel; never a private channel, direct conversation or
    /// group that was already there, nor another workspace's.
    fn may_attach_to(&self, conv: &str, ws: &str) -> Result<(), String> {
        let ok: bool = self
            .c
            .query_row(
                "SELECT c.workspace = ?2 AND (c.kind = 'channel'
                        OR EXISTS (SELECT 1 FROM imp_conv_new n WHERE n.id = c.id))
                 FROM conversations c WHERE c.id = ?1",
                params![conv, ws],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)?
            .unwrap_or(false);
        if ok {
            Ok(())
        } else {
            Err("the conversation is not one this import may attach to".into())
        }
    }

    fn exists(&self, table: &str, id: &str) -> bool {
        self.c
            .query_row(
                &format!("SELECT 1 FROM {table} WHERE id = ?1"),
                [id],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
            .is_some()
    }

    /// The source id when it is free locally, else a new id with `prefix`.
    fn fresh_id(&self, table: &str, id: &str, prefix: &str) -> String {
        if self.exists(table, id) {
            new_id(prefix)
        } else {
            id.to_owned()
        }
    }

    fn mapped(&self, kind: &str, id: Option<&str>) -> Option<String> {
        id.and_then(|i| self.map_get(kind, i))
    }

    fn run(&mut self) -> Result<(), ArchiveError> {
        self.c
            .execute_batch(
                "CREATE TEMP TABLE IF NOT EXISTS imp_conv (id TEXT PRIMARY KEY);
                 CREATE TEMP TABLE IF NOT EXISTS imp_ws (id TEXT PRIMARY KEY);
                 CREATE TEMP TABLE IF NOT EXISTS imp_msg (conversation TEXT NOT NULL, ts INTEGER NOT NULL, PRIMARY KEY (conversation, ts));
                 CREATE TEMP TABLE IF NOT EXISTS imp_fwd (conversation TEXT NOT NULL, ts INTEGER NOT NULL, src_conv TEXT NOT NULL, src_ts INTEGER NOT NULL);
                 CREATE TEMP TABLE IF NOT EXISTS imp_user (id TEXT PRIMARY KEY);
                 CREATE TEMP TABLE IF NOT EXISTS imp_conv_new (id TEXT PRIMARY KEY);
                 CREATE TEMP TABLE IF NOT EXISTS imp_vip (user TEXT NOT NULL, vip TEXT NOT NULL);
                 CREATE TEMP TABLE IF NOT EXISTS imp_guest (workspace TEXT NOT NULL, user TEXT NOT NULL, conv TEXT NOT NULL);
                 CREATE TEMP TABLE IF NOT EXISTS imp_poster (conversation TEXT NOT NULL, kind TEXT NOT NULL, subject TEXT NOT NULL);
                 DELETE FROM imp_user; DELETE FROM imp_conv_new;
                 DELETE FROM imp_vip; DELETE FROM imp_guest; DELETE FROM imp_poster;
                 DELETE FROM imp_conv; DELETE FROM imp_ws; DELETE FROM imp_msg; DELETE FROM imp_fwd;",
            )
            .map_err(db)?;
        // Organisation settings come along only into an organisation that
        // holds nothing yet.
        self.fresh_org = self
            .c
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM users) AND NOT EXISTS(SELECT 1 FROM workspaces)",
                [],
                |r| r.get(0),
            )
            .map_err(db)?;
        for entity in ENTITIES {
            self.entity(entity)?;
        }
        self.finish()
            .map_err(|e| format!("finishing the import: {e}"))
    }

    fn entity(&mut self, name: &'static str) -> Result<(), ArchiveError> {
        let file = format!("{name}.jsonl");
        let path = self.root.join(&file);
        if !path.exists() {
            return Ok(());
        }
        let declared = self.manifest.counts.get(name).copied();
        let mut r = BufReader::new(File::open(&path).map_err(|e| format!("{file}: {e}"))?);
        let mut line_no = 0u64;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let got = read_bounded_line(&mut r, &mut buf)
                .map_err(|e| format!("{file} line {}: {e}", line_no + 1))?;
            if !got {
                break;
            }
            line_no += 1;
            if declared.is_some_and(|d| line_no > d) {
                return Err(format!("{file} has more records than the manifest count"));
            }
            if buf.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let v: Value = serde_json::from_slice(&buf)
                .map_err(|e| format!("malformed JSON in {file} line {line_no}: {e}"))?;
            if !v.is_object() {
                return Err(format!(
                    "malformed JSON in {file} line {line_no}: not an object"
                ));
            }
            let out = match name {
                "workspaces" => self.workspace(&v),
                "users" => self.user(&v),
                "memberships" => self.membership(&v),
                "conversations" => self.conversation(&v),
                "conversation_members" => self.conv_member(&v),
                "files" => self.file(&v),
                "messages" => self.message(&v),
                "reactions" => self.reaction(&v),
                "pins" => self.pin(&v),
                "emoji" => self.emoji(&v),
                "user_groups" => self.user_group(&v),
                "bookmarks" => self.bookmark(&v),
                "documents" => self.document(&v),
                "document_revisions" => self.document_revision(&v),
                "lists" => self.list(&v),
                "list_rows" => self.list_row(&v),
                "list_row_comments" => self.list_row_comment(&v),
                "link_domains" => self.link_domain(&v),
                "settings" => self.setting(&v),
                _ => Ok(Outcome::Existing),
            };
            match out {
                Ok(Outcome::Created) => Report::add(&mut self.rep.created, name),
                Ok(Outcome::Existing) => Report::add(&mut self.rep.existing, name),
                // Not a bad record: the next files would fail too, and the
                // import would be saved without them.
                Err(why) if self.store_failed => {
                    return Err(format!("{file} line {line_no}: {why}"));
                }
                Err(why) => self.rep.skip(name, line_no, &why),
            }
        }
        if declared.is_some_and(|d| line_no < d) {
            return Err(format!("{file} has fewer records than the manifest count"));
        }
        Ok(())
    }

    fn workspace(&mut self, v: &Value) -> Result<Outcome, String> {
        let id = req(v, "id")?;
        let name = req(v, "name")?;
        if self.map_get("workspace", id).is_some() {
            return Ok(Outcome::Existing);
        }
        let local = self.fresh_id("workspaces", id, "w_");
        self.c
            .execute(
                "INSERT INTO workspaces (id, name, created, archived, retention_days, retention_public_days,
                                         retention_private_days, retention_direct_days, retention_files_days)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    local, name, n(v, "created").unwrap_or(self.now as i64), b(v, "archived"), days(v, "retention_days"),
                    days(v, "retention_public_days"), days(v, "retention_private_days"),
                    days(v, "retention_direct_days"), days(v, "retention_files_days"),
                ],
            )
            .map_err(db)?;
        self.c
            .execute("INSERT INTO imp_ws (id) VALUES (?1)", [&local])
            .map_err(db)?;
        self.map_put("workspace", id, &local)?;
        Ok(Outcome::Created)
    }

    fn user(&mut self, v: &Value) -> Result<Outcome, String> {
        let id = req(v, "id")?;
        if self.map_get("user", id).is_some() {
            return Ok(Outcome::Existing);
        }
        let email = s(v, "email")
            .map(|e| e.trim().to_lowercase())
            .filter(|e| !e.is_empty());
        let handle = req(v, "handle")?;
        // An explicit mapping wins, then the address.
        let keys = [
            Some(id.to_lowercase()),
            email.clone(),
            Some(handle.to_lowercase()),
        ];
        for k in keys.iter().flatten() {
            if let Some(target) = self.user_map.get(k) {
                let found: Option<String> = self
                    .c
                    .query_row(
                        "SELECT id FROM users WHERE id = ?1 OR lower(email) = lower(?1)",
                        [target],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db)?;
                let local = found
                    .ok_or_else(|| format!("--map-users target `{target}` is not a local user"))?;
                self.map_put("user", id, &local)?;
                return Ok(Outcome::Existing);
            }
        }
        if let Some(e) = &email {
            let found: Option<String> = self
                .c
                .query_row("SELECT id FROM users WHERE lower(email) = ?1", [e], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(db)?;
            if let Some(local) = found {
                self.map_put("user", id, &local)?;
                return Ok(Outcome::Existing);
            }
        }
        let local = self.fresh_id("users", id, "u_");
        // A new account holds no credential and stays deactivated until an
        // administrator invites or reactivates it; roles are never carried over.
        let mut h = handle.to_owned();
        let mut k = 1;
        while self
            .c
            .query_row("SELECT 1 FROM users WHERE handle = ?1", [&h], |_| Ok(()))
            .optional()
            .map_err(db)?
            .is_some()
        {
            k += 1;
            if k > 1000 {
                return Err("no free handle".into());
            }
            h = format!("{handle}-{k}");
        }
        self.c
            .execute(
                "INSERT INTO users (id, handle, email, display_name, real_name, title, pronouns, tz, locale,
                                    is_bot, org_role, deactivated, created, fields_json, fields_text, pronunciation)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'member', 1, ?11, ?12, ?13, ?14)",
                params![
                    local, h, email, s(v, "display_name").unwrap_or(handle), s(v, "real_name"), s(v, "title"),
                    s(v, "pronouns"), s(v, "tz"), s(v, "locale"), b(v, "is_bot"),
                    n(v, "created").unwrap_or(self.now as i64),
                    "{}", "",
                    s(v, "pronunciation").map(|p| p.chars().take(100).collect::<String>()).filter(|p| !p.is_empty()),
                ],
            )
            .map_err(db)?;
        // Profile field values belong to one workspace each (`workspace_fields`).
        let mut per_ws: Vec<(String, Vec<(String, String)>)> = vec![];
        let pairs = |m: &Value| -> Vec<(String, String)> {
            m.as_object()
                .map(|m| {
                    m.iter()
                        .filter_map(|(k, v)| {
                            let t = v.as_str()?;
                            (t.chars().count() <= 500 && !t.chars().any(char::is_control))
                                .then(|| (k.clone(), t.to_owned()))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        if let Some(by) = v.get("workspace_fields").and_then(Value::as_object) {
            for (ws, m) in by {
                if let Some(local_ws) = self.mapped("workspace", Some(ws)) {
                    per_ws.push((local_ws, pairs(m)));
                }
            }
        }
        for (ws, values) in per_ws {
            // A workspace that already exists keeps its own definitions: only
            // values of defined fields are stored. One created by this import
            // gets its definitions later (settings); `finish` prunes then.
            let fresh = self
                .c
                .query_row("SELECT 1 FROM imp_ws WHERE id = ?1", [&ws], |_| Ok(()))
                .optional()
                .map_err(db)?
                .is_some();
            let defined: Option<Vec<String>> = if fresh {
                None
            } else {
                Some(
                    crate::store::defined_fields(self.c, &ws)
                        .map_err(|e| e.to_string())?
                        .into_iter()
                        .map(|f| f.id)
                        .collect(),
                )
            };
            for (k, val) in values {
                if defined.as_ref().is_some_and(|d| !d.contains(&k)) {
                    continue;
                }
                crate::store::set_field_value(self.c, &ws, &local, &k, Some(&val))
                    .map_err(|e| e.to_string())?;
            }
        }
        // The synced preferences, when they pass the checks a patch does; an
        // invalid document is dropped and the report says so.
        if let Some(doc) = v.get("preferences").and_then(Value::as_object) {
            match crate::store::validate_prefs_document(doc) {
                Ok(()) => {
                    self.c
                        .execute(
                            "INSERT OR IGNORE INTO user_prefs (user, doc_json, updated) VALUES (?1, ?2, ?3)",
                            params![local, Value::Object(doc.clone()).to_string(), self.now as i64],
                        )
                        .map_err(db)?;
                }
                Err(why) => self.rep.warn(&format!(
                    "users: the preferences of {handle} were dropped ({why})"
                )),
            }
        }
        self.c
            .execute("INSERT OR IGNORE INTO imp_user (id) VALUES (?1)", [&local])
            .map_err(db)?;
        // The VIP list of an account the import creates; the people it names
        // may come later in the file, so it is resolved at the end.
        for vip in v
            .get("vips")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(100)
        {
            self.c
                .execute(
                    "INSERT INTO imp_vip (user, vip) VALUES (?1, ?2)",
                    params![local, vip],
                )
                .map_err(db)?;
        }
        self.map_put("user", id, &local)?;
        Ok(Outcome::Created)
    }

    fn membership(&mut self, v: &Value) -> Result<Outcome, String> {
        let ws = self
            .mapped("workspace", s(v, "workspace"))
            .ok_or("unknown workspace")?;
        let user = self.mapped("user", s(v, "user")).ok_or("unknown user")?;
        // Roles are not carried over unless the operator asks, and then only
        // for accounts this import created: an existing person's role is
        // never raised by an archive.
        let fresh_user = self
            .c
            .query_row("SELECT 1 FROM imp_user WHERE id = ?1", [&user], |_| Ok(()))
            .optional()
            .map_err(db)?
            .is_some();
        let role = if self.keep_roles && fresh_user {
            s(v, "role")
                .filter(|r| matches!(*r, "owner" | "admin" | "member" | "guest"))
                .unwrap_or("member")
        } else {
            "member"
        };
        // The kind of a guest goes with the role; the conversation of a
        // single-conversation guest is resolved once conversations exist.
        let guest_kind = match (role, s(v, "guest_kind")) {
            ("guest", Some(k @ ("multi" | "single"))) => k,
            _ => "multi",
        };
        let n = self
            .c
            .execute(
                "INSERT OR IGNORE INTO memberships (workspace, user, role, joined, guest_kind) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![ws, user, role, n(v, "joined").unwrap_or(self.now as i64), guest_kind],
            )
            .map_err(db)?;
        if n > 0 && role == "guest" && guest_kind == "single" {
            // Settled once the conversations are known; a single-conversation
            // guest without a usable conversation becomes a multi guest.
            self.c
                .execute(
                    "INSERT INTO imp_guest (workspace, user, conv) VALUES (?1, ?2, ?3)",
                    params![ws, user, s(v, "guest_conv").unwrap_or("")],
                )
                .map_err(db)?;
        }
        Ok(if n > 0 {
            Outcome::Created
        } else {
            Outcome::Existing
        })
    }

    fn conversation(&mut self, v: &Value) -> Result<Outcome, String> {
        let id = req(v, "id")?;
        if self.map_get("conversation", id).is_some() {
            return Ok(Outcome::Existing);
        }
        let ws = self
            .mapped("workspace", s(v, "workspace"))
            .ok_or("unknown workspace")?;
        let kind = req(v, "kind")?;
        if !matches!(kind, "channel" | "private" | "direct" | "group") {
            return Err(format!(
                "unknown conversation kind `{}`",
                kind.escape_debug()
            ));
        }
        let name = s(v, "name").filter(|x| !x.is_empty());
        // A channel of the same name merges into the existing one.
        if let (Some(nm), "channel" | "private") = (name, kind) {
            let found: Option<String> = self
                .c
                .query_row(
                    "SELECT id FROM conversations WHERE workspace = ?1 AND lower(name) = lower(?2) AND kind IN ('channel','private')",
                    params![ws, nm],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db)?;
            if let Some(local) = found {
                self.map_put("conversation", id, &local)?;
                self.c
                    .execute("INSERT OR IGNORE INTO imp_conv (id) VALUES (?1)", [&local])
                    .map_err(db)?;
                return Ok(Outcome::Existing);
            }
        }
        let local = self.fresh_id("conversations", id, "c_");
        let general = b(v, "is_general")
            && self
                .c
                .query_row(
                    "SELECT 1 FROM conversations WHERE workspace = ?1 AND is_general = 1",
                    [&ws],
                    |_| Ok(()),
                )
                .optional()
                .map_err(db)?
                .is_none();
        self.c
            .execute(
                "INSERT INTO conversations (id, workspace, kind, name, topic, purpose, created, creator, archived,
                                            last_ts, is_general, posting, is_default, retention_days, thread_replies,
                                            calls_allowed, broadcast)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    local, ws, kind, name, s(v, "topic").unwrap_or(""), s(v, "purpose").unwrap_or(""),
                    n(v, "created").unwrap_or(self.now as i64), self.mapped("user", s(v, "creator")),
                    b(v, "archived"), general,
                    s(v, "posting").filter(|p| !p.is_empty()).unwrap_or("everyone"),
                    b(v, "is_default"), days(v, "retention_days"), b(v, "thread_replies"),
                    v.get("calls_allowed").and_then(Value::as_bool).unwrap_or(true),
                    s(v, "broadcast")
                        .filter(|w| matches!(*w, "managers" | "admins"))
                        .unwrap_or("everyone"),
                ],
            )
            .map_err(db)?;
        // The people and groups allowed to post; resolved at the end, when
        // users and groups are known.
        for p in v
            .get("posters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(200)
        {
            if let (Some(kind @ ("user" | "group")), Some(subject)) =
                (s(p, "kind"), s(p, "subject"))
            {
                self.c
                    .execute(
                        "INSERT INTO imp_poster (conversation, kind, subject) VALUES (?1, ?2, ?3)",
                        params![local, kind, subject],
                    )
                    .map_err(db)?;
            }
        }
        self.c
            .execute("INSERT OR IGNORE INTO imp_conv (id) VALUES (?1)", [&local])
            .map_err(db)?;
        self.c
            .execute(
                "INSERT OR IGNORE INTO imp_conv_new (id) VALUES (?1)",
                [&local],
            )
            .map_err(db)?;
        self.map_put("conversation", id, &local)?;
        Ok(Outcome::Created)
    }

    fn conv_member(&mut self, v: &Value) -> Result<Outcome, String> {
        let conv = self
            .mapped("conversation", s(v, "conversation"))
            .ok_or("unknown conversation")?;
        let user = self.mapped("user", s(v, "user")).ok_or("unknown user")?;
        // Nobody is added to a private or direct conversation that was there
        // before this import: membership there is the people's own business.
        let open_to_import = self
            .c
            .query_row(
                "SELECT c.kind = 'channel' OR EXISTS (SELECT 1 FROM imp_conv_new n WHERE n.id = c.id)
                 FROM conversations c WHERE c.id = ?1",
                [&conv],
                |r| r.get::<_, bool>(0),
            )
            .optional()
            .map_err(db)?
            .unwrap_or(false);
        if !open_to_import {
            return Err("not added to a conversation that already existed".into());
        }
        let level = s(v, "notify_level")
            .filter(|l| !l.is_empty())
            .unwrap_or("default");
        let n = self
            .c
            .execute(
                "INSERT OR IGNORE INTO conversation_members (conversation, user, joined, last_read, is_open, is_muted, notify_level,
                                                             push_level, ignore_broadcasts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![conv, user, n(v, "joined").unwrap_or(self.now as i64), n(v, "last_read").unwrap_or(0).max(0),
                        v.get("is_open").and_then(Value::as_bool).unwrap_or(true), b(v, "is_muted"), level,
                        s(v, "push_level").filter(|l| matches!(*l, "default" | "all" | "mentions" | "none")).unwrap_or("default"),
                        b(v, "ignore_channel_mentions")],
            )
            .map_err(db)?;
        // A guest manages nothing, whatever the archive says.
        let guest: bool = self
            .c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM memberships m JOIN conversations c ON c.workspace = m.workspace
                               WHERE c.id = ?1 AND m.user = ?2 AND m.role = 'guest')",
                params![conv, user],
                |r| r.get(0),
            )
            .map_err(db)?;
        // The creator of an imported conversation is its manager, as at creation.
        if !guest {
            self.c
                .execute(
                    "UPDATE conversation_members SET role = 'manager' WHERE conversation = ?1 AND user = ?2
                       AND ?2 = (SELECT creator FROM conversations WHERE id = ?1)",
                    params![conv, user],
                )
                .map_err(db)?;
        }
        // Managers carry over for a conversation the import created; the
        // managers of a conversation that already existed are never changed.
        if !guest && n > 0 && s(v, "role") == Some("manager") {
            self.c
                .execute(
                    "UPDATE conversation_members SET role = 'manager' WHERE conversation = ?1 AND user = ?2
                       AND EXISTS (SELECT 1 FROM imp_conv_new n WHERE n.id = ?1)",
                    params![conv, user],
                )
                .map_err(db)?;
        }
        Ok(if n > 0 {
            Outcome::Created
        } else {
            Outcome::Existing
        })
    }

    fn file(&mut self, v: &Value) -> Result<Outcome, String> {
        let id = req(v, "id")?;
        if self.map_get("file", id).is_some() {
            return Ok(Outcome::Existing);
        }
        let sha = req(v, "sha256")?;
        if !is_hex64(sha) {
            return Err("invalid sha256".into());
        }
        let blob = self.root.join("blobs").join(sha);
        if !blob.is_file() {
            return Err("the archive has no bytes for this file".into());
        }
        let size = fs::metadata(&blob).map_err(|e| e.to_string())?.len();
        if size > MAX_ENTRY_BYTES {
            return Err("file too large".into());
        }
        // The bytes of the archive are hashed whatever the store holds: a
        // name is a claim, and a matching blob already in the store must not
        // be attached to a record whose bytes do not match it.
        let got = hash_reader(&mut File::open(&blob).map_err(|e| e.to_string())?)?;
        if got != sha {
            return Err("blob hash mismatch".into());
        }
        if self.dry {
        } else if let Some(store) = &self.blobs {
            let have = store.exists(sha).unwrap_or(false);
            if !have {
                let body = file_body(&blob).map_err(|e| e.to_string())?;
                let put = self
                    .handle
                    .block_on(store.put(body, MAX_ENTRY_BYTES, Some(size)))
                    .map_err(|e| {
                        self.store_failed = true;
                        format!("file {id} (sha256 {sha}): storing the blob: {e}")
                    })?;
                if put.key != sha {
                    // The bytes do not hash to their name: the archive was altered.
                    let _ = store.delete(&put.key);
                    return Err("blob hash mismatch".into());
                }
                Report::add(&mut self.rep.created, "blobs");
            }
            self.c
                .execute("DELETE FROM blob_gc WHERE key = ?1", [sha])
                .map_err(db)?;
        } else {
            return Err("no blob store configured".into());
        }
        let local = self.fresh_id("files", id, "f_");
        let ws = self.mapped("workspace", s(v, "workspace"));
        self.c
            .execute(
                "INSERT INTO files (id, uploader, name, title, mime, size, kind, blob_key, sha256, width, height,
                                    duration_ms, state, created, deleted, workspace, preview)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, ?10, ?11, 'attached', ?12, 0, ?13, ?14)",
                params![
                    local, self.mapped("user", s(v, "uploader")), s(v, "name").unwrap_or("file"), s(v, "title"),
                    s(v, "mime").unwrap_or("application/octet-stream"), size as i64,
                    s(v, "kind").unwrap_or("file"), sha, n(v, "width"), n(v, "height"), n(v, "duration_ms"),
                    n(v, "created").unwrap_or(self.now as i64), ws, s(v, "preview"),
                ],
            )
            .map_err(db)?;
        self.map_put("file", id, &local)?;
        Ok(Outcome::Created)
    }

    /// Rewrites ids inside rich text to the local ones.
    fn rewrite(&self, v: &mut Value) {
        match v {
            Value::String(x) if x.len() > 10 && x.len() < 80 => {
                let kind = match x.get(..2).unwrap_or("") {
                    "u_" => "user",
                    "c_" => "conversation",
                    "f_" => "file",
                    "w_" => "workspace",
                    "g_" => "group",
                    _ => return,
                };
                if let Some(l) = self.map_get(kind, x)
                    && l != *x
                {
                    *x = l;
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|e| self.rewrite(e)),
            Value::Object(o) => o.values_mut().for_each(|e| self.rewrite(e)),
            _ => {}
        }
    }

    fn local_ts(&self, src_conv: &str, ts: i64) -> i64 {
        self.map_get("msgts", &format!("{src_conv}:{ts}"))
            .and_then(|x| x.parse().ok())
            .unwrap_or(ts)
    }

    fn message(&mut self, v: &Value) -> Result<Outcome, String> {
        let src_conv = req(v, "conversation")?;
        let conv = self
            .map_get("conversation", src_conv)
            .ok_or("unknown conversation")?;
        let ts = n(v, "ts")
            .filter(|t| *t > 0)
            .ok_or("missing or invalid `ts`")?;
        // A message dated far in the future would push every later post of
        // the conversation after it.
        if ts as u64 > self.now.saturating_add(MAX_FUTURE_SKEW_US) {
            return Err("timestamp in the future".into());
        }
        let uuid = req(v, "uuid")?;
        if self.map_get("message", uuid).is_some() {
            return Ok(Outcome::Existing);
        }
        let kind = match s(v, "kind") {
            None | Some("") => "user",
            Some(k @ ("user" | "webhook" | "system")) => k,
            Some(_) => return Err("unknown message kind".into()),
        };
        let author = self.mapped("user", s(v, "author"));
        let mut content = v.get("content").cloned().unwrap_or(Value::Null);
        self.rewrite(&mut content);
        // The same checks as a posted message. Interactive controls belong
        // to bots and webhooks only; a person's are dropped.
        let by_bot = kind == "webhook"
            || v.get("webhook").is_some_and(Value::is_object)
            || match &author {
                Some(a) => self
                    .c
                    .query_row("SELECT is_bot FROM users WHERE id = ?1", [a], |r| {
                        r.get::<_, bool>(0)
                    })
                    .optional()
                    .map_err(db)?
                    .unwrap_or(false),
                None => false,
            };
        let has_files = v
            .get("files")
            .and_then(Value::as_array)
            .is_some_and(|f| !f.is_empty());
        let (content_json, plain) = if content.is_null() && has_files {
            (None, s(v, "text").unwrap_or("").to_owned())
        } else {
            let mut parsed: Option<protocol::Content> = if content.is_null() {
                None
            } else {
                Some(serde_json::from_value(content).map_err(|e| format!("invalid content: {e}"))?)
            };
            if !by_bot && let Some(c) = &mut parsed {
                c.blocks.retain(
                    |b| !matches!(b, protocol::Block::Unknown(v) if v["type"] == "actions"),
                );
            }
            let (c, plain) = crate::store::normalize_content(
                parsed,
                s(v, "text").map(str::to_owned),
                self.limits,
            )
            .map_err(|e| format!("invalid content: {e}"))?;
            (
                Some(serde_json::to_string(&c).map_err(|e| e.to_string())?),
                plain,
            )
        };
        // System notices keep the rendered text the archive recorded.
        let plain = match (kind, s(v, "text")) {
            ("system", Some(t)) if !t.is_empty() => t.to_owned(),
            _ => plain,
        };
        let text = plain.as_str();
        let mut local_ts = ts;
        while self
            .c
            .prepare_cached("SELECT 1 FROM messages WHERE conversation = ?1 AND ts = ?2")
            .map_err(db)?
            .exists(params![conv, local_ts])
            .map_err(db)?
        {
            local_ts += 1;
        }
        if local_ts != ts {
            self.map_put("msgts", &format!("{src_conv}:{ts}"), &local_ts.to_string())?;
        }
        let local_uuid = if self
            .c
            .query_row("SELECT 1 FROM messages WHERE uuid = ?1", [uuid], |_| Ok(()))
            .optional()
            .map_err(db)?
            .is_some()
        {
            new_id("m_")
        } else {
            uuid.to_owned()
        };
        let root = n(v, "thread_root")
            .map(|r| self.local_ts(src_conv, r))
            .filter(|r| {
                *r < local_ts
                    && self
                        .c
                        .query_row(
                            "SELECT 1 FROM messages WHERE conversation = ?1 AND ts = ?2",
                            params![conv, r],
                            |_| Ok(()),
                        )
                        .optional()
                        .ok()
                        .flatten()
                        .is_some()
            });
        let hook = match v.get("webhook").filter(|w| w.is_object()) {
            Some(w) => Some(self.webhook(w, &conv)?),
            None => None,
        };
        self.c
            .prepare_cached(
                "INSERT INTO messages (conversation, ts, uuid, author, kind, content_json, text, thread_root, broadcast, edited, webhook)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )
            .and_then(|mut st| {
                st.execute(params![conv, local_ts, local_uuid, author, kind, content_json, text, root, b(v, "broadcast"), n(v, "edited"), hook])
            })
            .map_err(db)?;
        self.c
            .execute(
                "INSERT OR IGNORE INTO imp_msg (conversation, ts) VALUES (?1, ?2)",
                params![conv, local_ts],
            )
            .map_err(db)?;
        if let Some(f) = v.get("forwarded").filter(|f| f.is_object())
            && let (Some(fc), Some(ft)) = (s(f, "conversation"), n(f, "ts"))
        {
            self.c
                .execute(
                    "INSERT INTO imp_fwd (conversation, ts, src_conv, src_ts) VALUES (?1, ?2, ?3, ?4)",
                    params![conv, local_ts, fc, ft],
                )
                .map_err(db)?;
        }
        if let Some(files) = v.get("files").and_then(Value::as_array) {
            for (pos, f) in files.iter().filter_map(Value::as_str).enumerate() {
                if let Some(lf) = self.map_get("file", f) {
                    self.c
                        .execute(
                            "INSERT OR IGNORE INTO message_files (conversation, ts, file, position) VALUES (?1, ?2, ?3, ?4)",
                            params![conv, local_ts, lf, pos as i64],
                        )
                        .map_err(db)?;
                }
            }
        }
        self.map_put("message", uuid, &format!("{conv}:{local_ts}"))?;
        Ok(Outcome::Created)
    }

    /// The local, revoked webhook that stands for the source webhook of a
    /// message: it keeps the name, never the secret.
    fn webhook(&self, w: &Value, conv: &str) -> Result<String, String> {
        let id = req(w, "id")?;
        if let Some(l) = self.map_get("webhook", id) {
            return Ok(l);
        }
        let name: String = s(w, "name")
            .unwrap_or_default()
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect();
        let local = self.fresh_id("webhooks", id, "wh_");
        // No one can post with it: the secret hash matches nothing.
        let secret = crate::auth::tokens::sha256_hex(&new_id("s_"));
        self.c
            .execute(
                "INSERT INTO webhooks (id, conversation, name, secret_hash, can_broadcast, created, revoked)
                 VALUES (?1, ?2, ?3, ?4, 0, ?5, 1)",
                params![local, conv, name, secret, self.now as i64],
            )
            .map_err(db)?;
        self.map_put("webhook", id, &local)?;
        Ok(local)
    }

    fn message_key(&self, v: &Value) -> Result<(String, i64), String> {
        let src = req(v, "conversation")?;
        let conv = self
            .map_get("conversation", src)
            .ok_or("unknown conversation")?;
        let ts = self.local_ts(src, n(v, "ts").ok_or("missing `ts`")?);
        self.c
            .query_row(
                "SELECT 1 FROM messages WHERE conversation = ?1 AND ts = ?2",
                params![conv, ts],
                |_| Ok(()),
            )
            .optional()
            .map_err(db)?
            .ok_or("unknown message")?;
        Ok((conv, ts))
    }

    fn reaction(&mut self, v: &Value) -> Result<Outcome, String> {
        let (conv, ts) = self.message_key(v)?;
        let user = self.mapped("user", s(v, "user")).ok_or("unknown user")?;
        let emoji = req(v, "emoji")?;
        let k = self
            .c
            .execute(
                "INSERT OR IGNORE INTO reactions (conversation, ts, emoji, user, created) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![conv, ts, emoji, user, n(v, "created").unwrap_or(self.now as i64)],
            )
            .map_err(db)?;
        Ok(if k > 0 {
            Outcome::Created
        } else {
            Outcome::Existing
        })
    }

    fn pin(&mut self, v: &Value) -> Result<Outcome, String> {
        let (conv, ts) = self.message_key(v)?;
        let by = self
            .mapped("user", s(v, "pinned_by"))
            .ok_or("unknown user")?;
        let k = self
            .c
            .execute(
                "INSERT OR IGNORE INTO pins (conversation, ts, pinned_by, pinned_at) VALUES (?1, ?2, ?3, ?4)",
                params![conv, ts, by, n(v, "pinned_at").unwrap_or(self.now as i64)],
            )
            .map_err(db)?;
        Ok(if k > 0 {
            Outcome::Created
        } else {
            Outcome::Existing
        })
    }

    fn emoji(&mut self, v: &Value) -> Result<Outcome, String> {
        let ws = self
            .mapped("workspace", s(v, "workspace"))
            .ok_or("unknown workspace")?;
        let name = req(v, "name")?;
        let file = match s(v, "file") {
            Some(f) => Some(self.map_get("file", f).ok_or("unknown file")?),
            None => None,
        };
        let k = self
            .c
            .execute(
                "INSERT OR IGNORE INTO emoji (workspace, name, file, alias_for, creator, created) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![ws, name, file, s(v, "alias_for"), self.mapped("user", s(v, "creator")), n(v, "created").unwrap_or(0)],
            )
            .map_err(db)?;
        Ok(if k > 0 {
            Outcome::Created
        } else {
            Outcome::Existing
        })
    }

    fn user_group(&mut self, v: &Value) -> Result<Outcome, String> {
        let id = req(v, "id")?;
        let ws = self
            .mapped("workspace", s(v, "workspace"))
            .ok_or("unknown workspace")?;
        let handle = req(v, "handle")?;
        let (local, created) = if let Some(l) = self.map_get("group", id) {
            (l, false)
        } else if let Some(l) = self
            .c
            .query_row(
                "SELECT id FROM user_groups WHERE workspace = ?1 AND handle = ?2",
                params![ws, handle],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(db)?
        {
            self.map_put("group", id, &l)?;
            (l, false)
        } else {
            let l = self.fresh_id("user_groups", id, "g_");
            self.c
                .execute(
                    "INSERT INTO user_groups (id, workspace, handle, name, description, disabled) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        l, ws, handle, s(v, "name").unwrap_or(handle),
                        s(v, "description").unwrap_or("").chars().take(500).collect::<String>(),
                        b(v, "disabled"),
                    ],
                )
                .map_err(db)?;
            self.map_put("group", id, &l)?;
            // The channels its members join, for a group the import created.
            for conv in v
                .get("default_conversations")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .take(50)
            {
                // Only a conversation of the group's own workspace.
                if let Some(lc) = self.map_get("conversation", conv)
                    && self
                        .c
                        .query_row(
                            "SELECT 1 FROM conversations WHERE id = ?1 AND workspace = ?2",
                            params![lc, ws],
                            |_| Ok(()),
                        )
                        .optional()
                        .map_err(db)?
                        .is_some()
                {
                    self.c
                        .execute(
                            "INSERT OR IGNORE INTO user_group_channels (\"group\", conversation) VALUES (?1, ?2)",
                            params![l, lc],
                        )
                        .map_err(db)?;
                }
            }
            (l, true)
        };
        for m in v
            .get("members")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if let Some(u) = self.map_get("user", m) {
                self.c
                    .execute("INSERT OR IGNORE INTO user_group_members (\"group\", user) VALUES (?1, ?2)", params![local, u])
                    .map_err(db)?;
            }
        }
        Ok(if created {
            Outcome::Created
        } else {
            Outcome::Existing
        })
    }

    fn bookmark(&mut self, v: &Value) -> Result<Outcome, String> {
        let id = req(v, "id")?;
        if self.map_get("bookmark", id).is_some() {
            return Ok(Outcome::Existing);
        }
        let conv = self
            .mapped("conversation", s(v, "conversation"))
            .ok_or("unknown conversation")?;
        let local = self.fresh_id("bookmarks", id, "b_");
        self.c
            .execute(
                "INSERT INTO bookmarks (id, conversation, title, url, emoji, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![local, conv, req(v, "title")?, req(v, "url")?, s(v, "emoji"), n(v, "position").unwrap_or(0)],
            )
            .map_err(db)?;
        self.map_put("bookmark", id, &local)?;
        Ok(Outcome::Created)
    }

    /// The permalink id a document or list keeps: the archive's, unless
    /// another row here already has it.
    fn link_uuid(&self, table: &str, given: Option<&str>, prefix: &str) -> String {
        if let Some(u) = given.filter(|u| !u.is_empty() && u.len() <= 64) {
            let taken: bool = self
                .c
                .query_row(
                    &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE uuid = ?1)"),
                    [u],
                    |r| r.get(0),
                )
                .unwrap_or(true);
            if !taken {
                return u.to_owned();
            }
        }
        crate::store::new_id(prefix)
    }

    fn document(&mut self, v: &Value) -> Result<Outcome, String> {
        let id = req(v, "id")?;
        if self.map_get("document", id).is_some() {
            return Ok(Outcome::Existing);
        }
        let ws = self
            .mapped("workspace", s(v, "workspace"))
            .ok_or("unknown workspace")?;
        let author = self
            .mapped("user", s(v, "author"))
            .ok_or("unknown author")?;
        let updated_by = self
            .mapped("user", s(v, "updated_by"))
            .unwrap_or_else(|| author.clone());
        let conv = match s(v, "conversation") {
            Some(c) => Some(
                self.map_get("conversation", c)
                    .ok_or("unknown conversation")?,
            ),
            None => None,
        };
        if let Some(c) = &conv {
            self.may_attach_to(c, &ws)?;
        }
        let docs: i64 = self
            .c
            .query_row(
                "SELECT count(*) FROM documents WHERE workspace = ?1",
                [&ws],
                |r| r.get(0),
            )
            .map_err(db)?;
        if docs >= crate::store::documents::MAX_DOCS {
            return Err("too many documents in the workspace".into());
        }
        if let Some(c) = &conv
            && self
                .c
                .query_row(
                    "SELECT 1 FROM documents WHERE conversation = ?1",
                    [c],
                    |_| Ok(()),
                )
                .optional()
                .map_err(db)?
                .is_some()
        {
            return Err("the conversation already has a document".into());
        }
        let mut content = v
            .get("content")
            .filter(|c| c.is_object())
            .cloned()
            .ok_or("missing `content`")?;
        self.rewrite(&mut content);
        let content_json = content.to_string();
        if content_json.len() > crate::store::MAX_DOC_BYTES {
            return Err("document too large".into());
        }
        let title = req(v, "title")?;
        let body = s(v, "body").unwrap_or("");
        let meta = block_meta(v);
        let local = self.fresh_id("documents", id, "d_");
        let created = n(v, "created").unwrap_or(self.now as i64);
        self.c
            .execute(
                "INSERT INTO documents (id, workspace, title, conversation, author, created, updated, updated_by,
                                        revision, content_json, body, size, block_meta, uuid, edit_mode, share_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    local, ws, title, conv, author, created, n(v, "updated").unwrap_or(created), updated_by,
                    n(v, "revision").unwrap_or(1).max(1), content_json, body, content_json.len() as i64, meta,
                    self.link_uuid("documents", s(v, "uuid"), "du_"),
                    if conv.is_some() { s(v, "edit_mode").filter(|m| ["members", "managers", "list"].contains(m)).unwrap_or("members") } else { "members" },
                    s(v, "share_by").filter(|m| ["author", "editors"].contains(m)).unwrap_or("author"),
                ],
            )
            .map_err(db)?;
        if conv.is_some() {
            for ed in v
                .get("editors")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(u) = ed.as_str().and_then(|u| self.map_get("user", u)) {
                    self.c
                        .execute(
                            "INSERT OR IGNORE INTO document_editors (document, user) VALUES (?1, ?2)",
                            params![local, u],
                        )
                        .map_err(db)?;
                }
            }
        }
        crate::store::index_document(self.c, &local, title, body).map_err(|e| e.to_string())?;
        self.map_put("document", id, &local)?;
        Ok(Outcome::Created)
    }

    fn document_revision(&mut self, v: &Value) -> Result<Outcome, String> {
        let doc = self
            .mapped("document", s(v, "document"))
            .ok_or("unknown document")?;
        let rev = n(v, "revision")
            .filter(|r| *r > 0)
            .ok_or("missing `revision`")?;
        let author = self
            .mapped("user", s(v, "author"))
            .ok_or("unknown author")?;
        let mut content = v
            .get("content")
            .filter(|c| c.is_object())
            .cloned()
            .ok_or("missing `content`")?;
        self.rewrite(&mut content);
        let content_json = content.to_string();
        if content_json.len() > crate::store::MAX_DOC_BYTES {
            return Err("revision too large".into());
        }
        let ops = match v.get("ops") {
            Some(o) if !o.is_null() => o.to_string(),
            _ => String::new(),
        };
        let k = self
            .c
            .execute(
                "INSERT OR IGNORE INTO document_revisions (document, revision, author, created, content_json, size,
                                                           block_meta, ops_json, client_op)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    doc, rev, author, n(v, "created").unwrap_or(self.now as i64), content_json,
                    content_json.len() as i64, block_meta(v), ops,
                    s(v, "client_op").unwrap_or("").chars().take(200).collect::<String>(),
                ],
            )
            .map_err(db)?;
        Ok(if k > 0 {
            Outcome::Created
        } else {
            Outcome::Existing
        })
    }

    fn list(&mut self, v: &Value) -> Result<Outcome, String> {
        let id = req(v, "id")?;
        if self.map_get("list", id).is_some() {
            return Ok(Outcome::Existing);
        }
        let ws = self
            .mapped("workspace", s(v, "workspace"))
            .ok_or("unknown workspace")?;
        let author = self
            .mapped("user", s(v, "author"))
            .ok_or("unknown author")?;
        let updated_by = self
            .mapped("user", s(v, "updated_by"))
            .unwrap_or_else(|| author.clone());
        let conv = match s(v, "conversation") {
            Some(c) => Some(
                self.map_get("conversation", c)
                    .ok_or("unknown conversation")?,
            ),
            None => None,
        };
        if let Some(c) = &conv {
            self.may_attach_to(c, &ws)?;
        }
        let columns = v
            .get("columns")
            .and_then(Value::as_array)
            .filter(|c| c.len() <= crate::store::lists::MAX_COLUMNS)
            .ok_or("missing or oversized `columns`")?;
        let views = v
            .get("views")
            .and_then(Value::as_array)
            .filter(|c| c.len() <= crate::store::lists::MAX_VIEWS)
            .ok_or("missing or oversized `views`")?;
        let lists: i64 = self
            .c
            .query_row(
                "SELECT count(*) FROM lists WHERE workspace = ?1",
                [&ws],
                |r| r.get(0),
            )
            .map_err(db)?;
        if lists >= crate::store::lists::MAX_LISTS {
            return Err("too many lists in the workspace".into());
        }
        let title = req(v, "title")?;
        let local = self.fresh_id("lists", id, "l_");
        let created = n(v, "created").unwrap_or(self.now as i64);
        self.c
            .execute(
                "INSERT INTO lists (id, workspace, title, conversation, author, created, updated, updated_by,
                                    revision, columns_json, views_json, row_count, uuid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, ?12)",
                params![
                    local, ws, title, conv, author, created, n(v, "updated").unwrap_or(created), updated_by,
                    n(v, "revision").unwrap_or(1).max(1), Value::Array(columns.clone()).to_string(), Value::Array(views.clone()).to_string(),
                    self.link_uuid("lists", s(v, "uuid"), "lu_"),
                ],
            )
            .map_err(db)?;
        crate::store::index_list(self.c, &local, title).map_err(|e| e.to_string())?;
        self.map_put("list", id, &local)?;
        Ok(Outcome::Created)
    }

    fn list_row(&mut self, v: &Value) -> Result<Outcome, String> {
        let id = req(v, "id")?;
        if self.map_get("list_row", id).is_some() {
            return Ok(Outcome::Existing);
        }
        let list = self.mapped("list", s(v, "list")).ok_or("unknown list")?;
        let by = self
            .mapped("user", s(v, "updated_by"))
            .ok_or("unknown user")?;
        let mut cells = v
            .get("cells")
            .filter(|c| c.is_object())
            .cloned()
            .ok_or("missing `cells`")?;
        self.rewrite(&mut cells);
        if cells.to_string().len() > crate::store::lists::MAX_ROW_BYTES {
            return Err("row too large".into());
        }
        let held: i64 = self
            .c
            .query_row(
                "SELECT count(*) FROM list_rows WHERE list = ?1",
                [&list],
                |r| r.get(0),
            )
            .map_err(db)?;
        if held >= crate::store::lists::MAX_ROWS {
            return Err("too many rows in the list".into());
        }
        let body = s(v, "body").unwrap_or("");
        let local = self.fresh_id("list_rows", id, "row_");
        let created = n(v, "created").unwrap_or(self.now as i64);
        self.c
            .execute(
                "INSERT INTO list_rows (id, list, cells_json, body, revision, created, updated, updated_by, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![local, list, cells.to_string(), body, n(v, "revision").unwrap_or(1).max(1), created,
                        n(v, "updated").unwrap_or(created), by,
                        s(v, "created_by").and_then(|u| self.map_get("user", u)).unwrap_or_else(|| by.clone())],
            )
            .map_err(db)?;
        for o in v
            .get("card_order")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let (Some(view), Some(group), Some(pos)) = (s(o, "view"), s(o, "group"), n(o, "pos"))
            {
                self.c
                    .execute(
                        "INSERT INTO list_card_order (list, view_id, group_key, row_id, pos) VALUES (?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT DO NOTHING",
                        params![list, view, group, local, pos],
                    )
                    .map_err(db)?;
            }
        }
        self.c
            .execute(
                "UPDATE lists SET row_count = row_count + 1 WHERE id = ?1",
                [&list],
            )
            .map_err(db)?;
        crate::store::index_list_row(self.c, &local, body).map_err(|e| e.to_string())?;
        crate::store::lists_due_on_import(self.c, &list, &local, &cells, self.now)
            .map_err(|e| e.to_string())?;
        self.map_put("list_row", id, &local)?;
        Ok(Outcome::Created)
    }

    fn list_row_comment(&mut self, v: &Value) -> Result<Outcome, String> {
        let id = req(v, "id")?;
        if self.map_get("list_row_comment", id).is_some() {
            return Ok(Outcome::Existing);
        }
        let list = self.mapped("list", s(v, "list")).ok_or("unknown list")?;
        let row = self.mapped("list_row", s(v, "row")).ok_or("unknown row")?;
        let author = self
            .mapped("user", s(v, "author"))
            .ok_or("unknown author")?;
        // The row must belong to the list the comment names.
        let (in_list, comments): (bool, i64) = self
            .c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM list_rows WHERE id = ?1 AND list = ?2),
                        (SELECT count(*) FROM list_row_comments WHERE row_id = ?1)",
                params![row, list],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db)?;
        if !in_list {
            return Err("the row is not in that list".into());
        }
        if comments >= crate::store::lists::MAX_ROW_COMMENTS {
            return Err("too many comments on the row".into());
        }
        let text: String = req(v, "text")?.chars().take(4000).collect();
        let local = self.fresh_id("list_row_comments", id, "lc_");
        self.c
            .execute(
                "INSERT INTO list_row_comments (id, list, row_id, author, text, created, edited)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    local,
                    list,
                    row,
                    author,
                    text,
                    n(v, "created").unwrap_or(self.now as i64),
                    n(v, "edited")
                ],
            )
            .map_err(db)?;
        self.map_put("list_row_comment", id, &local)?;
        Ok(Outcome::Created)
    }

    fn link_domain(&mut self, v: &Value) -> Result<Outcome, String> {
        let ws = self
            .mapped("workspace", s(v, "workspace"))
            .ok_or("unknown workspace")?;
        let bot = self.mapped("user", s(v, "bot")).ok_or("unknown app")?;
        let domain = req(v, "domain")?.to_ascii_lowercase();
        if !crate::store::valid_domain(&domain) {
            return Err("invalid link domain".into());
        }
        // Only an app can hold link domains.
        let is_app: bool = self
            .c
            .query_row("SELECT is_bot FROM users WHERE id = ?1", [&bot], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db)?
            .unwrap_or(false);
        if !is_app {
            return Err("the account is not an app".into());
        }
        // An archive does not approve domains for the destination: they arrive
        // pending unless the operator asked to keep the approvals.
        let state = match s(v, "state") {
            Some("approved") if self.approve_link_domains => "approved",
            _ => "pending",
        };
        let k = self
            .c
            .execute(
                "INSERT OR IGNORE INTO link_domains (workspace, bot, domain, state, created) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![ws, bot, domain, state, n(v, "created").unwrap_or(self.now as i64)],
            )
            .map_err(db)?;
        Ok(if k > 0 {
            Outcome::Created
        } else {
            Outcome::Existing
        })
    }

    fn setting(&mut self, v: &Value) -> Result<Outcome, String> {
        match s(v, "scope") {
            // The destination organisation keeps its own settings; a fresh
            // one takes the two known flags.
            Some("org") => {
                let st = v
                    .get("settings")
                    .filter(|x| x.is_object())
                    .ok_or("settings must be an object")?;
                if !self.fresh_org {
                    return Ok(Outcome::Existing);
                }
                for key in [
                    "members_create_workspaces",
                    "allow_admin_tokens",
                    "email_code_sign_in",
                ] {
                    if let Some(on) = st.get(key).and_then(Value::as_bool) {
                        // A literal path per key (the key is one of the
                        // three names above), so both back ends can run it.
                        self.c
                            .execute(
                                &format!(
                                    "UPDATE org SET settings_json = json_set(settings_json, '$.{key}', json(?1))"
                                ),
                                params![if on { "true" } else { "false" }],
                            )
                            .map_err(db)?;
                    }
                }
                if let Some(l) = st
                    .get("default_language")
                    .and_then(Value::as_str)
                    .filter(|l| crate::lang::Lang::from_code(l).is_some())
                {
                    self.c
                        .execute(
                            "UPDATE org SET settings_json = json_set(settings_json, '$.default_language', json(?1))",
                            params![serde_json::to_string(l).map_err(|e| e.to_string())?],
                        )
                        .map_err(db)?;
                }
                Ok(Outcome::Created)
            }
            Some("workspace") => {
                let ws = self
                    .mapped("workspace", s(v, "id"))
                    .ok_or("unknown workspace")?;
                let fresh = self
                    .c
                    .query_row("SELECT 1 FROM imp_ws WHERE id = ?1", [&ws], |_| Ok(()))
                    .optional()
                    .map_err(db)?
                    .is_some();
                let st = v
                    .get("settings")
                    .filter(|x| x.is_object())
                    .ok_or("settings must be an object")?;
                if !fresh {
                    return Ok(Outcome::Existing);
                }
                self.c
                    .execute(
                        "UPDATE workspaces SET settings_json = ?2 WHERE id = ?1",
                        params![ws, st.to_string()],
                    )
                    .map_err(db)?;
                Ok(Outcome::Created)
            }
            _ => Err("unknown settings scope".into()),
        }
    }

    /// Links that name people, groups or conversations that may come later in
    /// the archive: VIP lists, the conversation of a single-conversation
    /// guest and the allow list of a conversation's posting rule.
    fn resolve_deferred(&mut self) -> Result<(), String> {
        let c = self.c;
        let rows = |sql: &str, cols: usize| -> Result<Vec<Vec<String>>, String> {
            let mut st = c.prepare(sql).map_err(db)?;
            let mut out = vec![];
            let mut q = st.query([]).map_err(db)?;
            while let Some(r) = q.next().map_err(db)? {
                out.push(
                    (0..cols)
                        .map(|i| r.get::<_, String>(i))
                        .collect::<Result<_, _>>()
                        .map_err(db)?,
                );
            }
            Ok(out)
        };
        for r in rows("SELECT user, vip FROM imp_vip", 2)? {
            if let Some(vip) = self.map_get("user", &r[1])
                && vip != r[0]
            {
                c.execute(
                    "INSERT OR IGNORE INTO dnd_vips (user, vip) VALUES (?1, ?2)",
                    params![r[0], vip],
                )
                .map_err(db)?;
            }
        }
        for r in rows("SELECT workspace, user, conv FROM imp_guest", 3)? {
            // A single-conversation guest keeps that kind only when the named
            // conversation is in its own workspace and is the only one it is
            // in there; anything else is a guest of several conversations.
            let ok = match self.map_get("conversation", &r[2]) {
                Some(conv) => {
                    let sole: bool = c
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM conversations WHERE id = ?3 AND workspace = ?1)
                               AND (SELECT count(*) FROM conversation_members x
                                      JOIN conversations cc ON cc.id = x.conversation
                                    WHERE x.user = ?2 AND cc.workspace = ?1) = 1
                               AND EXISTS(SELECT 1 FROM conversation_members y
                                          WHERE y.conversation = ?3 AND y.user = ?2)",
                            params![r[0], r[1], conv],
                            |x| x.get(0),
                        )
                        .map_err(db)?;
                    sole.then_some(conv)
                }
                None => None,
            };
            match ok {
                Some(conv) => c.execute(
                    "UPDATE memberships SET guest_conv = ?3 WHERE workspace = ?1 AND user = ?2",
                    params![r[0], r[1], conv],
                ),
                None => c.execute(
                    "UPDATE memberships SET guest_kind = 'multi', guest_conv = NULL
                     WHERE workspace = ?1 AND user = ?2",
                    params![r[0], r[1]],
                ),
            }
            .map_err(db)?;
        }
        for r in rows("SELECT conversation, kind, subject FROM imp_poster", 3)? {
            let kind = if r[1] == "group" { "group" } else { "user" };
            if let Some(subject) = self.map_get(kind, &r[2]) {
                c.execute(
                    "INSERT OR IGNORE INTO conversation_posters (conversation, kind, subject) VALUES (?1, ?2, ?3)",
                    params![r[0], kind, subject],
                )
                .map_err(db)?;
            }
        }
        Ok(())
    }

    /// Counters, search index, direct keys and the new log epoch.
    fn finish(&mut self) -> Result<(), String> {
        let c = self.c;
        // Values the archive holds for fields its workspaces do not define.
        let fresh: Vec<String> = {
            let mut st = c.prepare("SELECT id FROM imp_ws").map_err(db)?;
            st.query_map([], |r| r.get(0))
                .map_err(db)?
                .collect::<Result<_, _>>()
                .map_err(db)?
        };
        for ws in fresh {
            let defined: Vec<String> = crate::store::defined_fields(c, &ws)
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|f| f.id)
                .collect();
            let mut st = c
                .prepare("SELECT DISTINCT field FROM user_field_values WHERE workspace = ?1")
                .map_err(db)?;
            let held: Vec<String> = st
                .query_map([&ws], |r| r.get(0))
                .map_err(db)?
                .collect::<Result<_, _>>()
                .map_err(db)?;
            for f in held.iter().filter(|f| !defined.contains(f)) {
                c.execute(
                    "DELETE FROM user_field_values WHERE workspace = ?1 AND field = ?2",
                    params![ws, f],
                )
                .map_err(db)?;
            }
        }
        // Reply counters of the threads that were touched.
        c.execute(
            "UPDATE messages SET
               reply_count = (SELECT count(*) FROM messages r WHERE r.conversation = messages.conversation
                              AND r.thread_root = messages.ts AND r.deleted = 0),
               latest_reply = (SELECT max(r.ts) FROM messages r WHERE r.conversation = messages.conversation
                               AND r.thread_root = messages.ts AND r.deleted = 0)
             WHERE conversation IN (SELECT id FROM imp_conv)
               AND EXISTS (SELECT 1 FROM messages r WHERE r.conversation = messages.conversation AND r.thread_root = messages.ts)",
            [],
        )
        .map_err(db)?;
        c.execute(
            "UPDATE conversations SET last_ts = MAX(last_ts, COALESCE((SELECT max(ts) FROM messages m WHERE m.conversation = conversations.id), 0))
             WHERE id IN (SELECT id FROM imp_conv)",
            [],
        )
        .map_err(db)?;
        // Direct and group conversations are found again by their member set.
        let mut st = c
            .prepare("SELECT id, workspace FROM conversations WHERE id IN (SELECT id FROM imp_conv) AND kind IN ('direct','group') AND direct_key IS NULL")
            .map_err(db)?;
        let convs: Vec<(String, String)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(db)?
            .collect::<Result<_, _>>()
            .map_err(db)?;
        for (id, ws) in convs {
            let mut m = c
                .prepare_cached(
                    "SELECT user FROM conversation_members WHERE conversation = ?1 ORDER BY user",
                )
                .map_err(db)?;
            let users: Vec<String> = m
                .query_map([&id], |r| r.get(0))
                .map_err(db)?
                .collect::<Result<_, _>>()
                .map_err(db)?;
            let key = format!("{ws}:{}", users.join(","));
            // A duplicate key leaves the conversation without one rather than failing.
            let _ = c.execute(
                "UPDATE conversations SET direct_key = ?2 WHERE id = ?1",
                params![id, key],
            );
        }
        // Forwarded messages: point at the imported sources (a source that
        // was not imported leaves the forward without a reference).
        let mut st = c
            .prepare("SELECT conversation, ts, src_conv, src_ts FROM imp_fwd")
            .map_err(db)?;
        let fwds: Vec<(String, i64, String, i64)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(db)?
            .collect::<Result<_, _>>()
            .map_err(db)?;
        for (conv, ts, src_conv, src_ts) in fwds {
            let Some(local_conv) = self.map_get("conversation", &src_conv) else {
                continue;
            };
            let local_ts = self.local_ts(&src_conv, src_ts);
            let exists: bool = c
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE conversation = ?1 AND ts = ?2)",
                    params![local_conv, local_ts],
                    |r| r.get(0),
                )
                .map_err(db)?;
            if exists {
                c.execute(
                    "UPDATE messages SET fwd_conversation = ?3, fwd_ts = ?4 WHERE conversation = ?1 AND ts = ?2",
                    params![conv, ts, local_conv, local_ts],
                )
                .map_err(db)?;
            }
        }
        self.resolve_deferred()?;
        // Mentions and the unread mention counters of what was imported.
        crate::store::rebuild_imported(c).map_err(|e| e.to_string())?;
        // Search is kept by triggers on `messages`; nothing to rebuild by hand.
        // Clients must reset instead of replaying a log that was never written.
        if !self.dry && self.rep.total_created() > 0 {
            let epoch = new_id("e_");
            c.execute(
                "UPDATE org SET settings_json = json_set(settings_json, '$.epoch', ?1)",
                [&epoch],
            )
            .map_err(db)?;
        }
        let _ = self.now;
        Ok(())
    }
}

/// The block ids and revisions of a document or revision record, as stored
/// (empty when the record has none: ids are then derived).
fn block_meta(v: &Value) -> String {
    match v.get("block_meta") {
        Some(m) if m.is_array() => m.to_string(),
        _ => String::new(),
    }
}

/// Reads one line of at most [`MAX_LINE`] bytes (without the newline).
/// `Ok(false)` at the end of the file.
fn read_bounded_line(r: &mut impl BufRead, out: &mut Vec<u8>) -> Result<bool, String> {
    loop {
        let chunk = r.fill_buf().map_err(|e| e.to_string())?;
        if chunk.is_empty() {
            return Ok(!out.is_empty());
        }
        let (take, done) = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => (i, true),
            None => (chunk.len(), false),
        };
        if out.len() + take > MAX_LINE {
            return Err(format!("line longer than {MAX_LINE} bytes"));
        }
        out.extend_from_slice(&chunk[..take]);
        r.consume(take + usize::from(done));
        if done {
            return Ok(true);
        }
    }
}

fn file_body(path: &Path) -> std::io::Result<BlobBody> {
    let f = File::open(path)?;
    Ok(Box::pin(futures_util::stream::unfold(
        f,
        |mut f| async move {
            let mut buf = vec![0u8; 64 * 1024];
            match f.read(&mut buf) {
                Ok(0) => None,
                Ok(n) => {
                    buf.truncate(n);
                    Some((Ok(axum::body::Bytes::from(buf)), f))
                }
                Err(e) => Some((Err(e), f)),
            }
        },
    )))
}
