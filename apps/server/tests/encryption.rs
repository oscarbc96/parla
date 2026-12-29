//! Encryption at rest. Blobs, secrets in the database, the password
//! pepper and key rotation, tested against the files on disk.

use test_support as common;

use std::path::Path;
use std::sync::Arc;

use common::auth::*;
use common::http::{Client, TestServer};
use futures_util::StreamExt;
use parla_server::auth::totp::{base32_decode, code_at, step_of};
use parla_server::blob::{BlobBody, BlobCrypto, BlobStore, DiskBlobStore, body_of};
use parla_server::cli::admin::AdminCmd;
use parla_server::crypt::{MasterKeyProvider, Sealer, SecretKey};
use parla_server::store::{OpenOptions, SqliteStorage, Storage, sql};
use parla_server::{Config, crypt};
use parla_server_ext::{DataKey, KeyError, KeyProvider};
use serde_json::json;

const CANARY: &str = "CANARY-PLAINTEXT-7f3a9c";
const CHUNK: usize = 64 * 1024;

fn new_key() -> String {
    SecretKey::generate()
}

fn key(s: &str) -> SecretKey {
    SecretKey::parse(s).unwrap()
}

/// A migrated database file with an organisation.
fn db_in(dir: &Path) -> SqliteStorage {
    let s = SqliteStorage::open(dir.join("org.db"), OpenOptions::default()).unwrap();
    s.create_org("Acme").unwrap();
    s
}

fn provider(dir: &Path, master: &str, prev: &[&str]) -> Arc<MasterKeyProvider> {
    Arc::new(
        MasterKeyProvider::open(
            dir.join("org.db"),
            key(master),
            prev.iter().map(|k| key(k)).collect(),
        )
        .unwrap(),
    )
}

fn store(dir: &Path, p: Arc<dyn KeyProvider>) -> DiskBlobStore {
    DiskBlobStore::open_encrypted(dir.join("files"), BlobCrypto::new(p, "org_1")).unwrap()
}

fn body(bytes: Vec<u8>) -> BlobBody {
    body_of(bytes)
}

async fn read(s: &dyn BlobStore, k: &str, range: Option<(u64, u64)>) -> std::io::Result<Vec<u8>> {
    let r = s.get(k, range).await.map_err(std::io::Error::other)?;
    let mut out = vec![];
    let mut b = r.body;
    while let Some(c) = b.next().await {
        out.extend_from_slice(&c?);
    }
    Ok(out)
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect()
}

fn all_files(root: &Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// A provider whose data keys differ by `byte`, with stable naming keys.
struct Fixed(u8);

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
        Ok(DataKey::new([7; 32]))
    }
}

fn blob_file(d: &Path) -> std::path::PathBuf {
    all_files(&d.join("files/blobs")).pop().unwrap()
}

fn db_bytes(dir: &Path) -> Vec<u8> {
    let mut out = vec![];
    for f in ["org.db", "org.db-wal", "org.db-shm"] {
        out.extend(std::fs::read(dir.join(f)).unwrap_or_default());
    }
    out
}

// ------------------------------------------------------------------ blobs

#[tokio::test]
async fn a_blob_on_disk_holds_no_plaintext_and_no_content_hash() {
    let d = tempfile::tempdir().unwrap();
    db_in(d.path());
    let s = store(d.path(), provider(d.path(), &new_key(), &[]));
    let content = CANARY.repeat(20_000).into_bytes();
    let put = s.put(body(content.clone()), u64::MAX, None).await.unwrap();
    assert_eq!(read(&s, &put.key, None).await.unwrap(), content);
    assert_eq!(
        s.get(&put.key, None).await.unwrap().total,
        content.len() as u64
    );
    for f in all_files(&d.path().join("files")) {
        let bytes = std::fs::read(&f).unwrap();
        assert!(
            !contains(&bytes, CANARY.as_bytes()),
            "{} holds plaintext",
            f.display()
        );
        assert!(
            !f.to_string_lossy().contains(&put.key),
            "the file name reveals the content hash: {}",
            f.display()
        );
    }
    assert!(s.exists(&put.key).unwrap());
    s.delete(&put.key).unwrap();
    assert!(!s.exists(&put.key).unwrap());
    assert!(all_files(&d.path().join("files/blobs")).is_empty());
}

#[tokio::test]
async fn the_same_file_has_different_names_under_different_keys() {
    let (d1, d2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    for d in [&d1, &d2] {
        db_in(d.path());
    }
    let s1 = store(d1.path(), provider(d1.path(), &new_key(), &[]));
    let s2 = store(d2.path(), provider(d2.path(), &new_key(), &[]));
    let c = pattern(5000);
    s1.put(body(c.clone()), u64::MAX, None).await.unwrap();
    s2.put(body(c), u64::MAX, None).await.unwrap();
    let name = |d: &tempfile::TempDir| blob_file(d.path()).file_name().unwrap().to_owned();
    assert_ne!(
        name(&d1),
        name(&d2),
        "equality of content is not visible on disk"
    );
}

#[tokio::test]
async fn range_reads_decrypt_only_what_they_need_and_cross_chunk_boundaries() {
    let d = tempfile::tempdir().unwrap();
    db_in(d.path());
    let s = store(d.path(), provider(d.path(), &new_key(), &[]));
    let n = 3 * CHUNK + 1000;
    let content = pattern(n);
    let put = s.put(body(content.clone()), u64::MAX, None).await.unwrap();
    assert_eq!(put.size, n as u64);
    let c = CHUNK as u64;
    for (a, b) in [
        (0, 1),
        (c - 5, c + 5),
        (c, 2 * c),
        (2 * c - 3, 2 * c + 3),
        (c - 1, 3 * c + 500),
        (n as u64 - 5, n as u64),
        (10, 10),
        (n as u64 - 1, n as u64 + 99),
    ] {
        let got = read(&s, &put.key, Some((a, b))).await.unwrap();
        let end = (b as usize).min(n);
        assert_eq!(got, content[(a as usize).min(n)..end], "range {a}..{b}");
    }
    assert_eq!(read(&s, &put.key, None).await.unwrap(), content);
    // Chunk-exact sizes and the empty file.
    for len in [0usize, 1, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK] {
        let c = pattern(len);
        let p = s
            .put(body(c.clone()), u64::MAX, Some(len as u64))
            .await
            .unwrap();
        assert_eq!(
            s.get(&p.key, None).await.unwrap().total,
            len as u64,
            "len {len}"
        );
        assert_eq!(read(&s, &p.key, None).await.unwrap(), c, "len {len}");
    }
}

#[tokio::test]
async fn a_tampered_chunk_fails_closed() {
    let d = tempfile::tempdir().unwrap();
    db_in(d.path());
    let s = store(d.path(), provider(d.path(), &new_key(), &[]));
    let content = pattern(3 * CHUNK + 10);
    let put = s.put(body(content.clone()), u64::MAX, None).await.unwrap();
    let path = blob_file(d.path());
    let pristine = std::fs::read(&path).unwrap();
    let stride = CHUNK + 16;
    // A flipped byte in the second chunk: the first chunk still reads, the
    // damaged one errors, and no wrong byte is ever returned.
    let mut b = pristine.clone();
    b[36 + stride + 100] ^= 1;
    std::fs::write(&path, &b).unwrap();
    assert!(read(&s, &put.key, None).await.is_err());
    assert_eq!(
        read(&s, &put.key, Some((0, 10))).await.unwrap(),
        content[..10],
        "an intact chunk is still readable"
    );
    assert!(
        read(&s, &put.key, Some((CHUNK as u64 + 5, CHUNK as u64 + 9)))
            .await
            .is_err()
    );
    // The first chunk: refused before any byte is sent.
    let mut b = pristine.clone();
    b[36 + 3] ^= 0x80;
    std::fs::write(&path, &b).unwrap();
    assert!(s.get(&put.key, None).await.is_err());
    // The header.
    let mut b = pristine.clone();
    b[24] ^= 1;
    std::fs::write(&path, &b).unwrap();
    assert!(read(&s, &put.key, None).await.is_err());
    // Truncation at a chunk boundary and appended bytes.
    std::fs::write(&path, &pristine[..36 + 2 * stride]).unwrap();
    assert!(read(&s, &put.key, None).await.is_err());
    let mut b = pristine.clone();
    b.extend_from_slice(&[0u8; 20]);
    std::fs::write(&path, &b).unwrap();
    assert!(read(&s, &put.key, None).await.is_err());
    // Two chunks swapped.
    let mut b = pristine.clone();
    let (a, c) = (36, 36 + stride);
    let first = b[a..a + stride].to_vec();
    b.copy_within(c..c + stride, a);
    b[c..c + stride].copy_from_slice(&first);
    std::fs::write(&path, &b).unwrap();
    assert!(read(&s, &put.key, None).await.is_err());
    // Restored, everything reads again.
    std::fs::write(&path, &pristine).unwrap();
    assert_eq!(read(&s, &put.key, None).await.unwrap(), content);
}

#[tokio::test]
async fn the_wrong_key_fails_and_says_nothing_about_keys() {
    let d = tempfile::tempdir().unwrap();
    db_in(d.path());
    let master = new_key();
    let s = store(d.path(), provider(d.path(), &master, &[]));
    s.put(body(pattern(1000)), u64::MAX, None).await.unwrap();
    // A different master key cannot open the database's data keys.
    let e = MasterKeyProvider::open(d.path().join("org.db"), key(&new_key()), vec![]).err();
    let e = e.expect("a wrong master key is refused at start");
    assert!(!e.contains(&master), "the error does not repeat the key");
    // Same names, different data keys: the file is found but never decrypts.
    let (d1, d2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = DiskBlobStore::open_encrypted(d1.path(), BlobCrypto::new(Arc::new(Fixed(1)), "org_1"))
        .unwrap();
    let p = a.put(body(pattern(1000)), u64::MAX, None).await.unwrap();
    let from = all_files(&d1.path().join("blobs")).pop().unwrap();
    let b = DiskBlobStore::open_encrypted(d2.path(), BlobCrypto::new(Arc::new(Fixed(2)), "org_1"))
        .unwrap();
    let name = from.file_name().unwrap().to_owned();
    let to_dir = d2.path().join("blobs").join(&name.to_string_lossy()[..2]);
    std::fs::create_dir_all(&to_dir).unwrap();
    std::fs::copy(&from, to_dir.join(&name)).unwrap();
    assert!(b.get(&p.key, None).await.is_err(), "wrong key fails closed");
    // Without any key the file is not found at all, never returned raw.
    let plain = DiskBlobStore::open(d1.path()).unwrap();
    assert!(plain.get(&p.key, None).await.is_err());
}

#[tokio::test]
async fn a_store_with_both_plain_and_encrypted_files_reads_both() {
    let d = tempfile::tempdir().unwrap();
    db_in(d.path());
    let plain = DiskBlobStore::open(d.path().join("files")).unwrap();
    let old = plain
        .put(body(CANARY.repeat(100).into_bytes()), u64::MAX, None)
        .await
        .unwrap();
    assert_eq!(
        DiskBlobStore::census(d.path().join("files")).unwrap(),
        parla_server::blob::Census {
            encrypted: 0,
            plain: 1
        }
    );
    let p = provider(d.path(), &new_key(), &[]);
    let s = store(d.path(), p.clone());
    let new = s.put(body(pattern(5000)), u64::MAX, None).await.unwrap();
    assert_eq!(
        DiskBlobStore::census(d.path().join("files")).unwrap(),
        parla_server::blob::Census {
            encrypted: 1,
            plain: 1
        },
        "doctor reports the mix"
    );
    assert_eq!(
        read(&s, &old.key, None).await.unwrap(),
        CANARY.repeat(100).into_bytes()
    );
    assert_eq!(
        read(&s, &old.key, Some((3, 9))).await.unwrap(),
        CANARY.as_bytes()[3..9]
    );
    assert_eq!(read(&s, &new.key, None).await.unwrap(), pattern(5000));
    assert!(s.exists(&old.key).unwrap() && s.exists(&new.key).unwrap());
    // Converting the plain one.
    assert_eq!(s.encrypt_plain().unwrap(), 1);
    assert_eq!(
        DiskBlobStore::census(d.path().join("files")).unwrap(),
        parla_server::blob::Census {
            encrypted: 2,
            plain: 0
        }
    );
    assert_eq!(
        read(&s, &old.key, None).await.unwrap(),
        CANARY.repeat(100).into_bytes()
    );
    for f in all_files(&d.path().join("files")) {
        assert!(!contains(&std::fs::read(f).unwrap(), CANARY.as_bytes()));
    }
}

// ----------------------------------------------------------- over HTTP

async fn encrypted_server(master: &str) -> TestServer {
    let m = master.to_owned();
    start_with(move |c: &mut Config| c.encryption.master_key = Some(key(&m))).await
}

fn loaded_for(dir: &Path, master: Option<&str>) -> parla_server::cli::settings::Loaded {
    let dir = dir.display().to_string();
    let master = master.map(str::to_owned);
    let env = move |k: &str| match k {
        "PARLA_SERVER_DATA_DIR" => Some(dir.clone()),
        "PARLA_SERVER_ENCRYPTION_MASTER_KEY" => master.clone(),
        _ => None,
    };
    parla_server::cli::settings::load(None, &env).unwrap()
}

#[tokio::test]
async fn an_uploaded_file_is_encrypted_on_disk_and_downloads_intact() {
    let master = new_key();
    let srv = encrypted_server(&master).await;
    let alice = srv.client("alice").await;
    let content = format!("{CANARY} and more text").repeat(5000).into_bytes();
    let f = alice
        .upload("notes.txt", "text/plain", content.clone())
        .await;
    let got = alice.content_resp(&f.id, "", &[]).await;
    got.expect(200);
    assert_eq!(got.body, content);
    let part = alice
        .content_resp(&f.id, "", &[("range", "bytes=70000-70099")])
        .await;
    assert_eq!(part.status, 206);
    assert_eq!(part.body, content[70000..70100]);
    let files = all_files(&srv.dir.path().join("files"));
    assert!(!files.is_empty());
    for p in files {
        assert!(!contains(&std::fs::read(&p).unwrap(), CANARY.as_bytes()));
    }
    // Discovery says so.
    let d = alice.without_token().get("/.well-known/parla").await.json();
    let names: Vec<&str> = d["extensions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"encryption-at-rest"));
}

#[tokio::test]
async fn without_a_master_key_everything_is_as_before_and_says_so() {
    let srv = start().await;
    let alice = srv.client("alice").await;
    let f = alice
        .upload("n.txt", "text/plain", CANARY.repeat(10).into_bytes())
        .await;
    alice.content_resp(&f.id, "", &[]).await.expect(200);
    assert!(
        all_files(&srv.dir.path().join("files"))
            .iter()
            .any(|p| contains(&std::fs::read(p).unwrap(), CANARY.as_bytes())),
        "plain files stay plain without a key"
    );
    let d = alice.without_token().get("/.well-known/parla").await.json();
    assert!(d["extensions"].as_array().unwrap().is_empty());
    let c = parla_server::cli::doctor::run(&loaded_for(srv.dir.path(), None));
    let line = c.iter().find(|k| k.name == "encryption at rest").unwrap();
    assert!(line.detail.starts_with("off"), "{}", line.detail);
}

#[tokio::test]
async fn doctor_reports_the_key_state_and_the_blob_mix() {
    if common::pg::sqlite_only("it reads the SQLite file or its key table") {
        return;
    }
    let master = new_key();
    let srv = encrypted_server(&master).await;
    let alice = srv.client("alice").await;
    alice.upload("n.txt", "text/plain", pattern(100)).await;
    let c = parla_server::cli::doctor::run(&loaded_for(srv.dir.path(), Some(&master)));
    let get = |n: &str| c.iter().find(|k| k.name == n).map(|k| k.detail.clone());
    assert!(get("encryption at rest").unwrap().starts_with("on"));
    assert!(get("encryption keys").unwrap().contains("1 generation"));
    assert!(get("blobs").unwrap().contains("1 encrypted, 0 plain"));
    // A wrong master key is a failing check.
    let wrong = parla_server::cli::doctor::run(&loaded_for(srv.dir.path(), Some(&new_key())));
    let k = wrong.iter().find(|k| k.name == "encryption keys").unwrap();
    assert_eq!(k.status, parla_server::cli::doctor::Status::Fail);
}

// ------------------------------------------------------------ database

async fn enrol_totp(srv: &TestServer) -> (Client, Vec<u8>) {
    give_password(srv, "alice", GOOD_PASSWORD);
    let s = sign_in(srv, "alice", GOOD_PASSWORD).await;
    let c = s.raw(srv);
    let r = c
        .post_json("/v1/me/totp", &json!({ "password": GOOD_PASSWORD }))
        .await
        .expect(200)
        .json();
    (c, base32_decode(r["secret"].as_str().unwrap()).unwrap())
}

#[tokio::test]
async fn a_totp_secret_is_not_in_the_database_file_in_clear() {
    if common::pg::sqlite_only("it reads the SQLite file or its key table") {
        return;
    }
    let master = new_key();
    let srv = encrypted_server(&master).await;
    let (c, secret) = enrol_totp(&srv).await;
    let b32 = parla_server::auth::totp::base32_encode(&secret);
    assert!(
        !contains(&db_bytes(srv.dir.path()), b32.as_bytes()),
        "sealed at enrolment"
    );
    // It still works: confirming with a code computed from the secret.
    let now_s = srv.state.clock.now_us() / 1_000_000;
    c.post_json(
        "/v1/me/totp/confirm",
        &json!({ "code": code_at(&secret, step_of(now_s)) }),
    )
    .await
    .expect(200);
    assert!(
        !contains(&db_bytes(srv.dir.path()), b32.as_bytes()),
        "sealed after use"
    );
    let status = c.get("/v1/me/totp").await.expect(200).json();
    assert_eq!(status["enabled"], true);

    // The control: without a key the same secret is in the file.
    let plain = start().await;
    let (_, secret) = enrol_totp(&plain).await;
    let b32 = parla_server::auth::totp::base32_encode(&secret);
    assert!(contains(&db_bytes(plain.dir.path()), b32.as_bytes()));
}

#[tokio::test]
async fn plaintext_secrets_are_sealed_lazily_and_by_a_sweep() {
    let d = tempfile::tempdir().unwrap();
    let s = db_in(d.path());
    let u = s.create_user(common::new_user("zed")).unwrap();
    let u2 = s.create_user(common::new_user("yan")).unwrap();
    let data = r#"{"secret":"JBSWY3DPEHPK3PXP","confirmed":true,"last_step":0}"#;
    s.set_credential(&u.id, "totp", data).unwrap();
    s.set_credential(&u2.id, "totp", data).unwrap();
    assert!(contains(&db_bytes(d.path()), b"JBSWY3DPEHPK3PXP"));
    let p = provider(d.path(), &new_key(), &[]);
    let org = s.get_org().unwrap().id;
    s.configure_sealer(Arc::new(Sealer::new(p, org)));
    assert_eq!(s.sealed_census().unwrap(), (0, 2));
    // Lazy: reading returns the plaintext and seals the row.
    assert_eq!(s.credential(&u.id, "totp").unwrap().unwrap(), data);
    assert_eq!(s.sealed_census().unwrap(), (1, 1));
    // The sweep: the rest.
    assert_eq!(s.seal_existing().unwrap(), 1);
    assert_eq!(s.sealed_census().unwrap(), (2, 0));
    assert_eq!(s.credential(&u2.id, "totp").unwrap().unwrap(), data);
    // Other credential kinds are not touched.
    s.set_credential(&u.id, "password", "$argon2id$x").unwrap();
    assert_eq!(
        s.credential(&u.id, "password").unwrap().unwrap(),
        "$argon2id$x"
    );
    // The scrub removes the old plaintext from free pages and the log.
    s.scrub().unwrap();
    assert!(!contains(&db_bytes(d.path()), b"JBSWY3DPEHPK3PXP"));
}

#[test]
fn a_sealed_field_is_bound_to_its_row_and_purpose() {
    let d = tempfile::tempdir().unwrap();
    db_in(d.path());
    let sealer = Sealer::new(provider(d.path(), &new_key(), &[]), "org_1");
    let a = sealer
        .seal("credential.totp", "u1:totp", "the secret")
        .unwrap();
    assert!(a.starts_with("enc1:1:") && !a.contains("the secret"));
    assert_eq!(
        sealer.open("credential.totp", "u1:totp", &a).unwrap(),
        "the secret"
    );
    assert!(
        sealer.open("credential.totp", "u2:totp", &a).is_err(),
        "another row"
    );
    assert!(
        sealer.open("credential.other", "u1:totp", &a).is_err(),
        "another purpose"
    );
    let mut broken = a.clone();
    broken.push('A');
    assert!(sealer.open("credential.totp", "u1:totp", &broken).is_err());
    assert_eq!(
        sealer.open("credential.totp", "u1:totp", "plain").unwrap(),
        "plain"
    );
    // Another organisation's sealer cannot open it either.
    let other = Sealer::new(sealer.keys().clone(), "org_2");
    assert!(other.open("credential.totp", "u1:totp", &a).is_err());
}

// ------------------------------------------------------------- pepper

fn stored_hash(srv: &TestServer, login: &str) -> String {
    let st = srv.storage();
    sql(&*st)
        .credential(&user_id(srv, login), "password")
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn the_pepper_upgrades_old_hashes_on_the_next_sign_in() {
    let master = new_key();
    let srv = encrypted_server(&master).await;
    // A hash from before the key was configured.
    give_password(&srv, "alice", GOOD_PASSWORD);
    let old = stored_hash(&srv, "alice");
    assert!(old.starts_with("$argon2id$"));
    // A wrong password does not upgrade anything.
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let r = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", "wrong wrong wrong"),
            ],
        )
        .await;
    assert_eq!(r.status, 401);
    assert_eq!(stored_hash(&srv, "alice"), old);
    // The right one signs in and stores a peppered hash.
    sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let new = stored_hash(&srv, "alice");
    assert!(new.starts_with("pp1:1:$argon2id$"), "{}", &new[..20]);
    assert!(
        !parla_server::auth::password::verify(&new["pp1:1:".len()..], GOOD_PASSWORD),
        "the stored hash alone does not verify the password: the pepper is needed"
    );
    // And it keeps working.
    sign_in(&srv, "alice", GOOD_PASSWORD).await;
    assert_eq!(stored_hash(&srv, "alice"), new, "no second rewrite");
    // New passwords are peppered from the start.
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    s.raw(&srv)
        .post_json(
            "/v1/me/password",
            &json!({"current_password": GOOD_PASSWORD, "new_password": "another good passphrase"}),
        )
        .await
        .expect(204);
    assert!(stored_hash(&srv, "alice").starts_with("pp1:1:"));
    sign_in(&srv, "alice", "another good passphrase").await;
}

#[tokio::test]
async fn without_a_key_passwords_are_plain_hashes() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    sign_in(&srv, "alice", GOOD_PASSWORD).await;
    assert!(stored_hash(&srv, "alice").starts_with("$argon2id$"));
}

// ------------------------------------------------------------ rotation

#[tokio::test]
async fn rotating_the_master_key_rewraps_keys_and_rewrites_no_content() {
    let d = tempfile::tempdir().unwrap();
    db_in(d.path());
    let (a, b) = (new_key(), new_key());
    let p = provider(d.path(), &a, &[]);
    let s = store(d.path(), p.clone());
    let content = pattern(2 * CHUNK + 7);
    let put = s.put(body(content.clone()), u64::MAX, None).await.unwrap();
    let sealer = Sealer::new(p.clone(), "org_1");
    let field = sealer
        .seal("credential.totp", "u1:totp", "keep me")
        .unwrap();
    let on_disk = std::fs::read(blob_file(d.path())).unwrap();
    drop((s, sealer, p));

    // The new key alone cannot open the old database.
    assert!(MasterKeyProvider::open(d.path().join("org.db"), key(&b), vec![]).is_err());
    // With the old one listed it can; keys are re-wrapped.
    let p = provider(d.path(), &b, &[&a]);
    assert_eq!(p.status().unwrap().under_previous_master, 1);
    let seen = crypt::inspect(&d.path().join("org.db"), &key(&b), &[key(&a)]).unwrap();
    assert_eq!(seen.under_previous_master, 1);
    let db = SqliteStorage::open(d.path().join("org.db"), OpenOptions::default()).unwrap();
    let rotate = || db.operator_rotate_keys(&p, false).unwrap();
    assert_eq!(rotate(), (1, None));
    assert_eq!(rotate(), (0, None), "nothing left to re-wrap");
    assert_eq!(p.status().unwrap().under_previous_master, 0);
    drop((db, p));

    // Now the old key is not needed, and is no longer enough.
    assert!(MasterKeyProvider::open(d.path().join("org.db"), key(&a), vec![]).is_err());
    let p = provider(d.path(), &b, &[]);
    let s = store(d.path(), p.clone());
    assert_eq!(read(&s, &put.key, None).await.unwrap(), content);
    assert_eq!(
        Sealer::new(p.clone(), "org_1")
            .open("credential.totp", "u1:totp", &field)
            .unwrap(),
        "keep me"
    );
    assert_eq!(
        std::fs::read(blob_file(d.path())).unwrap(),
        on_disk,
        "content untouched"
    );

    // A new data key generation: new files use it, old ones keep theirs.
    assert_eq!(p.add_generation().unwrap(), 2);
    assert_eq!(p.current("org_1"), Some(2));
    let s = store(d.path(), p.clone());
    let fresh = s.put(body(pattern(9000)), u64::MAX, None).await.unwrap();
    assert_eq!(read(&s, &fresh.key, None).await.unwrap(), pattern(9000));
    assert_eq!(read(&s, &put.key, None).await.unwrap(), content);
    let mut ids: Vec<u32> = all_files(&d.path().join("files/blobs"))
        .iter()
        .map(|f| u32::from_be_bytes(std::fs::read(f).unwrap()[12..16].try_into().unwrap()))
        .collect();
    ids.sort();
    assert_eq!(ids, [1, 2]);
    // Sealed fields name their generation too.
    let sealer = Sealer::new(p, "org_1");
    assert!(
        sealer
            .seal("credential.totp", "u1:totp", "x")
            .unwrap()
            .starts_with("enc1:2:")
    );
    assert_eq!(
        sealer.open("credential.totp", "u1:totp", &field).unwrap(),
        "keep me"
    );
}

/// The counts of each recorded key rotation, read after opening the database
/// again.
fn rotations(dir: &Path) -> Vec<String> {
    use parla_server_ext::{Actor, Outcome};
    let s = SqliteStorage::open(dir.join("org.db"), OpenOptions::default()).unwrap();
    let org = s.get_org().unwrap().id;
    let mut all = s.read_actions(None, 100).unwrap().records;
    all.retain(|r| r.action.action == "encryption.key_rotated");
    all.iter()
        .map(|r| {
            let a = &r.action;
            assert_eq!((&a.actor, a.outcome), (&Actor::Operator, Outcome::Ok));
            assert_eq!((a.target.kind.as_str(), &a.target.id), ("org", &org));
            assert!(a.ids.is_empty() && a.workspace.is_none());
            let counts: Vec<_> = a.counts.iter().map(|(k, v)| format!("{k}={v}")).collect();
            counts.join(" ")
        })
        .collect()
}

#[tokio::test]
async fn the_admin_command_rotates_seals_and_encrypts_in_one_go() {
    let d = tempfile::tempdir().unwrap();
    let s = db_in(d.path());
    let u = s.create_user(common::new_user("zed")).unwrap();
    s.set_credential(
        &u.id,
        "totp",
        r#"{"secret":"JBSWY3DPEHPK3PXP","confirmed":true}"#,
    )
    .unwrap();
    let plain = DiskBlobStore::open(d.path().join("files")).unwrap();
    plain
        .put(body(CANARY.repeat(50).into_bytes()), u64::MAX, None)
        .await
        .unwrap();
    drop((s, plain));

    let (a, b) = (new_key(), new_key());
    let mut cfg = Config::new("http://127.0.0.1:1", d.path());
    // Turning encryption on for an existing database.
    cfg.encryption.master_key = Some(key(&a));
    parla_server::cli::admin::run(
        &cfg,
        AdminCmd::RotateKey {
            new_data_key: false,
        },
    )
    .unwrap();
    assert_eq!(rotations(d.path()), ["rewrapped=0"]);
    let census = DiskBlobStore::census(d.path().join("files")).unwrap();
    assert_eq!((census.encrypted, census.plain), (1, 0));
    assert!(!contains(&db_bytes(d.path()), b"JBSWY3DPEHPK3PXP"));
    for f in all_files(&d.path().join("files")) {
        assert!(!contains(&std::fs::read(f).unwrap(), CANARY.as_bytes()));
    }
    // Rotating the master key and adding a data key generation.
    cfg.encryption.master_key = Some(key(&b));
    cfg.encryption.previous_master_keys = vec![key(&a)];
    parla_server::cli::admin::run(&cfg, AdminCmd::RotateKey { new_data_key: true }).unwrap();
    let st = crypt::inspect(&d.path().join("org.db"), &key(&b), &[]).unwrap();
    assert_eq!(
        (st.generations, st.current, st.under_previous_master),
        (2, 2, 0)
    );
    assert_eq!(
        rotations(d.path()),
        ["rewrapped=0", "new_data_keys=1 rewrapped=1"]
    );
    // The server starts with the new key alone and reads the old secret.
    let mut cfg = Config::new("http://127.0.0.1:1", d.path());
    cfg.encryption.master_key = Some(key(&b));
    let state = parla_server::AppState::open(cfg).unwrap();
    let org = state.resolver.resolve(None, "/").unwrap();
    let c = sql(&*org.storage)
        .credential(&u.id, "totp")
        .unwrap()
        .unwrap();
    assert!(c.contains("JBSWY3DPEHPK3PXP"));
    drop(state);
    // Without a key configured the command refuses.
    let cfg = Config::new("http://127.0.0.1:1", d.path());
    assert!(
        parla_server::cli::admin::run(
            &cfg,
            AdminCmd::RotateKey {
                new_data_key: false
            }
        )
        .is_err()
    );
}

#[tokio::test]
async fn rotate_key_encrypts_the_files_even_when_the_journal_stays() {
    let d = tempfile::tempdir().unwrap();
    let s = db_in(d.path());
    let u = s.create_user(common::new_user("zed")).unwrap();
    s.set_credential(&u.id, "totp", &totp(OLD_SECRET)).unwrap();
    let plain = DiskBlobStore::open(d.path().join("files")).unwrap();
    plain
        .put(body(CANARY.repeat(50).into_bytes()), u64::MAX, None)
        .await
        .unwrap();
    drop((s, plain));
    let mut cfg = Config::new("http://127.0.0.1:1", d.path());
    cfg.encryption.master_key = Some(key(&new_key()));
    let rotate = || {
        let cmd = AdminCmd::RotateKey {
            new_data_key: false,
        };
        parla_server::cli::admin::run(&cfg, cmd)
    };

    let held = common::wal::HeldCheckpoint::start(&d.path().join("org.db"));
    let failed = rotate().unwrap_err();
    assert!(failed.contains("org.db-wal"), "{failed}");
    let census = DiskBlobStore::census(d.path().join("files")).unwrap();
    assert_eq!((census.encrypted, census.plain), (1, 0));
    // Still so when it is run again with no secret left to seal.
    assert!(rotate().is_err());
    held.finish();
    rotate().unwrap();
    assert!(!contains(&db_bytes(d.path()), OLD_SECRET.as_bytes()));
}

/// An organisation in PostgreSQL that ran with encryption on, then got a secret
/// and a file in the clear (as from before the key existed).
struct PgInstall {
    d: tempfile::TempDir,
    db: common::pg::TempDb,
    master: String,
    /// Has a sealed secret; `newcomer` has one in the clear.
    user: String,
    newcomer: String,
    old_file: String,
    plain_file: String,
}

const OLD_SECRET: &str = "JBSWY3DPEHPK3PXP";
const PLAIN_SECRET: &str = "KRSXG5CTMVRXEZLU";

fn totp(secret: &str) -> String {
    json!({ "secret": secret, "confirmed": true }).to_string()
}

fn blobs_of(state: &parla_server::AppState) -> Arc<dyn BlobStore> {
    let org = state.resolver.resolve(None, "/").unwrap();
    parla_server::store::files_of(&*org.storage)
        .unwrap()
        .blobs()
        .unwrap()
}

impl PgInstall {
    /// `None` when there is no PostgreSQL to test against.
    async fn new() -> Option<Self> {
        let mut i = Self {
            d: tempfile::tempdir().unwrap(),
            db: common::pg::TempDb::create()?,
            master: new_key(),
            user: String::new(),
            newcomer: String::new(),
            old_file: String::new(),
            plain_file: String::new(),
        };
        let state = parla_server::AppState::open(i.config(&i.master, &[])).unwrap();
        let org = state.resolver.resolve(None, "/").unwrap();
        let s = sql(&*org.storage);
        i.user = s.create_user(common::new_user("zed")).unwrap().id;
        i.newcomer = s.create_user(common::new_user("yan")).unwrap().id;
        s.set_credential(&i.user, "totp", &totp(OLD_SECRET))
            .unwrap();
        let blobs = blobs_of(&state);
        let put = blobs.put(body(pattern(70_000)), u64::MAX, None);
        i.old_file = put.await.unwrap().key;
        drop((org, blobs, state));

        i.bare()
            .set_credential(&i.newcomer, "totp", &totp(PLAIN_SECRET))
            .unwrap();
        let plain = DiskBlobStore::open(i.d.path().join("files")).unwrap();
        let put = plain.put(body(CANARY.repeat(50).into_bytes()), u64::MAX, None);
        i.plain_file = put.await.unwrap().key;
        assert_eq!(i.bare().sealed_census().unwrap(), (1, 1));
        Some(i)
    }

    /// The database without the keys.
    fn bare(&self) -> SqliteStorage {
        SqliteStorage::open_pg(&self.db.cfg, OpenOptions::default()).unwrap()
    }

    fn config(&self, master: &str, previous: &[&str]) -> Config {
        let mut cfg = Config::new("http://127.0.0.1:1", self.d.path());
        cfg.storage.backend = parla_server::store::StorageBackend::Postgres;
        cfg.storage.postgres = Some(self.db.cfg.clone());
        cfg.encryption.master_key = Some(key(master));
        cfg.encryption.previous_master_keys = previous.iter().map(|k| key(k)).collect();
        cfg
    }

    /// Leaves an `org.db` whose key 1 is another one under the same master key,
    /// as an organisation that moved to PostgreSQL has.
    fn leave_org_db(&self) {
        drop(db_in(self.d.path()));
        provider(self.d.path(), &self.master, &[]);
    }

    /// Whether a server started with `master` alone reads every secret and file.
    async fn assert_all_read(&self, master: &str) {
        let state = parla_server::AppState::open(self.config(master, &[])).unwrap();
        let org = state.resolver.resolve(None, "/").unwrap();
        for (user, secret) in [(&self.user, OLD_SECRET), (&self.newcomer, PLAIN_SECRET)] {
            let c = sql(&*org.storage).credential(user, "totp").unwrap();
            assert!(c.unwrap().contains(secret));
        }
        let blobs = blobs_of(&state);
        let old = read(&*blobs, &self.old_file, None).await.unwrap();
        assert_eq!(old, pattern(70_000));
        let plain = read(&*blobs, &self.plain_file, None).await.unwrap();
        assert_eq!(plain, CANARY.repeat(50).into_bytes());
    }

    /// Rotates to a new master key and checks PostgreSQL, the files and a server
    /// that has the new key only.
    async fn rotate_and_check(&self, new_data_key: bool) {
        let next = new_key();
        parla_server::cli::admin::run(
            &self.config(&next, &[&self.master]),
            AdminCmd::RotateKey { new_data_key },
        )
        .unwrap();
        let st = crypt::inspect_pg(&self.db.cfg, &key(&next), &[]).unwrap();
        let generations = if new_data_key { 2 } else { 1 };
        assert_eq!(
            (st.generations, st.current, st.under_previous_master),
            (generations, generations as u32, 0)
        );
        assert_eq!(self.bare().sealed_census().unwrap(), (2, 0));
        let census = DiskBlobStore::census(self.d.path().join("files")).unwrap();
        assert_eq!((census.encrypted, census.plain), (2, 0));
        for f in all_files(&self.d.path().join("files")) {
            assert!(!contains(&std::fs::read(f).unwrap(), CANARY.as_bytes()));
        }
        self.assert_all_read(&next).await;

        // What the server writes from now on is read after a restart too.
        let later = pattern(9_000);
        let state = parla_server::AppState::open(self.config(&next, &[])).unwrap();
        let org = state.resolver.resolve(None, "/").unwrap();
        let s = sql(&*org.storage);
        let user = s.create_user(common::new_user("xia")).unwrap().id;
        s.set_credential(&user, "totp", &totp("MFRGGZDFMZTWQ2LK"))
            .unwrap();
        let blobs = blobs_of(&state);
        let put = blobs.put(body(later.clone()), u64::MAX, None);
        let k = put.await.unwrap().key;
        drop((org, blobs, state));
        let state = parla_server::AppState::open(self.config(&next, &[])).unwrap();
        let org = state.resolver.resolve(None, "/").unwrap();
        let c = sql(&*org.storage).credential(&user, "totp").unwrap();
        assert!(c.unwrap().contains("MFRGGZDFMZTWQ2LK"));
        let blobs = blobs_of(&state);
        assert_eq!(read(&*blobs, &k, None).await.unwrap(), later);
    }

    async fn rotate_without_org_db(new_data_key: bool) {
        let Some(i) = Self::new().await else { return };
        i.rotate_and_check(new_data_key).await;
        assert!(db_bytes(i.d.path()).is_empty() && !i.d.path().join("org.db").exists());
    }

    async fn rotate_beside_org_db(new_data_key: bool) {
        let Some(i) = Self::new().await else { return };
        i.leave_org_db();
        let before = db_bytes(i.d.path());
        i.rotate_and_check(new_data_key).await;
        assert!(before == db_bytes(i.d.path()), "org.db was written to");
    }
}

/// The recovery of `docs/server/operations.md` ("After a rotation with an older
/// version"): what goes with the keys of the old `org.db` in the scratch copy.
/// A picture made from a file is not in an export of its own, so it gets a row.
const EXPORT_DERIVED: &str = "INSERT INTO files (id, name, state, created, sha256)
    SELECT 'recover-' || k, k, 'attached', 0, k
    FROM (SELECT thumb_key AS k FROM file_thumbs
          UNION SELECT blob_key FROM file_previews
          UNION SELECT sha256 FROM preview_images) AS derived";

/// The same recovery: prints the key rows of `org.db` for the scratch copy.
const ORG_DB_KEYS: &str = "SELECT 'INSERT INTO enc_keys (id, wrapped, master_id, created) VALUES ('
    || id || ', decode(''' || hex(wrapped) || ''', ''hex''), ''' || master_id || ''', '
    || created || ') ON CONFLICT (id) DO UPDATE SET wrapped = excluded.wrapped,
    master_id = excluded.master_id, created = excluded.created;' FROM enc_keys";

/// The two ways `rotate-key` got a PostgreSQL install wrong.
#[derive(Clone, Copy, PartialEq)]
enum OldForm {
    /// Re-wrapped the keys and added the new one in `org.db`, not in PostgreSQL.
    OrgDbOnly,
    /// Did that in PostgreSQL, then encrypted with the keys of `org.db`.
    MixedKeys,
}

impl PgInstall {
    fn sql(&self, statements: &str) {
        parla_server::store::pg_off_runtime(|| {
            let mut c = self.db.cfg.connect().unwrap();
            c.batch_execute(statements).unwrap();
        });
    }

    /// What `rotate-key` did before it read its keys from PostgreSQL.
    fn old_rotation(&self, form: OldForm, next: &str, new_data_key: bool) {
        let st = self.bare();
        let org = st.get_org().unwrap().id;
        let keys = provider(self.d.path(), next, &[&self.master]);
        let org_db = self.d.path().join("org.db");
        let (_, printed) = match form {
            OldForm::MixedKeys => st.operator_rotate_keys(&keys, new_data_key),
            OldForm::OrgDbOnly => SqliteStorage::open(org_db, OpenOptions::default())
                .unwrap()
                .operator_rotate_keys(&keys, new_data_key),
        }
        .unwrap();
        assert_eq!(printed, new_data_key.then_some(2));
        st.configure_sealer(Arc::new(Sealer::new(keys.clone(), org.clone())));
        assert_eq!(st.seal_existing().unwrap(), 1);
        let files = self.d.path().join("files");
        DiskBlobStore::open_encrypted(files, BlobCrypto::new(keys, org))
            .unwrap()
            .encrypt_plain()
            .unwrap();
    }

    /// The statements that `ORG_DB_KEYS` prints, less the row of `except`.
    fn org_db_keys(&self, except: Option<u32>) -> String {
        let c = rusqlite::Connection::open(self.d.path().join("org.db")).unwrap();
        let filter = except.map_or(String::new(), |id| format!(" WHERE id <> {id}"));
        let mut q = c.prepare(&format!("{ORG_DB_KEYS}{filter}")).unwrap();
        let rows = q.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.collect::<Result<Vec<_>, _>>().unwrap().join("\n")
    }

    /// PostgreSQL still has its one key under the old master key: without that
    /// one no server starts, with it the fixed command moves the key over.
    async fn put_the_old_master_key_back(&self, next: &str) {
        let st = crypt::inspect_pg(&self.db.cfg, &key(&self.master), &[]).unwrap();
        assert_eq!((st.generations, st.under_previous_master), (1, 0));
        let e = parla_server::AppState::open(self.config(next, &[]))
            .err()
            .expect("refused");
        assert!(e.contains("no configured master key opens"), "{e}");
        assert!(!e.contains(next) && !e.contains(&self.master));

        let cfg = self.config(next, &[&self.master]);
        let state = parla_server::AppState::open(cfg.clone()).unwrap();
        let old = read(&*blobs_of(&state), &self.old_file, None).await;
        assert_eq!(old.unwrap(), pattern(70_000));
        drop(state);
        let again = AdminCmd::RotateKey {
            new_data_key: false,
        };
        parla_server::cli::admin::run(&cfg, again).unwrap();
        let st = crypt::inspect_pg(&self.db.cfg, &key(next), &[]).unwrap();
        assert_eq!((st.generations, st.under_previous_master), (1, 0));
    }

    async fn recover(form: OldForm, new_data_key: bool) {
        let Some(i) = Self::new().await else { return };
        i.leave_org_db();
        let thumb = DiskBlobStore::open(i.d.path().join("files")).unwrap();
        let thumb = thumb.put(body(pattern(3_000)), u64::MAX, None).await;
        let thumb = thumb.unwrap().key;
        i.sql(&format!(
            "INSERT INTO files (id, name, state, created, sha256) VALUES
                 ('f_1', 'old', 'attached', 1, '{}'), ('f_2', 'plain', 'attached', 1, '{}');
             INSERT INTO file_thumbs (sha256, width, thumb_key, out_w, out_h, mime)
                 VALUES ('{}', 360, '{thumb}', 1, 1, 'image/png')",
            i.old_file, i.plain_file, i.plain_file
        ));
        let next = new_key();
        i.old_rotation(form, &next, new_data_key);
        if form == OldForm::OrgDbOnly {
            i.put_the_old_master_key_back(&next).await;
        }

        // The damage: what was in the clear is lost to the server.
        let state = parla_server::AppState::open(i.config(&next, &[])).unwrap();
        let org = state.resolver.resolve(None, "/").unwrap();
        let secret = sql(&*org.storage).credential(&i.newcomer, "totp");
        // Only a new key that is in PostgreSQL too opens what it sealed.
        let new_in_both = form == OldForm::MixedKeys && new_data_key;
        assert_eq!(secret.is_ok(), new_in_both);
        for k in [&i.plain_file, &thumb] {
            assert!(read(&*blobs_of(&state), k, None).await.is_err());
        }
        drop((org, state));

        // In a scratch copy (here the same database, put back afterwards), the
        // keys of org.db open the files, and the export has them in the clear.
        i.sql("CREATE TABLE kept AS SELECT * FROM enc_keys");
        i.sql(&i.org_db_keys(new_in_both.then_some(2)));
        i.sql(EXPORT_DERIVED);
        let state = parla_server::AppState::open(i.config(&next, &[&i.master])).unwrap();
        let org = state.resolver.resolve(None, "/").unwrap();
        let out = i.d.path().join("recovered");
        let opts = parla_server::archive::ExportOptions {
            workspace: None,
            since: None,
            no_files: false,
            user: None,
            public_only: false,
        };
        let m = parla_server::archive::export::export(org.storage.clone(), opts, out.clone());
        let m = m.await.unwrap();
        assert_eq!((m.blobs, &m.scope["missing_blobs"]), (2, &json!(1)));
        drop((org, state));
        i.sql(
            "DELETE FROM enc_keys; INSERT INTO enc_keys SELECT * FROM kept; DROP TABLE kept;
             DELETE FROM files WHERE id LIKE 'recover-%'",
        );

        // Back in the real one, the fixed command encrypts them with its keys.
        for f in all_files(&out.join("blobs")) {
            let name = f.file_name().unwrap().to_str().unwrap();
            let to = i.d.path().join("files/blobs").join(&name[..2]);
            std::fs::create_dir_all(&to).unwrap();
            std::fs::copy(&f, to.join(name)).unwrap();
        }
        let cfg = i.config(&next, &[]);
        parla_server::cli::admin::run(
            &cfg,
            AdminCmd::RotateKey {
                new_data_key: false,
            },
        )
        .unwrap();
        let state = parla_server::AppState::open(cfg.clone()).unwrap();
        let blobs = blobs_of(&state);
        let plain = read(&*blobs, &i.plain_file, None).await.unwrap();
        assert_eq!(plain, CANARY.repeat(50).into_bytes());
        for (k, len) in [(&i.old_file, 70_000), (&thumb, 3_000)] {
            assert_eq!(read(&*blobs, k, None).await.unwrap(), pattern(len));
        }
        drop((blobs, state));
        let census = DiskBlobStore::census(i.d.path().join("files")).unwrap();
        assert_eq!(census.plain, 0);

        // A secret sealed with the wrong key is set up again by its owner.
        let login = "yan".to_owned();
        parla_server::cli::admin::run(&cfg, AdminCmd::ResetSecondFactor { login }).unwrap();
        let state = parla_server::AppState::open(cfg).unwrap();
        let org = state.resolver.resolve(None, "/").unwrap();
        let s = sql(&*org.storage);
        assert_eq!(s.credential(&i.newcomer, "totp").unwrap(), None);
        let kept = s.credential(&i.user, "totp").unwrap().unwrap();
        assert!(kept.contains(OLD_SECRET));
    }
}

#[tokio::test]
async fn a_rotation_that_changed_only_org_db_is_recovered() {
    PgInstall::recover(OldForm::OrgDbOnly, false).await;
}

#[tokio::test]
async fn a_rotation_that_changed_only_org_db_is_recovered_with_its_new_data_key() {
    PgInstall::recover(OldForm::OrgDbOnly, true).await;
}

#[tokio::test]
async fn a_rotation_with_mixed_keys_is_recovered() {
    PgInstall::recover(OldForm::MixedKeys, false).await;
}

#[tokio::test]
async fn a_rotation_with_mixed_keys_and_a_new_data_key_is_recovered() {
    PgInstall::recover(OldForm::MixedKeys, true).await;
}

#[test]
fn the_recovery_statements_are_the_documented_ones() {
    let docs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/server/operations.md");
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let docs = words(&std::fs::read_to_string(docs).unwrap());
    for sql in [EXPORT_DERIVED, ORG_DB_KEYS] {
        assert!(docs.contains(&words(sql)), "not in the docs: {sql}");
    }
}

#[tokio::test]
async fn a_rotation_on_postgres_creates_no_org_db() {
    PgInstall::rotate_without_org_db(false).await;
}

#[tokio::test]
async fn a_rotation_with_a_new_data_key_on_postgres_creates_no_org_db() {
    PgInstall::rotate_without_org_db(true).await;
}

#[tokio::test]
async fn a_rotation_on_postgres_ignores_the_keys_of_an_old_org_db() {
    PgInstall::rotate_beside_org_db(false).await;
}

#[tokio::test]
async fn a_rotation_with_a_new_data_key_on_postgres_ignores_the_keys_of_an_old_org_db() {
    PgInstall::rotate_beside_org_db(true).await;
}

#[tokio::test]
async fn a_server_with_a_wrong_master_key_does_not_start() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::new("http://127.0.0.1:1", d.path());
    let good = new_key();
    cfg.encryption.master_key = Some(key(&good));
    parla_server::AppState::open(cfg).unwrap();
    let mut cfg = Config::new("http://127.0.0.1:1", d.path());
    let wrong = new_key();
    cfg.encryption.master_key = Some(key(&wrong));
    let e = parla_server::AppState::open(cfg).err().expect("refused");
    assert!(!e.contains(&wrong) && !e.contains(&good));
}

#[tokio::test]
async fn a_streamed_archive_is_encrypted_at_rest() {
    let d = tempfile::tempdir().unwrap();
    let s = store(d.path(), Arc::new(Fixed(1)));
    let key = "a1".repeat(32);
    let data = pattern(200 * 1024);
    let mut writer = s.open_archive(&key, 1 << 20).await.unwrap();
    for chunk in data.chunks(9000) {
        writer.write(chunk).await.unwrap();
    }
    let put = writer.finish().await.unwrap();
    assert_eq!(put.size, data.len() as u64);

    let raw = std::fs::read(d.path().join("files/archives").join(&key)).unwrap();
    assert_eq!(&raw[..8], parla_server::blob::seal::MAGIC);
    assert!(!contains(&raw, &data[..256]), "plaintext on disk");
    let leftovers: Vec<_> = all_files(&d.path().join("files/archives"))
        .into_iter()
        .filter(|p| p.to_string_lossy().contains(".part-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    let r = s.get_archive(&key, None).await.unwrap();
    assert_eq!(r.total, data.len() as u64);
    let mut body = r.body;
    let mut got = vec![];
    while let Some(c) = body.next().await {
        got.extend_from_slice(&c.unwrap());
    }
    assert_eq!(got, data);
}
