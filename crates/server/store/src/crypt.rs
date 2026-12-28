//! Encryption at rest (spec 9.3): the built-in [`KeyProvider`]
//! (a master key from the configuration, envelope encryption of per-database
//! data keys), sealed database fields and the password pepper.
//!
//! Keys are never logged, never in an error message and are wiped on drop.
//! With no master key configured, [`parla_server_ext::NoKeys`] is used and
//! everything works as before.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use parla_server_ext::{Actor, DataKey, KeyError, KeyProvider};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::actions::{admin_action, only_ids};
use crate::auth::tokens::random_bytes;
use crate::db::params;
use crate::error::StoreError;
use crate::pg::client::{Client, PgError};
use crate::sqlite::SqliteStorage;

/// A 32 byte master key. Never printed.
#[derive(Clone)]
pub struct SecretKey(Zeroizing<[u8; 32]>);

impl SecretKey {
    /// Parses 32 bytes in base64 (standard or URL-safe alphabet, with or
    /// without padding). The error never repeats the input.
    pub fn parse(text: &str) -> Result<Self, String> {
        let t = text.trim().trim_end_matches('=');
        let raw = STANDARD
            .decode(pad(t))
            .or_else(|_| URL_SAFE_NO_PAD.decode(t))
            .map_err(|_| "the key is not valid base64".to_owned())?;
        let raw = Zeroizing::new(raw);
        let arr: [u8; 32] = raw
            .as_slice()
            .try_into()
            .map_err(|_| format!("the key must be 32 bytes, got {}", raw.len()))?;
        Ok(Self(Zeroizing::new(arr)))
    }

    /// A fresh random key, base64 encoded (for `parla-server` docs and tests).
    pub fn generate() -> String {
        STANDARD.encode(random_bytes(32))
    }

    fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// A short identifier of the key (not secret: a truncated hash).
    fn id(&self) -> String {
        let mut h = Sha256::new();
        h.update(b"parla-master-id");
        h.update(self.0.as_slice());
        let d = h.finalize();
        d[..8].iter().map(|b| format!("{b:02x}")).collect()
    }

    fn kek(&self) -> Zeroizing<[u8; 32]> {
        derive(self.bytes(), b"parla-server/kek/v1", b"dek-wrap")
    }
}

fn pad(t: &str) -> String {
    let mut s = t.to_owned();
    while !s.len().is_multiple_of(4) {
        s.push('=');
    }
    s
}

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretKey(..)")
    }
}

/// `encryption.*` settings.
#[derive(Clone, Debug, Default)]
pub struct EncryptionConfig {
    /// The master key. `None` leaves encryption at rest off.
    pub master_key: Option<SecretKey>,
    /// Earlier master keys, still needed to unwrap data keys until
    /// `parla-server admin rotate-key` re-wraps them.
    pub previous_master_keys: Vec<SecretKey>,
}

fn derive(ikm: &[u8], salt: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let hk = Hkdf::<Sha256>::new(Some(salt), ikm);
    let mut out = Zeroizing::new([0u8; 32]);
    hk.expand(info, out.as_mut_slice())
        .expect("32 bytes is a valid HKDF output length");
    out
}

/// Derives the key for one organisation and purpose from a data key.
pub fn purpose_key(dek: &[u8; 32], org: &str, purpose: &str) -> DataKey {
    let mut info = purpose.as_bytes().to_vec();
    info.push(0);
    info.extend_from_slice(org.as_bytes());
    DataKey::new(*derive(dek, b"parla-server/purpose/v1", &info))
}

fn aead_seal(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let nonce = random_bytes(24);
    let c = XChaCha20Poly1305::new(<&Key>::from(key));
    let ct = c
        .encrypt(
            <&XNonce>::try_from(nonce.as_slice()).expect("24 byte nonce"),
            Payload { msg: plain, aad },
        )
        .expect("encryption of an in-memory buffer cannot fail");
    let mut out = nonce;
    out.extend_from_slice(&ct);
    out
}

fn aead_open(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    if sealed.len() < 24 + 16 {
        return None;
    }
    let (nonce, ct) = sealed.split_at(24);
    XChaCha20Poly1305::new(<&Key>::from(key))
        .decrypt(
            <&XNonce>::try_from(nonce).expect("24 byte nonce"),
            Payload { msg: ct, aad },
        )
        .ok()
        .map(Zeroizing::new)
}

// ------------------------------------------------------------ key provider

struct Cache {
    /// Unwrapped data keys by generation.
    deks: BTreeMap<u32, Zeroizing<[u8; 32]>>,
}

/// What `doctor` and `rotate-key` report about the key store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyStatus {
    pub generations: usize,
    pub current: u32,
    /// Generations wrapped under a master key other than the current one.
    pub under_previous_master: usize,
}

/// The built-in [`KeyProvider`]: envelope encryption. Each database holds
/// random data keys (generations), wrapped under a key-encryption key derived
/// from the master key and kept in the `enc_keys` table. Purpose keys come
/// from a data key with HKDF-SHA256. Rotating the master key re-wraps the
/// few data keys and rewrites no content; rotating a data key adds a
/// generation, and old content still names the generation it was sealed with.
pub struct MasterKeyProvider {
    db: PathBuf,
    /// The key table lives in PostgreSQL instead of the SQLite file `db`.
    pg: Option<crate::PostgresConfig>,
    master: SecretKey,
    previous: Vec<SecretKey>,
    cache: Mutex<Cache>,
}

fn db_err(e: rusqlite::Error) -> KeyError {
    KeyError::Failed(format!("key table: {e}"))
}

impl MasterKeyProvider {
    /// Opens the key table of the database at `db` (migrated), creating
    /// generation 1 when there is none. Fails when no configured master key
    /// unwraps an existing data key.
    pub fn open(
        db: impl Into<PathBuf>,
        master: SecretKey,
        previous: Vec<SecretKey>,
    ) -> Result<Self, String> {
        let p = Self {
            db: db.into(),
            pg: None,
            master,
            previous,
            cache: Mutex::new(Cache {
                deks: BTreeMap::new(),
            }),
        };
        p.load().map_err(|e| e.to_string())?;
        Ok(p)
    }

    /// [`open`](Self::open) with the key table in the PostgreSQL database.
    pub fn open_pg(
        cfg: crate::PostgresConfig,
        master: SecretKey,
        previous: Vec<SecretKey>,
    ) -> Result<Self, String> {
        let p = Self {
            db: PathBuf::new(),
            pg: Some(cfg),
            master,
            previous,
            cache: Mutex::new(Cache {
                deks: BTreeMap::new(),
            }),
        };
        p.load().map_err(|e| e.to_string())?;
        Ok(p)
    }

    /// Opens the key table of the configured database: the one in PostgreSQL,
    /// or else `org.db` in `data_dir`. Whatever needs the keys of an
    /// organisation calls this, so that all of it uses the same ones.
    pub fn open_configured(
        storage: &crate::StorageConfig,
        data_dir: &std::path::Path,
        master: SecretKey,
        previous: Vec<SecretKey>,
    ) -> Result<Self, String> {
        match (&storage.backend, &storage.postgres) {
            (crate::StorageBackend::Postgres, Some(pg)) => {
                Self::open_pg(pg.clone(), master, previous)
            }
            (crate::StorageBackend::Postgres, None) => {
                Err("storage.postgres_url is not set".to_owned())
            }
            (crate::StorageBackend::Sqlite, _) => {
                Self::open(data_dir.join("org.db"), master, previous)
            }
        }
    }

    /// Runs `f` on a PostgreSQL connection off any async runtime.
    fn with_pg<T: Send>(
        cfg: &crate::PostgresConfig,
        f: impl FnOnce(&mut Client) -> Result<T, PgError> + Send,
    ) -> Result<T, KeyError> {
        crate::pg_off_runtime(|| {
            let mut c = cfg
                .client()
                .map_err(|e| KeyError::Failed(format!("key table: {e}")))?;
            f(&mut c).map_err(|e| {
                KeyError::Failed(format!(
                    "key table: {}",
                    e.as_db_error()
                        .map_or("the connection failed", |d| d.message())
                ))
            })
        })
    }

    fn pg_rows(cfg: &crate::PostgresConfig) -> Result<Vec<(u32, Vec<u8>, String)>, KeyError> {
        Self::with_pg(cfg, |c| {
            Ok(c.query(
                "SELECT id, wrapped, master_id FROM enc_keys ORDER BY id",
                &[],
            )?
            .iter()
            .map(|r| (r.get::<_, i64>(0) as u32, r.get(1), r.get(2)))
            .collect())
        })
    }

    fn conn(&self) -> Result<rusqlite::Connection, KeyError> {
        let c = rusqlite::Connection::open(&self.db).map_err(db_err)?;
        c.execute_batch("PRAGMA busy_timeout = 10000;")
            .map_err(db_err)?;
        Ok(c)
    }

    fn lock(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn all_masters(&self) -> impl Iterator<Item = &SecretKey> {
        std::iter::once(&self.master).chain(self.previous.iter())
    }

    fn unwrap_dek(&self, id: u32, wrapped: &[u8], master_id: &str) -> Option<[u8; 32]> {
        let aad = format!("parla-dek:{id}");
        // The recorded master id says which key to try first; fall back to
        // all of them so a hand-edited row still opens.
        let mut order: Vec<&SecretKey> = self.all_masters().collect();
        order.sort_by_key(|m| m.id() != master_id);
        for m in order {
            if let Some(raw) = aead_open(&m.kek(), aad.as_bytes(), wrapped)
                && let Ok(arr) = <[u8; 32]>::try_from(raw.as_slice())
            {
                return Some(arr);
            }
        }
        None
    }

    fn wrap_dek(&self, id: u32, dek: &[u8; 32]) -> Vec<u8> {
        aead_seal(
            &self.master.kek(),
            format!("parla-dek:{id}").as_bytes(),
            dek,
        )
    }

    /// (Re)loads every data key; creates generation 1 on an empty table.
    fn load(&self) -> Result<(), KeyError> {
        let rows = match &self.pg {
            Some(cfg) => Self::pg_rows(cfg)?,
            None => Self::rows(&self.conn()?)?,
        };
        let mut deks = BTreeMap::new();
        for (id, wrapped, master_id) in &rows {
            let dek = self.unwrap_dek(*id, wrapped, master_id).ok_or_else(|| {
                KeyError::Failed(
                    "no configured master key opens the data keys of this database \
                     (is `encryption.master_key` the key it was created with?)"
                        .into(),
                )
            })?;
            deks.insert(*id, Zeroizing::new(dek));
        }
        self.lock().deks = deks;
        if rows.is_empty() {
            self.add_generation()?;
        }
        Ok(())
    }

    fn rows(conn: &rusqlite::Connection) -> Result<Vec<(u32, Vec<u8>, String)>, KeyError> {
        let mut st = conn
            .prepare("SELECT id, wrapped, master_id FROM enc_keys ORDER BY id")
            .map_err(db_err)?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(db_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(db_err)?;
        Ok(rows)
    }

    /// Adds a new data key generation and makes it current. Existing
    /// content stays readable.
    pub fn add_generation(&self) -> Result<u32, KeyError> {
        let mut dek = Zeroizing::new([0u8; 32]);
        dek.copy_from_slice(&random_bytes(32));
        if let Some(cfg) = &self.pg {
            let (master_id, now) = (self.master.id().to_owned(), now_us());
            let wrap = |id: u32| self.wrap_dek(id, &dek);
            let next = Self::with_pg(cfg, |c| {
                let mut t = c.transaction()?;
                t.batch_execute("LOCK TABLE enc_keys IN EXCLUSIVE MODE")?;
                let next: i64 = t
                    .query_one("SELECT COALESCE(MAX(id), 0) + 1 FROM enc_keys", &[])?
                    .get(0);
                t.execute(
                    "INSERT INTO enc_keys (id, wrapped, master_id, created) VALUES ($1, $2, $3, $4)",
                    &[&next, &wrap(next as u32), &master_id, &now],
                )?;
                t.commit()?;
                Ok(next as u32)
            })?;
            self.lock().deks.insert(next, dek);
            return Ok(next);
        }
        let conn = self.conn()?;
        let tx = conn.unchecked_transaction().map_err(db_err)?;
        let next: u32 = tx
            .query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM enc_keys", [], |r| {
                r.get(0)
            })
            .map_err(db_err)?;
        tx.execute(
            "INSERT INTO enc_keys (id, wrapped, master_id, created) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![next, self.wrap_dek(next, &dek), self.master.id(), now_us()],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        self.lock().deks.insert(next, dek);
        Ok(next)
    }

    pub fn status(&self) -> Result<KeyStatus, KeyError> {
        let rows = match &self.pg {
            Some(cfg) => Self::pg_rows(cfg)?,
            None => Self::rows(&self.conn()?)?,
        };
        let mine = self.master.id();
        Ok(KeyStatus {
            generations: rows.len(),
            current: rows.iter().map(|r| r.0).max().unwrap_or(0),
            under_previous_master: rows.iter().filter(|r| r.2 != mine).count(),
        })
    }
}

impl SqliteStorage {
    /// Operator: re-wraps every data key of this database under the current
    /// master key of `keys` and, when asked, adds a data key generation and
    /// makes it current. One transaction with its record; content is not
    /// touched. Returns how many keys were re-wrapped and the new generation.
    pub fn operator_rotate_keys(
        &self,
        keys: &MasterKeyProvider,
        new_data_key: bool,
    ) -> Result<(usize, Option<u32>), StoreError> {
        let fresh = new_data_key.then(|| {
            let mut dek = Zeroizing::new([0u8; 32]);
            dek.copy_from_slice(&random_bytes(32));
            dek
        });
        let master = keys.master.id();
        let done = self.write(|t| {
            let rows: Vec<(u32, Vec<u8>, String)> = {
                let mut st = t
                    .conn
                    .prepare("SELECT id, wrapped, master_id FROM enc_keys ORDER BY id")?;
                st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<Result<_, _>>()?
            };
            let next = rows.last().map_or(0, |r| r.0) + 1;
            let mut rewrapped = 0;
            for (id, wrapped, by) in rows {
                if by == master {
                    continue;
                }
                let dek = keys
                    .unwrap_dek(id, &wrapped, &by)
                    .map(Zeroizing::new)
                    .ok_or_else(|| StoreError::Internal("a data key does not unwrap".into()))?;
                t.conn.execute(
                    "UPDATE enc_keys SET wrapped = ?2, master_id = ?3 WHERE id = ?1",
                    params![id, keys.wrap_dek(id, &dek), master],
                )?;
                rewrapped += 1;
            }
            if let Some(dek) = &fresh {
                t.conn.execute(
                    "INSERT INTO enc_keys (id, wrapped, master_id, created) VALUES (?1, ?2, ?3, ?4)",
                    params![next, keys.wrap_dek(next, dek), master, now_us()],
                )?;
            }
            let org: String = t.conn.query_row("SELECT id FROM org", [], |r| r.get(0))?;
            let name = "encryption.key_rotated";
            let mut done = admin_action(name, Actor::Operator, None, ("org", &org), &[]);
            done.counts.insert("rewrapped".into(), rewrapped as u64);
            if fresh.is_some() {
                done.counts.insert("new_data_keys".into(), 1);
            }
            t.record(only_ids(done))?;
            Ok((rewrapped, next))
        })?;
        let (rewrapped, next) = done.value;
        let generation = fresh.map(|dek| {
            keys.lock().deks.insert(next, dek);
            next
        });
        Ok((rewrapped, generation))
    }
}

/// [`inspect`] for the key table in PostgreSQL.
pub fn inspect_pg(
    cfg: &crate::PostgresConfig,
    master: &SecretKey,
    previous: &[SecretKey],
) -> Result<KeyStatus, String> {
    let rows = MasterKeyProvider::pg_rows(cfg).map_err(|e| e.to_string())?;
    let probe = MasterKeyProvider {
        db: PathBuf::new(),
        pg: None,
        master: master.clone(),
        previous: previous.to_vec(),
        cache: Mutex::new(Cache {
            deks: BTreeMap::new(),
        }),
    };
    for (id, wrapped, master_id) in &rows {
        if probe.unwrap_dek(*id, wrapped, master_id).is_none() {
            return Err("no configured master key opens the data keys of this database".to_owned());
        }
    }
    let mine = master.id();
    Ok(KeyStatus {
        generations: rows.len(),
        current: rows.iter().map(|r| r.0).max().unwrap_or(0),
        under_previous_master: rows.iter().filter(|r| r.2 != mine).count(),
    })
}

/// Read-only check for `doctor`: do the configured keys open every data key
/// of the database at `db`? Creates nothing.
pub fn inspect(
    db: &std::path::Path,
    master: &SecretKey,
    previous: &[SecretKey],
) -> Result<KeyStatus, String> {
    let conn =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| format!("database: {e}"))?;
    let rows = MasterKeyProvider::rows(&conn).map_err(|e| e.to_string())?;
    let probe = MasterKeyProvider {
        db: db.to_owned(),
        pg: None,
        master: master.clone(),
        previous: previous.to_vec(),
        cache: Mutex::new(Cache {
            deks: BTreeMap::new(),
        }),
    };
    for (id, wrapped, master_id) in &rows {
        if probe.unwrap_dek(*id, wrapped, master_id).is_none() {
            return Err("no configured master key opens the data keys of this database".to_owned());
        }
    }
    let mine = master.id();
    Ok(KeyStatus {
        generations: rows.len(),
        current: rows.iter().map(|r| r.0).max().unwrap_or(0),
        under_previous_master: rows.iter().filter(|r| r.2 != mine).count(),
    })
}

fn now_us() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as i64)
}

impl KeyProvider for MasterKeyProvider {
    fn enabled(&self) -> bool {
        true
    }

    fn current(&self, _org: &str) -> Option<u32> {
        self.lock().deks.keys().next_back().copied()
    }

    fn data_key(&self, org: &str, key_id: u32, purpose: &str) -> Result<DataKey, KeyError> {
        let c = self.lock();
        let dek = c.deks.get(&key_id).ok_or(KeyError::UnknownKey(key_id))?;
        Ok(purpose_key(dek, org, purpose))
    }

    fn describe(&self) -> String {
        match self.status() {
            Ok(s) => format!(
                "master key, {} data key generation(s), current {}",
                s.generations, s.current
            ),
            Err(_) => "master key (key table unreadable)".to_owned(),
        }
    }
}

// ------------------------------------------------------------------ fields

const FIELD_PREFIX: &str = "enc1:";

/// Seals and opens database fields and applies the password pepper, for one
/// organisation, through a [`KeyProvider`].
pub struct Sealer {
    keys: Arc<dyn KeyProvider>,
    org: String,
}

impl Sealer {
    pub fn new(keys: Arc<dyn KeyProvider>, org: impl Into<String>) -> Self {
        Self {
            keys,
            org: org.into(),
        }
    }

    pub fn keys(&self) -> &Arc<dyn KeyProvider> {
        &self.keys
    }

    pub fn org(&self) -> &str {
        &self.org
    }

    pub fn enabled(&self) -> bool {
        self.keys.enabled()
    }

    pub fn is_sealed(stored: &str) -> bool {
        stored.starts_with(FIELD_PREFIX)
    }

    fn aad(purpose: &str, row: &str) -> Vec<u8> {
        format!("parla-field:{purpose}:{row}").into_bytes()
    }

    /// Seals `plain` for `purpose` and `row` (the row's identity, bound as
    /// associated data so a value cannot be moved to another row). With
    /// encryption off the text is returned as it is.
    pub fn seal(&self, purpose: &str, row: &str, plain: &str) -> Result<String, String> {
        let Some(id) = self.keys.current(&self.org) else {
            return Ok(plain.to_owned());
        };
        let key = self
            .keys
            .data_key(&self.org, id, &format!("field:{purpose}"))
            .map_err(|e| e.to_string())?;
        let sealed = aead_seal(key.as_bytes(), &Self::aad(purpose, row), plain.as_bytes());
        Ok(format!(
            "{FIELD_PREFIX}{id}:{}",
            URL_SAFE_NO_PAD.encode(sealed)
        ))
    }

    /// The plaintext of a stored value: opens a sealed one, passes a
    /// plaintext one (written before encryption was turned on) through; it is
    /// sealed on its next write.
    pub fn open(&self, purpose: &str, row: &str, stored: &str) -> Result<String, String> {
        let Some(rest) = stored.strip_prefix(FIELD_PREFIX) else {
            return Ok(stored.to_owned());
        };
        let (id, b64) = rest.split_once(':').ok_or("malformed sealed field")?;
        let id: u32 = id.parse().map_err(|_| "malformed sealed field")?;
        let sealed = URL_SAFE_NO_PAD
            .decode(b64)
            .map_err(|_| "malformed sealed field")?;
        let key = self
            .keys
            .data_key(&self.org, id, &format!("field:{purpose}"))
            .map_err(|e| e.to_string())?;
        let plain = aead_open(key.as_bytes(), &Self::aad(purpose, row), &sealed)
            .ok_or("a sealed field failed authentication")?;
        String::from_utf8(plain.to_vec()).map_err(|_| "a sealed field is not text".to_owned())
    }

    // ---- pepper

    fn pepper_mac(&self, id: u32, password: &str) -> Result<String, String> {
        let key = self
            .keys
            .data_key(&self.org, id, "password-pepper")
            .map_err(|e| e.to_string())?;
        let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key.as_bytes())
            .map_err(|_| "pepper key".to_owned())?;
        mac.update(password.as_bytes());
        Ok(STANDARD.encode(mac.finalize().into_bytes()))
    }

    /// The input Argon2id sees: the password run through HMAC-SHA256 under
    /// the pepper key, and the version marker to store with the hash
    /// (`pp1:<key id>:`). `None` when encryption is off.
    pub fn pepper(&self, password: &str) -> Result<Option<(String, String)>, String> {
        let Some(id) = self.keys.current(&self.org) else {
            return Ok(None);
        };
        Ok(Some((self.pepper_mac(id, password)?, format!("pp1:{id}:"))))
    }

    /// For a stored hash with the marker, the Argon2id input of `password`.
    pub fn pepper_for(&self, marker_id: u32, password: &str) -> Result<String, String> {
        self.pepper_mac(marker_id, password)
    }

    /// True when `stored` should be re-hashed with the current pepper.
    pub fn pepper_stale(&self, stored: &str) -> bool {
        let Some(cur) = self.keys.current(&self.org) else {
            return false;
        };
        match parse_marker(stored) {
            Some((id, _)) => id != cur,
            None => true,
        }
    }
}

/// Splits `pp1:<id>:<phc>` into the key id and the PHC string.
pub fn parse_marker(stored: &str) -> Option<(u32, &str)> {
    let rest = stored.strip_prefix("pp1:")?;
    let (id, phc) = rest.split_once(':')?;
    Some((id.parse().ok()?, phc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_field_opens_only_with_its_aad() {
        let sealed = aead_seal(&[1u8; 32], b"field:test", b"a sealed field");
        assert_eq!(
            aead_open(&[1u8; 32], b"field:test", &sealed)
                .unwrap()
                .as_slice(),
            b"a sealed field"
        );
        assert!(aead_open(&[1u8; 32], b"field:other", &sealed).is_none());
        assert!(aead_open(&[2u8; 32], b"field:test", &sealed).is_none());
    }
}
