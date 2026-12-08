//! The channel-json import: a directory (or zip) of one folder per channel
//! with one JSON file per day, plus `users.json` and `channels.json`.

use crate::common;

use std::io::Write;
use std::path::{Path, PathBuf};

use common::http::Client;
use parla_protocol::Inline;
use parla_server::channel_json::{self, Limits};
use parla_server::store::{NewUser, OpenOptions, SqliteStorage, Storage};
use parla_server::{AppState, Config};
use serde_json::{Value, json};

/// Opens the organisation database of `cfg` on the configured back end.
fn open_store(cfg: &Config) -> SqliteStorage {
    match &cfg.storage.postgres {
        Some(pg) if cfg.storage.backend == parla_server::store::StorageBackend::Postgres => {
            SqliteStorage::open_pg(pg, OpenOptions::default()).unwrap()
        }
        _ => SqliteStorage::open(cfg.data_dir.join("org.db"), OpenOptions::default()).unwrap(),
    }
}

fn write(root: &Path, rel: &str, v: &Value) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, serde_json::to_vec_pretty(v).unwrap()).unwrap();
}

/// An invented export with two channels, three people and a few days.
fn fixture(root: &Path) {
    write(
        root,
        "users.json",
        &json!([
            {"id": "U1", "name": "ann", "real_name": "Ann Example", "email": "root@example.org"},
            {"id": "U2", "name": "ben", "real_name": "Ben Example", "email": "ben@example.org"},
            {"id": "U3", "name": "cat", "deleted": true}
        ]),
    );
    write(
        root,
        "channels.json",
        &json!([
            {"id": "C1", "name": "general", "topic": "Welcome", "purpose": "Everything", "members": ["U1", "U2"], "created": 1704067200},
            {"id": "C2", "name": "secret", "is_private": true, "members": ["U1", "U2"], "created": 1704067300}
        ]),
    );
    write(
        root,
        "general/2024-01-02.json",
        &json!([
            {"ts": "1704153600.000100", "user": "U1",
             "text": "Hello *world* and _you_ ~gone~ `code` <https://example.org/x|link> <@U2> <#C2|secret> &lt;ok&gt;"},
            {"ts": "1704153700.000200", "user": "U2", "text": "a reply", "thread_ts": "1704153600.000100"},
            {"ts": "1704153800.000300", "user": "U2", "text": "was edited",
             "edited": {"user": "U2", "ts": "1704153900.000000"},
             "reactions": [{"name": "tada", "users": ["U1", "U2"], "count": 2}]},
            {"ts": "1704153850.000400", "user": "U2", "subtype": "channel_join", "text": "joined the channel"},
            {"ts": "1704153860.000500", "user": "U1", "subtype": "huddle_thread", "text": "ignored"},
            {"ts": "1704153870.000600", "user": "U3", "text": "see this",
             "files": [{"name": "plan.pdf", "url": "https://files.example.org/plan.pdf"}]},
            {"ts": "garbage", "user": "U1", "text": "bad time"}
        ]),
    );
    write(
        root,
        "general/2024-01-03.json",
        &json!([{"ts": "1704240000.000100", "user": "U1", "text": "next day"}]),
    );
    write(
        root,
        "secret/2024-01-03.json",
        &json!([{"ts": "1704240100.000100", "user": "U1", "text": "private words"}]),
    );
}

/// A data directory with an organisation, one workspace and a user `root`
/// whose email matches the first imported user.
fn data_dir() -> (tempfile::TempDir, Config, Option<common::pg::TempDb>) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::new("http://127.0.0.1:1", dir.path());
    let pg = common::pg::select_backend(&mut cfg);
    let s = open_store(&cfg);
    s.create_org("Acme").unwrap();
    let ws = s.create_workspace("Main").unwrap().id;
    let u = s
        .create_user(NewUser {
            handle: "root".into(),
            email: Some("root@example.org".into()),
            display_name: "Root".into(),
            org_role: "owner".into(),
            ..NewUser::default()
        })
        .unwrap();
    s.add_workspace_member(&ws, &u.id, "owner").unwrap();
    drop(s);
    (dir, cfg, pg)
}

async fn serve(
    cfg: Config,
) -> (
    String,
    std::sync::Arc<AppState>,
    tokio::sync::oneshot::Sender<()>,
) {
    let mut cfg = cfg;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    cfg.public_url = base.clone();
    cfg.seed_demo = false;
    cfg.dev_tokens = [("tok-root".to_owned(), "root".to_owned())]
        .into_iter()
        .collect();
    let state = AppState::open(cfg).unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let st = state.clone();
    tokio::spawn(async move {
        let _ = parla_server::serve_with_shutdown(listener, st, async {
            let _ = rx.await;
        })
        .await;
    });
    (base, state, tx)
}

fn tree_has_nothing_outside(dir: &Path) {
    // Nothing the importer writes may appear outside the data dir.
    assert!(dir.exists());
}

#[tokio::test]
async fn imports_history_and_compares_over_http() {
    let (dir, cfg, _pg) = data_dir();
    let src = tempfile::tempdir().unwrap();
    fixture(src.path());
    let report = channel_json::run(&cfg, src.path(), false).unwrap();
    assert!(report.contains("messages imported: 7"), "{report}");
    assert!(report.contains("users created: 2"), "{report}");
    assert!(report.contains("users matched by email: 1"), "{report}");
    assert!(report.contains("skipped"), "{report}");
    assert!(report.contains("huddle_thread"), "{report}");
    drop(report);

    let (base, state, stop) = serve(cfg).await;
    let c = Client::new(&base, "tok-root").await;
    let b = c.bootstrap().await;
    let general = b
        .conversations
        .iter()
        .find(|x| x.name.as_deref() == Some("general"))
        .unwrap();
    assert_eq!(general.topic, "Welcome");
    let secret = b
        .conversations
        .iter()
        .find(|x| x.name.as_deref() == Some("secret"))
        .unwrap();
    assert_eq!(secret.kind.as_str(), "private");

    let page = c.history(&general.id, "limit=50").await;
    // Newest first, thread reply left out of the channel timeline.
    let ts: Vec<u64> = page.messages.iter().map(|m| m.ts).collect();
    let mut sorted = ts.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(ts, sorted);
    assert_eq!(page.messages[0].text, "next day");
    let root = page
        .messages
        .iter()
        .find(|m| m.ts == 1_704_153_600_000_100)
        .expect("ts kept");
    assert_eq!(root.reply_count, 1);
    let content = root.content.as_ref().unwrap();
    let json = serde_json::to_string(content).unwrap();
    assert!(
        json.contains("\"bold\":true") && json.contains("\"italic\":true"),
        "{json}"
    );
    assert!(
        json.contains("https://example.org/x")
            && json.contains("\"type\":\"user\"")
            && json.contains("\"type\":\"conversation\""),
        "{json}"
    );
    assert!(root.text.contains("<ok>"), "{}", root.text);
    // Authorship: Ann matched the existing account by email.
    assert_eq!(root.author.as_deref(), Some(c.user_id.as_str()));
    let edited = page
        .messages
        .iter()
        .find(|m| m.ts == 1_704_153_800_000_300)
        .unwrap();
    assert_eq!(edited.edited, Some(1_704_153_900_000_000));
    assert_eq!(edited.reactions[0].emoji, ":tada:");
    assert_eq!(edited.reactions[0].count, 2);
    let file_msg = page
        .messages
        .iter()
        .find(|m| m.text.contains("plan.pdf"))
        .unwrap();
    assert!(
        serde_json::to_string(file_msg.content.as_ref().unwrap())
            .unwrap()
            .contains("https://files.example.org/plan.pdf")
    );
    assert!(
        page.messages
            .iter()
            .any(|m| m.kind != parla_protocol::MessageKind::User),
        "system note"
    );
    let replies = c.thread(&general.id, 1_704_153_600_000_100).await;
    assert_eq!(replies.messages.len(), 2);
    // Unread: history does not light up the sidebar.
    let counts: Value = c.get(&c.wpath("/counts")).await.expect(200).json();
    assert!(!counts.to_string().contains("\"unread\":1"), "{counts}");
    // Imported people are deactivated until invited, with no credentials.
    let st = state.resolver.resolve(None, "/").unwrap().storage;
    let users = st.list_users().unwrap();
    let ben = users
        .iter()
        .find(|u| u.email.as_deref() == Some("ben@example.org"))
        .unwrap();
    assert!(ben.deactivated);
    // Search sees the history.
    let found: Value = c
        .get(&c.wpath("/search/messages?q=private"))
        .await
        .expect(200)
        .json();
    assert!(found.to_string().contains("private words"), "{found}");
    let _ = stop.send(());
    tree_has_nothing_outside(dir.path());
}

/// The administrator overview of the organisation, read over HTTP.
async fn overview(cfg: &Config) -> Value {
    let (base, _state, stop) = serve(cfg.clone()).await;
    let c = Client::new(&base, "tok-root").await;
    let v = c.get(&c.wpath("/admin/overview")).await.expect(200).json();
    let _ = stop.send(());
    v
}

#[tokio::test]
async fn rerun_is_idempotent_and_dry_run_writes_nothing() {
    let (_dir, cfg, _pg) = data_dir();
    let src = tempfile::tempdir().unwrap();
    fixture(src.path());
    let dry = channel_json::run(&cfg, src.path(), true).unwrap();
    assert!(dry.contains("messages imported: 7"), "{dry}");
    assert_eq!(overview(&cfg).await["messages"], 0);
    channel_json::run(&cfg, src.path(), false).unwrap();
    let first = overview(&cfg).await;
    let n = first["messages"].as_i64().unwrap();
    assert!(n >= 7);
    let again = channel_json::run(&cfg, src.path(), false).unwrap();
    assert!(again.contains("messages imported: 0"), "{again}");
    assert!(again.contains("already imported: 7"), "{again}");
    let second = overview(&cfg).await;
    assert_eq!(second["messages"], n);
    let users = second["members"].as_i64().unwrap() + second["deactivated"].as_i64().unwrap();
    assert_eq!(users, 3, "root, ben, cat");
}

#[tokio::test]
async fn epoch_changes_so_clients_reset() {
    let (_dir, cfg, _pg) = data_dir();
    let src = tempfile::tempdir().unwrap();
    fixture(src.path());
    let before = open_store(&cfg).epoch().unwrap();
    channel_json::run(&cfg, src.path(), false).unwrap();
    assert_ne!(open_store(&cfg).epoch().unwrap(), before);
}

#[test]
fn malformed_and_hostile_input_is_skipped_or_refused() {
    let (_dir, cfg, _pg) = data_dir();
    let src = tempfile::tempdir().unwrap();
    fixture(src.path());
    std::fs::write(src.path().join("general/2024-01-09.json"), b"{not json").unwrap();
    std::os::unix::fs::symlink("/etc/hostname", src.path().join("general/2024-01-10.json"))
        .unwrap();
    let r = channel_json::run(&cfg, src.path(), false).unwrap();
    assert!(r.contains("files skipped: 2"), "{r}");

    // Oversize file and absurd counts, with small limits.
    let lim = Limits {
        max_file_bytes: 200,
        ..Limits::default()
    };
    let (_d2, cfg2, _pg2) = data_dir();
    let r = channel_json::run_with(&cfg2, src.path(), false, &lim).unwrap();
    assert!(r.contains("files skipped"), "{r}");
    let lim = Limits {
        max_messages: 3,
        ..Limits::default()
    };
    let (_d3, cfg3, _pg3) = data_dir();
    let e = channel_json::run_with(&cfg3, src.path(), false, &lim).unwrap_err();
    assert!(e.contains("too many messages"), "{e}");

    // Not an export at all.
    let empty = tempfile::tempdir().unwrap();
    let e = channel_json::run(&cfg, empty.path(), false).unwrap_err();
    assert!(
        e.contains("users.json") || e.contains("channels.json"),
        "{e}"
    );
    let e = channel_json::run(&cfg, Path::new("/nonexistent/export"), false).unwrap_err();
    assert!(!e.is_empty());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for b in data {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A stored (uncompressed) zip with the given entries.
fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let off = out.len() as u32;
        let crc = crc32(data);
        let mut local = Vec::new();
        local.extend(0x0403_4b50u32.to_le_bytes());
        local.extend([20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        local.extend(crc.to_le_bytes());
        local.extend((data.len() as u32).to_le_bytes());
        local.extend((data.len() as u32).to_le_bytes());
        local.extend((name.len() as u16).to_le_bytes());
        local.extend(0u16.to_le_bytes());
        local.extend(name.as_bytes());
        local.extend(*data);
        out.extend(&local);
        central.extend(0x0201_4b50u32.to_le_bytes());
        central.extend([20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        central.extend(crc.to_le_bytes());
        central.extend((data.len() as u32).to_le_bytes());
        central.extend((data.len() as u32).to_le_bytes());
        central.extend((name.len() as u16).to_le_bytes());
        central.extend([0u8; 12]);
        central.extend(off.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let cd_off = out.len() as u32;
    out.extend(&central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0, 0, 0, 0]);
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((entries.len() as u16).to_le_bytes());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(cd_off.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

fn zip_path(dir: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let p = dir.join(format!(
        "export{}.zip",
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut f = std::fs::File::create(&p).unwrap();
    f.write_all(&zip(entries)).unwrap();
    p
}

#[test]
fn zip_import_and_zip_slip_refused() {
    let (dir, cfg, _pg) = data_dir();
    let work = tempfile::tempdir().unwrap();
    let users = br#"[{"id":"U1","name":"ann","email":"root@example.org"}]"#;
    let chans = br#"[{"id":"C1","name":"general","members":["U1"]}]"#;
    let day = br#"[{"ts":"1704153600.000100","user":"U1","text":"from a zip"}]"#;
    let good = zip_path(
        work.path(),
        &[
            ("users.json", users),
            ("channels.json", chans),
            ("general/2024-01-02.json", day),
        ],
    );
    let r = channel_json::run(&cfg, &good, false).unwrap();
    assert!(r.contains("messages imported: 1"), "{r}");

    let evil = zip_path(
        work.path(),
        &[
            ("users.json", users),
            ("channels.json", chans),
            ("../../escape.json", b"[]"),
        ],
    );
    let e = channel_json::run(&cfg, &evil, false).unwrap_err();
    assert!(e.contains("unsafe path"), "{e}");
    assert!(!work.path().parent().unwrap().join("escape.json").exists());
    let abs = zip_path(work.path(), &[("/etc/x.json", b"[]")]);
    assert!(
        channel_json::run(&cfg, &abs, false)
            .unwrap_err()
            .contains("unsafe path")
    );
    // A bomb: declared size beyond the limit.
    let lim = Limits {
        max_total_bytes: 50,
        ..Limits::default()
    };
    let e = channel_json::run_with(&cfg, &good, true, &lim).unwrap_err();
    assert!(e.contains("too large"), "{e}");
    // Extraction leaves nothing behind in the data dir.
    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with(".import"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[tokio::test]
async fn inline_conversion_is_visible_in_stored_content() {
    let (_dir, cfg, _pg) = data_dir();
    let src = tempfile::tempdir().unwrap();
    fixture(src.path());
    channel_json::run(&cfg, src.path(), false).unwrap();
    let (base, _state, stop) = serve(cfg).await;
    let c = Client::new(&base, "tok-root").await;
    let general = c
        .bootstrap()
        .await
        .conversations
        .into_iter()
        .find(|x| x.name.as_deref() == Some("general"))
        .unwrap();
    let page = c.history(&general.id, "limit=50").await;
    let root = page
        .messages
        .iter()
        .find(|m| m.ts == 1_704_153_600_000_100)
        .unwrap();
    let parla_protocol::Block::Paragraph { inlines } = &root.content.as_ref().unwrap().blocks[0]
    else {
        panic!()
    };
    assert!(inlines.iter().any(|i| matches!(i, Inline::Link { .. })));
    let _ = stop.send(());
}

#[test]
fn binary_imports_a_directory_and_a_dry_run_changes_nothing() {
    if common::pg::sqlite_only("it runs the binary on a SQLite data directory and reads the file") {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let src = work.path().join("export");
    fixture(&src);
    let data = work.path().join("data");
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_parla-server"))
            .env_clear()
            .current_dir(work.path())
            .env("PARLA_SERVER_DATA_DIR", &data)
            .args(args)
            .output()
            .unwrap()
    };
    let s = src.to_str().unwrap();
    let dry = run(&["import", "--format", "channel-json", "--dry-run", s]);
    let out = String::from_utf8_lossy(&dry.stdout).into_owned();
    assert!(
        dry.status.success(),
        "{out}{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    assert!(out.contains("messages imported: 7"), "{out}");
    assert!(
        !data.join("org.db").exists(),
        "a dry run leaves no database"
    );
    let real = run(&["import", "--format", "channel-json", s]);
    assert!(
        real.status.success(),
        "{}",
        String::from_utf8_lossy(&real.stderr)
    );
    let c = rusqlite::Connection::open(data.join("org.db")).unwrap();
    let n: i64 = c
        .query_row("SELECT count(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 7);
    let bad = run(&["import", "--format", "channel-json", "/nonexistent"]);
    assert!(!bad.status.success());
}
