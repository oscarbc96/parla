//! The portable archive and the imports. Export and import run through the
//! real binary; the result is compared over HTTP. Hostile archives are refused,
//! imported content obeys the limits of the API, workspace exports by admins
//! and their schedules, and the channel-json import.

use crate::common;

use common::DAY;
use common::accounts::{GUEST_PW, new_ws};
use common::auth::{Browser, sign_in, start, start_clocked};
use common::auto::make_bot;
use common::blocks::para;
use common::convs_people::{SEC, T0, clock};
use common::http::{Client, Opts, TestServer};
use common::waits::{until_some_within_a_minute, wait_export};
use parla_protocol::ErrorCode;
use parla_server::archive::import::{ImportOptions, Report, import};
use parla_server::store::sql;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn parla(data: &Path, args: &[&str]) -> Run {
    let o = Command::new(env!("CARGO_BIN_EXE_parla-server"))
        .env_clear()
        .current_dir(data.parent().unwrap())
        .env("PARLA_SERVER_DATA_DIR", data)
        .env("PARLA_SERVER_PUBLIC_URL", "http://127.0.0.1:1")
        .args(args)
        .output()
        .expect("run parla-server");
    Run {
        code: o.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
    }
}

/// A source server with a little of everything.
async fn populated() -> (TestServer, String, Vec<(String, u64)>) {
    let srv = TestServer::start().await;
    let alice = srv.client("alice").await;
    let bob = srv.client("bob").await;
    let ch = alice.create_channel("ideas", "channel", &[]).await;
    bob.post_json(
        &bob.wpath(&format!("/conversations/{}/join", ch.id)),
        &json!({}),
    )
    .await
    .expect(200);
    let mut posted = vec![];
    let m1 = alice.post(&ch.id, "first *idea*").await;
    posted.push((m1.text.clone(), m1.ts));
    let m2 = bob.post(&ch.id, "second idea").await;
    posted.push((m2.text.clone(), m2.ts));
    let r = bob.reply(&ch.id, m1.ts, "a reply").await;
    posted.push((r.text.clone(), r.ts));
    alice.react(&ch.id, m2.ts, ":+1:").await.expect(204);
    alice.pin(&ch.id, m1.ts).await.expect(204);
    let f = alice
        .upload("notes.txt", "text/plain", b"hello archive".to_vec())
        .await;
    let m3 = alice
        .post_resp(&ch.id, &json!({ "text": "with a file", "files": [f.id] }))
        .await
        .expect(201)
        .json();
    posted.push(("with a file".into(), m3["ts"].as_u64().unwrap()));
    (srv, ch.id, posted)
}

async fn dest(path: &Path) -> TestServer {
    let p: PathBuf = path.to_owned();
    TestServer::start_with(Opts {
        tweak: Box::new(move |c| c.data_dir = p),
        ..Opts::default()
    })
    .await
}

fn history_view(v: &Value) -> Vec<(u64, String, String)> {
    v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["ts"].as_u64().unwrap(),
                m["author"].as_str().unwrap_or_default().to_owned(),
                m["text"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

fn activate_all(data: &Path) {
    let c = rusqlite::Connection::open(data.join("org.db")).unwrap();
    c.execute("UPDATE users SET deactivated = 0", []).unwrap();
}

#[tokio::test]
async fn export_then_import_round_trips_over_http() {
    if common::pg::sqlite_only(
        "it reads the SQLite file or runs the command line on the data directory",
    ) {
        return;
    }
    let (src, conv, posted) = populated().await;
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("a.tar");
    let r = parla(src.dir.path(), &["export", archive.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(archive.metadata().unwrap().len() > 1000);

    let dst_dir = work.path().join("dst");
    std::fs::create_dir_all(&dst_dir).unwrap();
    let r = parla(&dst_dir, &["import", archive.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);

    activate_all(&dst_dir);
    let dst = dest(&dst_dir).await;
    let a_src = src.client("alice").await;
    let a_dst = dst.client("alice").await;
    let h_src = a_src
        .get(&a_src.wpath(&format!("/conversations/{conv}/messages?limit=50")))
        .await
        .expect(200)
        .json();
    let h_dst = a_dst
        .get(&a_dst.wpath(&format!("/conversations/{conv}/messages?limit=50")))
        .await
        .expect(200)
        .json();
    assert_eq!(history_view(&h_src), history_view(&h_dst));
    // Thread, reaction, pin and file survive.
    let root = posted[0].1;
    let t = a_dst.thread(&conv, root).await;
    assert_eq!(t.messages.len(), 2, "root and reply");
    let m2 = a_dst.message(&conv, posted[1].1).await;
    assert_eq!(m2.reactions.len(), 1);
    a_dst.pins(&conv, "").await.expect(200);
    let with_file = h_dst["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["text"] == "with a file")
        .unwrap()
        .clone();
    let fid = with_file["files"][0]["id"].as_str().unwrap().to_owned();
    let content = a_dst.content_resp(&fid, "", &[]).await;
    content.expect(200);
    assert_eq!(content.body, b"hello archive");
}

#[tokio::test]
async fn reimport_is_idempotent_and_dry_run_writes_nothing() {
    if common::pg::sqlite_only("it drives the command line on the SQLite data directory") {
        return;
    }
    let (src, conv, _) = populated().await;
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("dir-archive");
    let r = parla(src.dir.path(), &["export", archive.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        archive.join("manifest.json").is_file(),
        "a directory archive"
    );
    let m: Value =
        serde_json::from_slice(&std::fs::read(archive.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(m["format"], "parla-archive");
    assert_eq!(m["version"], 1);
    assert!(m["counts"]["messages"].as_u64().unwrap() >= 4);

    let dst_dir = work.path().join("dst");
    std::fs::create_dir_all(&dst_dir).unwrap();
    let r = parla(
        &dst_dir,
        &["import", "--dry-run", archive.to_str().unwrap()],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("dry run"), "{}", r.out);
    assert!(!dst_dir.join("org.db").exists() || count_messages(&dst_dir) == 0);

    for _ in 0..2 {
        let r = parla(&dst_dir, &["import", archive.to_str().unwrap()]);
        assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    }
    let n = count_messages(&dst_dir);
    let r = parla(&dst_dir, &["import", archive.to_str().unwrap()]);
    assert_eq!(r.code, 0);
    assert_eq!(count_messages(&dst_dir), n, "no duplicates");
    assert!(n >= 4);
    activate_all(&dst_dir);
    let dst = dest(&dst_dir).await;
    let a = dst.client("alice").await;
    let h = a
        .get(&a.wpath(&format!("/conversations/{conv}/messages?limit=50")))
        .await
        .expect(200)
        .json();
    let a_src = src.client("alice").await;
    let h_src = a_src
        .get(&a_src.wpath(&format!("/conversations/{conv}/messages?limit=50")))
        .await
        .expect(200)
        .json();
    assert_eq!(history_view(&h), history_view(&h_src));

    // The archive holds no credentials.
    let users = std::fs::read_to_string(archive.join("users.jsonl")).unwrap();
    for bad in ["password", "credential", "token", "totp"] {
        assert!(!users.contains(bad), "{bad} leaked");
    }
}

fn count_messages(data: &Path) -> i64 {
    let c = rusqlite::Connection::open(data.join("org.db")).unwrap();
    c.query_row("SELECT count(*) FROM messages", [], |r| r.get(0))
        .unwrap_or(0)
}

// ---- hostile archives ----

fn tar_header(name: &str, size: u64, kind: u8, link: &str) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..107].copy_from_slice(b"0000644");
    h[108..115].copy_from_slice(b"0000000");
    h[116..123].copy_from_slice(b"0000000");
    if size < 8u64.pow(11) {
        h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    } else {
        h[124] = 0x80;
        h[128..136].copy_from_slice(&size.to_be_bytes());
    }
    h[136..147].copy_from_slice(b"00000000000");
    h[156] = kind;
    h[157..157 + link.len()].copy_from_slice(link.as_bytes());
    h[257..262].copy_from_slice(b"ustar");
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
    h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    h[155] = b' ';
    h
}

fn tar_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = vec![];
    for (name, data) in entries {
        out.extend_from_slice(&tar_header(name, data.len() as u64, b'0', ""));
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }
    out.extend_from_slice(&[0u8; 1024]);
    out
}

fn refused(name: &str, bytes: Vec<u8>, needle: &str) {
    let work = tempfile::tempdir().unwrap();
    let arch = work.path().join(format!("{name}.tar"));
    std::fs::write(&arch, bytes).unwrap();
    let dst = work.path().join("dst");
    std::fs::create_dir_all(&dst).unwrap();
    let r = parla(&dst, &["import", arch.to_str().unwrap()]);
    assert_ne!(r.code, 0, "{name} must fail: {}", r.out);
    assert!(
        r.err.to_lowercase().contains(needle),
        "{name}: wanted `{needle}` in `{}`",
        r.err
    );
    // Nothing escaped the data directory, nothing was imported.
    assert!(!work.path().join("evil").exists());
    assert!(!work.path().join("evil.txt").exists());
    if dst.join("org.db").exists() {
        assert_eq!(count_messages(&dst), 0);
    }
}

fn good_manifest(extra: Value) -> Vec<u8> {
    let mut m = json!({ "format": "parla-archive", "version": 1, "counts": {}, "files": {} });
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    serde_json::to_vec(&m).unwrap()
}

#[test]
fn hostile_archives_are_refused() {
    let ok = good_manifest(json!({}));
    refused(
        "traversal",
        tar_with(&[("../evil.txt", b"x"), ("manifest.json", &ok)]),
        "path",
    );
    refused("absolute", tar_with(&[("/tmp/evil.txt", b"x")]), "path");
    refused(
        "nested-dots",
        tar_with(&[("a/../../evil.txt", b"x")]),
        "path",
    );

    let mut sym = vec![];
    sym.extend_from_slice(&tar_header("link", 0, b'2', "../evil"));
    sym.extend_from_slice(&[0u8; 1024]);
    refused("symlink", sym, "link");

    // A header that claims a terabyte, with no data behind it.
    let mut bomb = vec![];
    bomb.extend_from_slice(&tar_header("blobs/big", 1 << 40, b'0', ""));
    bomb.extend_from_slice(&[0u8; 1024]);
    refused("bomb", bomb, "size");

    refused(
        "not-an-archive",
        b"this is not a tar file at all".to_vec(),
        "archive",
    );
    refused("no-manifest", tar_with(&[("users.jsonl", b"")]), "manifest");
    refused(
        "future-version",
        tar_with(&[("manifest.json", &good_manifest(json!({ "version": 99 })))]),
        "version",
    );
    refused(
        "absurd-count",
        tar_with(&[(
            "manifest.json",
            &good_manifest(json!({ "counts": { "messages": 9_000_000_000_000u64 } })),
        )]),
        "count",
    );
    let hash = "0".repeat(64);
    refused(
        "hash-mismatch",
        tar_with(&[
            (
                "manifest.json",
                &good_manifest(json!({ "files": { "users.jsonl": hash } })),
            ),
            ("users.jsonl", b"{}\n"),
        ]),
        "hash",
    );
    refused(
        "bad-json",
        tar_with(&[
            ("manifest.json", &good_manifest(json!({}))),
            ("workspaces.jsonl", b"{not json\n"),
        ]),
        "json",
    );
}

// ---- HTTP surface ----

async fn wait_done(c: &Client, path: &str) -> Value {
    for _ in 0..200 {
        let v = c.get(path).await.expect(200).json();
        match v["state"].as_str() {
            Some("done") => return v,
            Some("failed") => panic!("export failed: {v}"),
            _ => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    panic!("export did not finish");
}

#[tokio::test]
async fn admin_export_job_with_single_use_link() {
    let (src, _conv, _) = populated().await;
    let alice = src.client("alice").await;
    let bob = src.client("bob").await;
    bob.post_json("/v1/admin/exports", &json!({}))
        .await
        .expect(403);
    let started = alice
        .post_json("/v1/admin/exports", &json!({ "no_files": true }))
        .await;
    started.expect(202);
    let id = started.json()["id"].as_str().unwrap().to_owned();
    let listed = alice.get("/v1/admin/exports").await.expect(200).json();
    assert_eq!(listed["exports"][0]["id"], id);
    let done = wait_done(&alice, &format!("/v1/admin/exports/{id}")).await;
    assert!(done["size"].as_u64().unwrap() > 0);
    let link = alice
        .post_json(&format!("/v1/admin/exports/{id}/link"), &json!({}))
        .await
        .expect(200)
        .json();
    let url = link["url"].as_str().unwrap().to_owned();
    assert!(link["expires_at"].as_u64().is_some());
    let anon = src.stranger();
    let first = anon.get(&url.replace(&src.base, "")).await;
    first.expect(200);
    assert!(first.body.len() > 1000);
    assert_eq!(&first.body[257..262], b"ustar");
    anon.get(&url.replace(&src.base, "")).await.expect(404);
}

#[tokio::test]
async fn member_export_has_own_data_only_and_is_rate_limited() {
    let (src, conv, _) = populated().await;
    let bob = src.client("bob").await;
    let started = bob.post_json("/v1/me/export", &json!({})).await;
    started.expect(202);
    let id = started.json()["id"].as_str().unwrap().to_owned();
    wait_done(&bob, &format!("/v1/me/exports/{id}")).await;
    let link = bob
        .post_json(&format!("/v1/me/exports/{id}/link"), &json!({}))
        .await
        .expect(200)
        .json();
    let dl = src
        .stranger()
        .get(&link["url"].as_str().unwrap().replace(&src.base, ""))
        .await;
    dl.expect(200);
    let body = dl.body.clone();
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("second idea"), "own message present");
    assert!(
        !text.contains("first *idea*") && !text.contains("with a file"),
        "others absent"
    );
    let _ = conv;
    bob.post_json("/v1/me/export", &json!({}))
        .await
        .expect_error(429, parla_protocol::ErrorCode::RateLimited);
}

#[tokio::test]
async fn import_applies_settings_and_rebuilds_mentions_forwards_and_webhook_authors() {
    if common::pg::sqlite_only("it drives the command line on the SQLite data directory") {
        return;
    }
    let src = TestServer::start().await;
    let alice = src.client("alice").await;
    let bob = src.client("bob").await;
    let ch = alice.create_channel("ideas", "channel", &[]).await;
    let other = alice.create_channel("elsewhere", "channel", &[]).await;
    bob.post_json(
        &bob.wpath(&format!("/conversations/{}/join", ch.id)),
        &json!({}),
    )
    .await
    .expect(200);
    alice
        .patch_json(
            "/v1/admin/org",
            &json!({ "allow_admin_tokens": true, "default_language": "ca" }),
        )
        .await
        .expect(200);
    // A mention of bob, a forward and a webhook message.
    alice
        .post_resp(
            &ch.id,
            &json!({ "content": { "blocks": [{ "type": "paragraph", "inlines": [
                { "type": "text", "text": "ping " }, { "type": "user", "id": bob.user_id }] }] } }),
        )
        .await
        .expect(201);
    let original = alice.post(&other.id, "the original").await;
    alice
        .post_resp(
            &ch.id,
            &json!({ "text": "fyi", "forwarded": { "conversation": other.id, "ts": original.ts } }),
        )
        .await
        .expect(201);
    let hook = alice
        .post_json(
            &alice.wpath("/webhooks"),
            &json!({ "conversation": ch.id, "name": "CI" }),
        )
        .await;
    hook.expect(201);
    let url = hook.json()["url"].as_str().unwrap().to_owned();
    alice
        .without_token()
        .post_json(
            url.strip_prefix(&alice.base).unwrap(),
            &json!({ "text": "build green" }),
        )
        .await
        .expect(201);
    assert_eq!(bob.conversation_by_id(&ch.id).await.mentions, 1);

    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("a.tar");
    let r = parla(src.dir.path(), &["export", archive.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}", r.err);
    let dst_dir = work.path().join("dst");
    std::fs::create_dir_all(&dst_dir).unwrap();
    let r = parla(&dst_dir, &["import", archive.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);

    // The organisation was fresh: its setting came along.
    let flag = |dir: &Path| -> Option<bool> {
        let c = rusqlite::Connection::open(dir.join("org.db")).unwrap();
        c.query_row(
            "SELECT json_extract(settings_json, '$.allow_admin_tokens') FROM org",
            [],
            |r| r.get::<_, Option<bool>>(0),
        )
        .unwrap()
    };
    assert_eq!(flag(&dst_dir), Some(true));
    {
        let c = rusqlite::Connection::open(dst_dir.join("org.db")).unwrap();
        let l: Option<String> = c
            .query_row(
                "SELECT json_extract(settings_json, '$.default_language') FROM org",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(l.as_deref(), Some("ca"), "the default language came along");
    }
    activate_all(&dst_dir);
    let dst = dest(&dst_dir).await;
    let a = dst.client("alice").await;
    let b = dst.client("bob").await;
    // Mentions and the unread counter are rebuilt.
    assert_eq!(b.conversation_by_id(&ch.id).await.mentions, 1);
    assert_eq!(a.conversation_by_id(&ch.id).await.mentions, 0);
    let h = a
        .get(&a.wpath(&format!("/conversations/{}/messages?limit=50", ch.id)))
        .await
        .expect(200)
        .json();
    let msgs = h["messages"].as_array().unwrap();
    let fwd = msgs.iter().find(|m| m["text"] == "fyi").unwrap();
    assert_eq!(fwd["forwarded"]["state"], "ok", "{fwd}");
    assert_eq!(fwd["forwarded"]["message"]["text"], "the original");
    let hooked = msgs.iter().find(|m| m["text"] == "build green").unwrap();
    assert_eq!(hooked["webhook"]["name"], "CI", "{hooked}");
    drop((a, b, dst));

    // An existing organisation keeps its own settings.
    {
        let c = rusqlite::Connection::open(dst_dir.join("org.db")).unwrap();
        c.execute(
            "UPDATE org SET settings_json = json_set(settings_json, '$.allow_admin_tokens', json('false'))",
            [],
        )
        .unwrap();
    }
    let r = parla(&dst_dir, &["import", archive.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(flag(&dst_dir), Some(false));
}

#[tokio::test]
async fn a_finished_export_is_announced_by_mail_with_a_single_use_link() {
    let (src, _conv, _) = populated().await;
    let mailer = std::sync::Arc::new(parla_server::auth::CapturingMailer::default());
    src.state.auth.set_mailer(mailer.clone());
    let alice = src.client("alice").await;
    let started = alice
        .post_json("/v1/admin/exports", &json!({ "no_files": true }))
        .await;
    started.expect(202);
    let id = started.json()["id"].as_str().unwrap().to_owned();
    wait_done(&alice, &format!("/v1/admin/exports/{id}")).await;
    let mails = mailer.sent();
    assert_eq!(mails.len(), 1, "{mails:?}");
    assert_eq!(mails[0].subject, "Your Parla export is ready");
    let url = mails[0]
        .body
        .split_whitespace()
        .find(|w| w.contains("/v1/exports/download/"))
        .expect("a download link")
        .to_owned();
    let path = url
        .split_once("/v1/")
        .map(|(_, p)| format!("/v1/{p}"))
        .unwrap();
    let anon = src.stranger();
    anon.get(&path).await.expect(200);
    anon.get(&path).await.expect(404);
}

/// What the source server holds, as JSON read over HTTP, for a later
/// comparison with the destination.
struct Facts {
    ch: String,
    two: String,
    group: String,
    guest: String,
    doc: String,
    list: String,
    row: String,
    bot: String,
    bob: String,
}

/// Accepts the invite behind `url` as a new account and signs it in.
async fn accept(srv: &TestServer, url: &str, handle: &str) -> Client {
    let path = url.strip_prefix(&srv.base).unwrap().to_owned();
    let mut b = Browser::new(srv);
    let p = b.get(&path).await;
    let email = format!("{handle}@example.com");
    let form = [
        ("csrf", p.csrf()),
        ("handle", handle.to_owned()),
        ("display_name", "Invited Person".to_owned()),
        ("email", email),
        ("password", GUEST_PW.to_owned()),
    ];
    let form: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let p = b.post(&path, &form).await;
    assert_eq!(p.status, 200, "{}", p.body);
    sign_in(srv, handle, GUEST_PW).await.client(srv).await
}

async fn populate(srv: &TestServer) -> Facts {
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let ch = a
        .create_channel("ideas", "channel", &[&b.user_id, &c.user_id])
        .await;
    let two = a.create_channel("second", "channel", &[&c.user_id]).await;
    // Conversation manager role, posting rule with an allow list, replies flag.
    a.wpatch(
        &format!("/conversations/{}/members/{}", ch.id, b.user_id),
        &json!({ "role": "manager" }),
    )
    .await
    .expect(200);
    let g = a
        .wpost(
            "/user-groups",
            &json!({
                "handle": "writers", "name": "Writers", "description": "Those who write",
                "member_ids": [c.user_id], "default_conversation_ids": [two.id]
            }),
        )
        .await
        .expect(201)
        .json();
    let gid = g["id"].as_str().unwrap().to_owned();
    a.wpatch(&format!("/user-groups/{gid}"), &json!({ "disabled": true }))
        .await
        .expect(200);
    a.patch_conv(
        &ch.id,
        &json!({ "posting": "list", "posting_users": [c.user_id], "posting_groups": [gid], "thread_replies": true }),
    )
    .await
    .expect(200);
    // Typed profile fields and values, suggested statuses, retention.
    a.patch_settings(&json!({
        "profile_fields": [
            { "id": "tier", "label": "Tier", "type": "choice", "options": ["gold", "silver"], "order": 0 },
            { "id": "start", "label": "Start date", "type": "date", "hint": "When you joined", "order": 1 }
        ],
        "suggested_statuses": [{ "emoji": ":coffee:", "text": "Break", "expires_in_minutes": 30 }],
        "retention_days": 100, "retention_public_days": 15, "retention_private_days": 60,
        "retention_direct_days": 10, "retention_files_days": 20,
    }))
    .await
    .expect(200);
    b.patch_json(
        "/v1/me/profile",
        &json!({ "workspace": b.ws, "fields": { "tier": "gold", "start": "2024-02-03" } }),
    )
    .await
    .expect(200);
    // VIP list.
    b.put_json("/v1/me/dnd", &json!({ "vips": [a.user_id] }))
        .await
        .expect(200);
    // A guest bound to one conversation.
    let solo = a.create_channel("solo", "channel", &[]).await;
    let inv = a
        .post_json(
            &a.wpath("/admin/invites"),
            &json!({ "role": "guest", "guest_kind": "single", "conversations": [solo.id] }),
        )
        .await
        .expect(201)
        .json();
    let dave = accept(srv, inv["url"].as_str().unwrap(), "dave").await;
    // A list with a row comment.
    let l = a
        .wpost(
            "/lists",
            &json!({ "title": "Sprint", "columns": [{ "name": "Task", "type": "text" }] }),
        )
        .await
        .expect(201)
        .json();
    let list = l["id"].as_str().unwrap().to_owned();
    let col = l["columns"][0]["id"].as_str().unwrap().to_owned();
    let row = a
        .wpost(
            &format!("/lists/{list}/rows"),
            &json!({ "cells": { col: "write docs" } }),
        )
        .await
        .expect(201)
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    a.wpost(
        &format!("/lists/{list}/rows/{row}/comments"),
        &json!({ "text": "looks big" }),
    )
    .await
    .expect(201);
    // A document with block ids and revisions.
    let doc = a
        .wpost(
            "/documents",
            &json!({ "title": "Plan", "content": { "blocks": [para("one"), para("two")] } }),
        )
        .await
        .expect(201)
        .json();
    let did = doc["id"].as_str().unwrap().to_owned();
    let meta = a
        .wget(&format!("/documents/{did}"))
        .await
        .expect(200)
        .json();
    let first = meta["block_meta"][0]["id"].as_str().unwrap().to_owned();
    let base = meta["block_meta"][0]["revision"].clone();
    a.wpost(
        &format!("/documents/{did}/ops"),
        &json!({
            "op_id": "op1",
            "ops": [
                { "op": "update", "id": first, "base": base, "block": para("ONE") },
                { "op": "insert", "id": "newblock", "after": first, "block": para("between") }
            ]
        }),
    )
    .await
    .expect(200);
    // An app's link domain, approved because an admin registered it.
    let bot = make_bot(&a, "unfurler").await;
    a.wput(
        &format!("/bots/{bot}/link-domains"),
        &json!({ "domains": ["docs.example.com"] }),
    )
    .await
    .expect(200);
    Facts {
        ch: ch.id,
        two: two.id,
        group: gid,
        guest: dave.user_id.clone(),
        doc: did,
        list,
        row,
        bot,
        bob: b.user_id,
    }
}

async fn view(c: &Client, f: &Facts) -> Value {
    // A missing record is a difference to report, not a panic.
    let get = |p: String| async move {
        let r = c.wget(&p).await;
        if r.status == 200 {
            r.json()
        } else {
            json!({ "status": r.status })
        }
    };
    let conv = get(format!("/conversations/{}", f.ch)).await;
    let settings = c.settings().await;
    let keys = [
        "profile_fields",
        "suggested_statuses",
        "retention_days",
        "retention_public_days",
        "retention_private_days",
        "retention_direct_days",
        "retention_files_days",
    ];
    let mut st = json!({});
    for k in keys {
        st[k] = settings[k].clone();
    }
    let mut revs = get(format!("/documents/{}/revisions?limit=50", f.doc)).await;
    if let Some(a) = revs["items"].as_array_mut() {
        a.iter_mut().for_each(|r| r["created"] = json!(0));
    }
    let profile = get(format!("/members/{}/profile", f.bob)).await;
    let members = get("/admin/members?limit=100".to_owned()).await;
    let guest = members["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == f.guest.as_str())
        .cloned();
    json!({
        "managers": conv["manager_ids"], "posting": conv["posting"],
        "group": get("/user-groups".to_owned()).await,
        "settings": st,
        "bob_fields": profile["fields"],
        "guest": guest.map(|g| json!({ "role": g["role"], "kind": g["guest_kind"] })),
        "list": get(format!("/lists/{}", f.list)).await,
        "rows": get(format!("/lists/{}/rows", f.list)).await,
        "row_comments": get(format!("/lists/{}/rows/{}/comments", f.list, f.row)).await,
        "doc": get(format!("/documents/{}", f.doc)).await,
        "revisions": revs,
        "domains": get("/link-domains".to_owned()).await,
    })
}

#[tokio::test]
async fn archive_round_trip_keeps_the_newer_fields() {
    if common::pg::sqlite_only("it runs the command line on the SQLite data directory") {
        return;
    }
    let src = TestServer::start().await;
    let f = populate(&src).await;
    let a_src = src.client("alice").await;
    let before = view(&a_src, &f).await;
    // The guest cannot be added to a second conversation.
    a_src
        .post_json(
            &a_src.wpath(&format!("/conversations/{}/members", f.two)),
            &json!({ "user_ids": [f.guest] }),
        )
        .await
        .expect(403);
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("a.tar");
    let r = parla(src.dir.path(), &["export", archive.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}", r.err);
    let dst_dir = work.path().join("dst");
    std::fs::create_dir_all(&dst_dir).unwrap();
    let r = parla(
        &dst_dir,
        &[
            "import",
            "--keep-roles",
            "--approve-link-domains",
            archive.to_str().unwrap(),
        ],
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    activate_all(&dst_dir);
    let dst = dest(&dst_dir).await;
    let a_dst = dst.client("alice").await;
    let after = view(&a_dst, &f).await;
    let changed: Vec<&String> = before
        .as_object()
        .unwrap()
        .keys()
        .filter(|k| before[k.as_str()] != after[k.as_str()])
        .collect();
    assert!(changed.is_empty(), "lost in the round trip: {changed:?}");
    a_dst
        .post_json(
            &a_dst.wpath(&format!("/conversations/{}/members", f.two)),
            &json!({ "user_ids": [f.guest] }),
        )
        .await
        .expect(403);
    // The VIP list of a member.
    let b_dst = dst.client("bob").await;
    let dnd = b_dst.get("/v1/me/dnd").await.expect(200).json();
    assert_eq!(dnd["vips"].as_array().unwrap().len(), 1, "{dnd}");
    let _ = (&f.group, &f.bot);
    // An archive of the old shape (without the new files) still imports.
    let old = work.path().join("old");
    let r = parla(src.dir.path(), &["export", old.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}", r.err);
    for n in [
        "documents",
        "document_revisions",
        "lists",
        "list_rows",
        "list_row_comments",
        "link_domains",
    ] {
        std::fs::remove_file(old.join(format!("{n}.jsonl"))).unwrap();
    }
    let mut m: Value =
        serde_json::from_slice(&std::fs::read(old.join("manifest.json")).unwrap()).unwrap();
    for n in [
        "documents",
        "document_revisions",
        "lists",
        "list_rows",
        "list_row_comments",
        "link_domains",
    ] {
        m["counts"].as_object_mut().unwrap().remove(n);
        m["files"]
            .as_object_mut()
            .unwrap()
            .remove(&format!("{n}.jsonl"));
    }
    std::fs::write(old.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    let dst2 = work.path().join("dst2");
    std::fs::create_dir_all(&dst2).unwrap();
    let r = parla(&dst2, &["import", old.to_str().unwrap()]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
}

async fn schedule(c: &Client) -> Value {
    c.get(&c.wpath("/export-schedules"))
        .await
        .expect(200)
        .json()
}

#[tokio::test]
async fn an_admin_patches_an_export_schedule_and_its_job_moves() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let wp = a.wpath("/export-schedules");
    let made = a
        .post_json(&wp, &json!({ "frequency": "daily", "keep": 3 }))
        .await
        .expect(201)
        .json();
    let id = made["id"].as_str().unwrap().to_owned();
    assert_eq!(made["next_run"], json!(T0 + DAY * SEC));
    let key = format!("export_schedule:{id}");
    let store = srv.storage();
    let st = sql(&*store);
    assert_eq!(st.job_due_of(&key).unwrap(), Some(T0 + DAY * SEC));

    // Someone who may not manage the schedule is refused.
    b.patch_json(&format!("{wp}/{id}"), &json!({ "keep": 5 }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // The same validation as create.
    a.patch_json(&format!("{wp}/{id}"), &json!({ "frequency": "hourly" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.patch_json(&format!("{wp}/{id}"), &json!({ "keep": 0 }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);

    // A new keep leaves the recurrence and its next run alone.
    let r = a
        .patch_json(&format!("{wp}/{id}"), &json!({ "keep": 5 }))
        .await;
    r.expect(200);
    let v = r.json();
    assert_eq!(v["keep"], 5);
    assert_eq!(v["frequency"], "daily");
    assert_eq!(v["next_run"], json!(T0 + DAY * SEC));
    assert_eq!(st.job_due_of(&key).unwrap(), Some(T0 + DAY * SEC));

    // A new recurrence re-arms the job from now.
    let r = a
        .patch_json(
            &format!("{wp}/{id}"),
            &json!({ "frequency": "weekly", "no_files": true }),
        )
        .await;
    r.expect(200);
    let v = r.json();
    assert_eq!(v["frequency"], "weekly");
    assert_eq!(v["no_files"], true);
    assert_eq!(v["keep"], 5, "the fields the patch leaves alone stay");
    assert_eq!(v["next_run"], json!(T0 + 7 * DAY * SEC));
    assert_eq!(st.job_due_of(&key).unwrap(), Some(T0 + 7 * DAY * SEC));
    let listed = schedule(&a).await;
    assert_eq!(
        listed["schedules"][0]["next_run"],
        json!(T0 + 7 * DAY * SEC)
    );

    // A schedule of another workspace (or none) is not found.
    a.patch_json(
        "/v1/workspaces/ws_missing/export-schedules/xs_missing",
        &json!({ "keep": 2 }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn workspace_admins_export_public_data_only() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    // Carol administers the workspace but is no organisation owner.
    srv.storage()
        .add_workspace_member(&c.ws, &c.user_id, "admin")
        .unwrap();
    let open = a
        .create_channel("town-square", "channel", &[&b.user_id])
        .await;
    let secret = a.create_channel("war-room", "private", &[&b.user_id]).await;
    a.post(&open.id, "public words zebra").await;
    a.post(&secret.id, "private words walrus").await;
    let dm = a.direct(&[&b.user_id]).await.expect(200).json();
    a.post(dm["id"].as_str().unwrap(), "direct words narwhal")
        .await;
    // Private data the public export must keep out: a member's preferences
    // and VIP list, profile fields that are not the workspace's, the private
    // channel a guest is bound to and a user group lists, a private file and
    // a private document.
    b.patch_json(
        "/v1/me/preferences",
        &json!({"x_marker": "prefs-walrus-pref"}),
    )
    .await
    .expect(200);
    b.put_json("/v1/me/dnd", &json!({"vips": [c.user_id]}))
        .await
        .expect(200);
    a.patch_settings(&json!({"profile_fields": [
        {"id": "team", "label": "Team"}, {"id": "oldfield", "label": "Old"}]}))
        .await
        .expect(200);
    let new_ws = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Labs"}))
        .await
        .expect(201)
        .json();
    let labs_id = new_ws["id"].as_str().unwrap().to_owned();
    srv.storage()
        .add_workspace_member(&labs_id, &b.user_id, "member")
        .unwrap();
    a.on(&labs_id)
        .patch_settings(&json!({"profile_fields": [{"id": "badge", "label": "Badge"}]}))
        .await
        .expect(200);
    b.patch_json(
        "/v1/me/profile",
        &json!({"workspace": b.ws, "fields": {"team": "town-team", "oldfield": "removed-walrus-old"}}),
    )
    .await
    .expect(200);
    b.patch_json(
        "/v1/me/profile",
        &json!({"workspace": labs_id, "fields": {"badge": "labs-walrus-badge"}}),
    )
    .await
    .expect(200);
    a.patch_settings(&json!({"profile_fields": [{"id": "team", "label": "Team"}]}))
        .await
        .expect(200);
    {
        let inv = a
            .post_json(
                &a.wpath("/admin/invites"),
                &json!({"role": "guest", "guest_kind": "single", "conversations": [secret.id]}),
            )
            .await
            .expect(201)
            .json();
        let path = inv["url"]
            .as_str()
            .unwrap()
            .strip_prefix(&srv.base)
            .unwrap()
            .to_owned();
        let mut br = Browser::new(&srv);
        let pg = br.get(&path).await;
        let pg = br
            .post(
                &path,
                &[
                    ("csrf", pg.csrf().as_str()),
                    ("handle", "gus"),
                    ("display_name", "Gus"),
                    ("email", "gus@example.com"),
                    ("password", "guest passphrase here"),
                ],
            )
            .await;
        assert_eq!(pg.status, 200, "{}", pg.body);
    }
    a.post_json(
        &a.wpath("/user-groups"),
        &json!({"handle": "warriors", "name": "Warriors", "member_ids": [b.user_id],
                "default_conversation_ids": [secret.id]}),
    )
    .await
    .expect(201);
    let blob = a
        .upload("walrus.txt", "text/plain", b"blob-walrus-tusk".to_vec())
        .await;
    a.post_resp(
        &secret.id,
        &json!({"text": "with file", "files": [blob.id]}),
    )
    .await
    .expect(201);
    a.wpost(
        "/documents",
        &json!({"title": "Walrus manual", "conversation": secret.id}),
    )
    .await
    .expect(201);
    // A public message forwarding a private one names no private conversation.
    let src = a.post(&secret.id, "forward source").await;
    a.post_resp(
        &open.id,
        &json!({"text": "fwd", "forwarded": {"conversation": secret.id, "ts": src.ts}}),
    )
    .await
    .expect(201);
    // Admin-scoped tokens are needed when the workspace policy asks: PATs of
    // these test users carry the scope by default.
    let wp = c.wpath("/exports");
    b.post_json(&wp, &json!({"no_files": true}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // The organisation-wide export stays with organisation owners.
    c.post_json("/v1/admin/exports", &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let started = c.post_json(&wp, &json!({})).await;
    started.expect(202);
    let id = started.json()["id"].as_str().unwrap().to_owned();
    assert_eq!(c.get(&wp).await.expect(200).json()["exports"][0]["id"], id);
    // Not visible through the other routes or to other people.
    b.get(&format!("{wp}/{id}"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.get("/v1/admin/exports")
        .await
        .expect_error(403, ErrorCode::Forbidden);
    wait_export(&c, &format!("{wp}/{id}")).await;
    let link = c
        .post_json(&format!("{wp}/{id}/link"), &json!({}))
        .await
        .expect(200)
        .json();
    let dl = srv
        .stranger()
        .get(&link["url"].as_str().unwrap().replace(&srv.base, ""))
        .await;
    dl.expect(200);
    let text = String::from_utf8_lossy(&dl.body).into_owned();
    assert!(
        text.contains("public words zebra"),
        "public message is there"
    );
    for hidden in [
        "private words walrus",
        "direct words narwhal",
        "war-room",
        "prefs-walrus-pref",
        "removed-walrus-old",
        "labs-walrus-badge",
        "blob-walrus-tusk",
        "Walrus manual",
        "forward source",
        &secret.id,
    ] {
        assert!(!text.contains(hidden), "{hidden} must not be exported");
    }
    assert!(
        !text.contains(&format!("\"vips\":[\"{}", c.user_id)),
        "the VIP list is private"
    );
    // What the workspace itself shows stays: the defined field.
    assert!(text.contains("town-team"), "the workspace's own field");
    assert!(text.contains("\"public_only\": true"));
    // The owner of the organisation may use the workspace route too, and the
    // full export still holds everything.
    let full = a
        .post_json("/v1/admin/exports", &json!({"no_files": true}))
        .await;
    full.expect(202);
    let fid = full.json()["id"].as_str().unwrap().to_owned();
    wait_export(&a, &format!("/v1/admin/exports/{fid}")).await;
    let l2 = a
        .post_json(&format!("/v1/admin/exports/{fid}/link"), &json!({}))
        .await
        .expect(200)
        .json();
    let dl2 = srv
        .stranger()
        .get(&l2["url"].as_str().unwrap().replace(&srv.base, ""))
        .await;
    let all = String::from_utf8_lossy(&dl2.body).into_owned();
    assert!(all.contains("private words walrus") && all.contains("direct words narwhal"));
    // Per-workspace daily limit.
    for _ in 0..2 {
        let s = c.post_json(&wp, &json!({"no_files": true})).await;
        s.expect(202);
        let i = s.json()["id"].as_str().unwrap().to_owned();
        wait_export(&c, &format!("{wp}/{i}")).await;
    }
    c.post_json(&wp, &json!({"no_files": true}))
        .await
        .expect_error(429, ErrorCode::RateLimited);
}

async fn schedule_rows(c: &Client) -> Vec<Value> {
    let l = c.get(&c.wpath("/exports")).await.expect(200).json();
    l["exports"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| !e["schedule"].is_null())
        .cloned()
        .collect()
}

async fn all_done(c: &Client, n: usize) -> Vec<Value> {
    until_some_within_a_minute(|| async {
        let rows = schedule_rows(c).await;
        (rows.len() == n && rows.iter().all(|r| r["state"] == "done")).then_some(rows)
    })
    .await
}

#[tokio::test]
async fn an_admin_schedules_the_workspace_export_and_it_runs_on_the_clock() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let wp = a.wpath("/export-schedules");
    b.post_json(&wp, &json!({"frequency": "daily"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.post_json(&wp, &json!({"frequency": "hourly"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.post_json(&wp, &json!({"frequency": "daily", "keep": 0}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.post_json(&wp, &json!({"frequency": "daily", "keep": 31}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let r = a
        .post_json(
            &wp,
            &json!({"frequency": "daily", "no_files": true, "keep": 2}),
        )
        .await
        .expect(201)
        .json();
    let id = r["id"].as_str().unwrap().to_owned();
    assert_eq!(r["frequency"], "daily");
    assert_eq!(r["keep"], 2);
    assert_eq!(r["no_files"], true);
    assert_eq!(r["next_run"], json!(T0 + DAY * SEC));
    // One schedule per workspace.
    a.post_json(&wp, &json!({"frequency": "weekly"}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(
        a.get(&wp).await.expect(200).json()["schedules"][0]["id"],
        id.as_str()
    );
    b.get(&wp).await.expect_error(403, ErrorCode::Forbidden);
    // Nothing runs before its time; a job is armed, not a timer.
    let store = srv.storage();
    let st = sql(&*store);
    assert_eq!(st.jobs_of_kind("export_schedule").unwrap(), 1);
    srv.advance(&clk, DAY - 1);
    assert!(schedule_rows(&a).await.is_empty());
    srv.advance(&clk, 2);
    let rows = all_done(&a, 1).await;
    assert_eq!(rows[0]["schedule"], id.as_str());
    // The next run is one period after the last one was due.
    let l = a.get(&wp).await.json();
    assert_eq!(l["schedules"][0]["next_run"], json!(T0 + 2 * DAY * SEC));
    // Retention keeps the last two results.
    srv.advance(&clk, DAY);
    all_done(&a, 2).await;
    srv.advance(&clk, DAY);
    until_some_within_a_minute(|| async {
        let rows = schedule_rows(&a).await;
        (rows.len() == 2 && rows.iter().all(|r| r["state"] == "done")).then_some(())
    })
    .await;
    let rows = schedule_rows(&a).await;
    let first_ids: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(first_ids.len(), 2);
    // Deleting the schedule stops the runs and disarms the job.
    a.delete(&format!("{wp}/{id}")).await.expect(204);
    assert_eq!(st.jobs_of_kind("export_schedule").unwrap(), 0);
    a.delete(&format!("{wp}/{id}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    srv.advance(&clk, 3 * DAY);
    assert!(
        schedule_rows(&a)
            .await
            .iter()
            .all(|r| r["schedule"].is_null() || first_ids.contains(&r["id"].as_str().unwrap()))
    );
}

#[tokio::test]
async fn weekly_and_monthly_steps_follow_the_calendar() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let wp = a.wpath("/export-schedules");
    let r = a
        .post_json(&wp, &json!({"frequency": "weekly", "no_files": true}))
        .await
        .expect(201)
        .json();
    assert_eq!(r["keep"], 7);
    assert_eq!(r["next_run"], json!(T0 + 7 * DAY * SEC));
    let id = r["id"].as_str().unwrap().to_owned();
    a.delete(&format!("{wp}/{id}")).await.expect(204);
    // T0 is 2026-11-20: a month later is 2026-12-20, 30 days on.
    let r = a
        .post_json(&wp, &json!({"frequency": "monthly", "no_files": true}))
        .await
        .expect(201)
        .json();
    assert_eq!(r["next_run"], json!(T0 + 30 * DAY * SEC));
}

#[tokio::test]
async fn a_creator_who_is_no_longer_an_admin_ends_the_schedule() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let c = srv.client("carol").await;
    a.patch_member(&c.user_id, &json!({"role": "admin"}))
        .await
        .expect(200);
    let wp = a.wpath("/export-schedules");
    c.post_json(&wp, &json!({"frequency": "daily", "no_files": true}))
        .await
        .expect(201);
    a.patch_member(&c.user_id, &json!({"role": "member"}))
        .await
        .expect(200);
    let store = srv.storage();
    let st = sql(&*store);
    srv.advance(&clk, DAY + 1);
    until_some_within_a_minute(|| async {
        (st.jobs_of_kind("export_schedule").unwrap() == 0).then_some(())
    })
    .await;
    assert_eq!(a.get(&wp).await.expect(200).json()["schedules"], json!([]));
    assert!(schedule_rows(&a).await.is_empty());
}

mod import {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use super::common::http::TestServer;
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};

    pub struct Run {
        pub code: i32,
        pub out: String,
        pub err: String,
    }

    pub fn parla(data: &Path, args: &[&str]) -> Run {
        let o = Command::new(env!("CARGO_BIN_EXE_parla-server"))
            .env_clear()
            .current_dir(data.parent().unwrap())
            .env("PARLA_SERVER_DATA_DIR", data)
            .env("PARLA_SERVER_PUBLIC_URL", "http://127.0.0.1:1")
            .args(args)
            .output()
            .expect("run parla-server");
        Run {
            code: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    pub fn db(dir: &Path) -> rusqlite::Connection {
        rusqlite::Connection::open(dir.join("org.db")).unwrap()
    }

    pub fn one(dir: &Path, q: &str) -> String {
        db(dir)
            .query_row(q, [], |r| {
                r.get::<_, rusqlite::types::Value>(0).map(|v| match v {
                    rusqlite::types::Value::Integer(i) => i.to_string(),
                    rusqlite::types::Value::Text(t) => t,
                    rusqlite::types::Value::Null => "NULL".into(),
                    other => format!("{other:?}"),
                })
            })
            .unwrap_or_else(|_| "NONE".into())
    }

    pub fn many(dir: &Path, q: &str) -> Vec<String> {
        let c = db(dir);
        let mut st = c.prepare(q).unwrap();
        st.query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    /// A stopped demo server whose data directory the CLI can import into.
    pub async fn stopped() -> (TestServer, PathBuf) {
        let mut srv = TestServer::start().await;
        let dir = srv.dir.path().to_owned();
        srv.stop().await;
        (srv, dir)
    }

    /// A directory archive; the manifest carries `source`.
    pub fn archive(source: &str, files: &[(&str, Vec<Value>)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("manifest.json"),
            json!({ "format": "parla-archive", "version": 1, "source": source }).to_string(),
        )
        .unwrap();
        for (name, lines) in files {
            let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(d.path().join(format!("{name}.jsonl")), body).unwrap();
        }
        d
    }

    pub fn run_import(dir: &Path, arc: &Path, extra: &[&str]) -> Run {
        let mut args = vec!["import", arc.to_str().unwrap()];
        args.extend_from_slice(extra);
        parla(dir, &args)
    }

    pub fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

fn user_line(id: &str, handle: &str, email: Option<&str>, bot: bool) -> Value {
    json!({ "id": id, "handle": handle, "email": email, "display_name": handle, "is_bot": bot })
}

#[tokio::test]
async fn import_makes_everyone_a_member_unless_keep_roles_and_never_raises_existing_users() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let (_srv, dir) = import::stopped().await;
    import::db(&dir)
        .execute(
            "UPDATE users SET email = 'bob@example.org' WHERE handle = 'bob'",
            [],
        )
        .unwrap();
    let mk = |ws: &str| {
        import::archive(
            "src",
            &[
                ("workspaces", vec![json!({ "id": ws, "name": ws })]),
                (
                    "users",
                    vec![
                        user_line(
                            "u_new",
                            &format!("newbie{ws}"),
                            Some(&format!("newbie{ws}@example.net")),
                            false,
                        ),
                        user_line("u_bob", "bobx", Some("bob@example.org"), false),
                    ],
                ),
                (
                    "memberships",
                    vec![
                        json!({ "workspace": ws, "user": "u_new", "role": "owner" }),
                        json!({ "workspace": ws, "user": "u_bob", "role": "admin" }),
                    ],
                ),
            ],
        )
    };
    let role = |ws: &str, handle: &str| {
        import::one(
            &dir,
            &format!(
                "SELECT m.role FROM memberships m JOIN workspaces w ON w.id = m.workspace
                 JOIN users u ON u.id = m.user WHERE w.name = '{ws}' AND u.handle = '{handle}'"
            ),
        )
    };
    let a = mk("wsa");
    let r = import::run_import(&dir, a.path(), &["--source", "one"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(
        role("wsa", "newbiewsa"),
        "member",
        "roles are not carried over"
    );
    assert_eq!(role("wsa", "bob"), "member");
    let b = mk("wsb");
    let r = import::run_import(&dir, b.path(), &["--source", "two", "--keep-roles"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(role("wsb", "newbiewsb"), "owner", "kept for a new account");
    assert_eq!(
        role("wsb", "bob"),
        "member",
        "never raised for an existing user"
    );
}

#[tokio::test]
async fn import_never_adds_people_to_existing_private_conversations() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let (_srv, dir) = import::stopped().await;
    import::db(&dir)
        .execute(
            "UPDATE users SET email = 'bob@example.org' WHERE handle = 'bob'",
            [],
        )
        .unwrap();
    let first = import::archive(
        "src",
        &[
            ("workspaces", vec![json!({ "id": "w_s", "name": "Src" })]),
            ("users", vec![user_line("u_new", "newbie", None, false)]),
            (
                "conversations",
                vec![
                    json!({ "id": "c_p", "workspace": "w_s", "kind": "private", "name": "secret" }),
                ],
            ),
            (
                "conversation_members",
                vec![json!({ "conversation": "c_p", "user": "u_new" })],
            ),
        ],
    );
    let r = import::run_import(&dir, first.path(), &["--source", "s1"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let second = import::archive(
        "src",
        &[
            ("workspaces", vec![json!({ "id": "w_s", "name": "Src" })]),
            (
                "users",
                vec![user_line("u_bob", "bobx", Some("bob@example.org"), false)],
            ),
            (
                "conversations",
                vec![
                    json!({ "id": "c_p", "workspace": "w_s", "kind": "private", "name": "secret" }),
                ],
            ),
            (
                "conversation_members",
                vec![json!({ "conversation": "c_p", "user": "u_bob" })],
            ),
        ],
    );
    let r = import::run_import(&dir, second.path(), &["--source", "s1"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let n = import::one(
        &dir,
        "SELECT count(*) FROM conversation_members cm JOIN users u ON u.id = cm.user
         JOIN conversations c ON c.id = cm.conversation WHERE c.name = 'secret' AND u.handle = 'bob'",
    );
    assert_eq!(
        n, "0",
        "an existing person was added to an existing private conversation"
    );
}

#[tokio::test]
async fn the_import_source_label_comes_from_the_flag_not_the_manifest() {
    let (_srv, dir) = import::stopped().await;
    let a = import::archive(
        "victim-org-id",
        &[("workspaces", vec![json!({ "id": "w_s", "name": "Src" })])],
    );
    import::run_import(&dir, a.path(), &[])
        .code
        .eq(&0)
        .then_some(())
        .expect("import");
    let sources = import::many(&dir, "SELECT DISTINCT source FROM import_map");
    assert!(
        sources
            .iter()
            .all(|s| s.starts_with("archive:") && !s.contains("victim")),
        "{sources:?}"
    );
    let b = import::archive(
        "victim-org-id",
        &[("workspaces", vec![json!({ "id": "w_t", "name": "Other" })])],
    );
    import::run_import(&dir, b.path(), &["--source", "mine"])
        .code
        .eq(&0)
        .then_some(())
        .expect("import");
    let sources = import::many(&dir, "SELECT DISTINCT source FROM import_map");
    assert!(sources.contains(&"archive:mine".to_owned()), "{sources:?}");
}

#[tokio::test]
async fn import_checks_blob_bytes_even_when_the_blob_already_exists() {
    let mut srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let real = b"the real bytes of a file".to_vec();
    let digest = import::sha(&real);
    a.upload("real.txt", "text/plain", real).await;
    let dir = srv.dir.path().to_owned();
    srv.stop().await;
    let arc = import::archive(
        "src",
        &[
            ("workspaces", vec![json!({ "id": "w_s", "name": "Src" })]),
            ("users", vec![user_line("u_new", "newbie", None, false)]),
            (
                "files",
                vec![
                    json!({ "id": "f_x", "workspace": "w_s", "uploader": "u_new",
                             "name": "x.txt", "sha256": digest, "mime": "text/plain" }),
                ],
            ),
        ],
    );
    std::fs::create_dir_all(arc.path().join("blobs")).unwrap();
    std::fs::write(
        arc.path().join("blobs").join(&digest),
        b"other bytes entirely",
    )
    .unwrap();
    let r = import::run_import(&dir, arc.path(), &[]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(
        import::one(&dir, "SELECT count(*) FROM import_map WHERE kind = 'file'"),
        "0",
        "the file was attached although the archive's bytes do not match: {}",
        r.out
    );
}

#[tokio::test]
async fn imported_content_is_validated_and_controls_are_stripped_for_people() {
    let (_srv, dir) = import::stopped().await;
    let text = |t: &str| json!({ "type": "paragraph", "inlines": [{ "type": "text", "text": t }] });
    let controls = json!({ "type": "actions", "elements": [
        { "type": "button", "id": "go", "label": "Go" }] });
    let msg = |ts: i64, author: &str, kind: &str, content: Value| {
        json!({ "conversation": "c_1", "ts": ts, "uuid": format!("m_{ts}"), "author": author,
                "kind": kind, "text": "plain", "content": content })
    };
    let arc = import::archive(
        "src",
        &[
            ("workspaces", vec![json!({ "id": "w_s", "name": "Src" })]),
            (
                "users",
                vec![
                    user_line("u_h", "human", None, false),
                    user_line("u_b", "botty", None, true),
                ],
            ),
            (
                "conversations",
                vec![json!({ "id": "c_1", "workspace": "w_s", "kind": "channel", "name": "chan" })],
            ),
            (
                "messages",
                vec![
                    msg(
                        1_000,
                        "u_h",
                        "user",
                        json!({ "blocks": [text("hi"), controls.clone()] }),
                    ),
                    msg(
                        2_000,
                        "u_b",
                        "user",
                        json!({ "blocks": [text("hi"), controls.clone()] }),
                    ),
                    msg(3_000, "u_h", "bogus", json!({ "blocks": [text("kind")] })),
                    msg(
                        4_000,
                        "u_h",
                        "user",
                        json!({ "blocks": [{ "type": "paragraph", "inlines": [
                            { "type": "link", "url": "javascript:alert(1)", "inlines": [] }] }] }),
                    ),
                ],
            ),
        ],
    );
    let r = import::run_import(&dir, arc.path(), &[]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let has_controls = |ts: i64| {
        import::one(
            &dir,
            &format!("SELECT content_json LIKE '%\"actions\"%' FROM messages WHERE ts = {ts}"),
        )
    };
    assert_eq!(has_controls(1_000), "0", "a person's controls are stripped");
    assert_eq!(has_controls(2_000), "1", "a bot keeps its controls");
    assert_eq!(
        import::one(&dir, "SELECT count(*) FROM messages WHERE ts = 3000"),
        "0",
        "unknown kind"
    );
    assert_eq!(
        import::one(&dir, "SELECT count(*) FROM messages WHERE ts = 4000"),
        "0",
        "bad link"
    );
    assert!(r.out.contains("messages: 2 created"), "{}", r.out);
    assert!(r.out.contains("2 skipped"), "{}", r.out);
}

#[tokio::test]
async fn import_survives_multi_byte_text_where_it_slices_ids_and_link_schemes() {
    let (_srv, dir) = import::stopped().await;
    let content = json!({ "blocks": [
        { "type": "paragraph", "inlines": [
            { "type": "text", "text": "a\u{e9}aaaaaaaaaaaa" },
            { "type": "link", "url": "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", "inlines": [] }] },
        { "type": "paragraph", "inlines": [{ "type": "text", "text": "kept" }] }] });
    let arc = import::archive(
        "src",
        &[
            ("workspaces", vec![json!({ "id": "w_s", "name": "Src" })]),
            ("users", vec![user_line("u_h", "human", None, false)]),
            (
                "conversations",
                vec![json!({ "id": "c_1", "workspace": "w_s", "kind": "channel", "name": "chan" })],
            ),
            (
                "messages",
                vec![
                    json!({ "conversation": "c_1", "ts": 1000, "uuid": "m_1", "author": "u_h",
                            "kind": "user", "text": "x", "content": content }),
                    json!({ "conversation": "c_1", "ts": 2000, "uuid": "m_2", "author": "u_h",
                            "kind": "user", "text": "x", "content": { "blocks": [
                                { "type": "paragraph", "inlines": [
                                    { "type": "text", "text": "a\u{e9}aaaaaaaaaaaa" }] }] } }),
                ],
            ),
        ],
    );
    let r = import::run_import(&dir, arc.path(), &[]);
    assert_eq!(r.code, 0, "the import crashed: {}{}", r.out, r.err);
    assert_eq!(
        import::one(&dir, "SELECT count(*) FROM messages WHERE ts = 2000"),
        "1"
    );
}

#[tokio::test]
async fn a_link_with_multi_byte_text_where_the_scheme_is_checked_is_refused_not_a_crash() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let r = a
        .post_resp(
            &g.id,
            &json!({ "content": { "blocks": [{ "type": "paragraph", "inlines": [
                { "type": "link", "url": "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", "inlines": [] }] }] } }),
        )
        .await;
    assert_eq!(r.status, 400);
}

/// Writes an archive directory: a manifest and one `.jsonl` per entity.
fn arch(files: &[(&str, Vec<Value>)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(
        d.path().join("manifest.json"),
        serde_json::to_vec(&json!({
            "format": "parla-archive", "version": 1, "counts": {}, "files": {}
        }))
        .unwrap(),
    )
    .unwrap();
    for (name, rows) in files {
        let mut body = String::new();
        for r in rows {
            body.push_str(&r.to_string());
            body.push('\n');
        }
        std::fs::write(d.path().join(format!("{name}.jsonl")), body).unwrap();
    }
    d
}

async fn run_import(srv: &TestServer, dir: &std::path::Path, opts: ImportOptions) -> Report {
    import(
        srv.storage(),
        srv.dir.path().to_owned(),
        dir.to_owned(),
        opts,
    )
    .await
    .expect("import")
}

fn opts(label: &str) -> ImportOptions {
    ImportOptions {
        source: Some(label.to_owned()),
        ..ImportOptions::default()
    }
}

/// Read-only look at the organisation database. Imported people are
/// deactivated and hold no admin role, so the HTTP API cannot show what the
/// import wrote about them.
fn peek(srv: &TestServer) -> rusqlite::Connection {
    rusqlite::Connection::open_with_flags(
        srv.dir.path().join("org.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
}

const SQLITE_ONLY: &str = "the archive importer runs on the SQLite data directory";

fn people() -> Vec<Value> {
    vec![
        json!({ "id": "u_alice", "handle": "alice", "email": "alice@example.org" }),
        json!({ "id": "u_bob", "handle": "bob", "email": "bob@example.org" }),
    ]
}

fn two_ws() -> Vec<Value> {
    vec![
        json!({ "id": "w_a", "name": "Alpha" }),
        json!({ "id": "w_b", "name": "Beta" }),
    ]
}

fn member_of(user: &str, ws: &str) -> Value {
    json!({ "workspace": ws, "user": user, "role": "member" })
}

fn chan(id: &str, ws: &str, name: &str) -> Value {
    json!({ "id": id, "workspace": ws, "kind": "channel", "name": name })
}

fn count(c: &rusqlite::Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[tokio::test]
async fn an_imported_group_does_not_default_into_another_workspaces_channel() {
    if common::pg::sqlite_only(SQLITE_ONLY) {
        return;
    }
    let srv = start().await;
    let d = arch(&[
        ("workspaces", two_ws()),
        ("users", people()),
        (
            "memberships",
            vec![
                member_of("u_alice", "w_a"),
                member_of("u_bob", "w_a"),
                member_of("u_alice", "w_b"),
            ],
        ),
        (
            "conversations",
            vec![chan("c_a", "w_a", "alpha"), chan("c_b", "w_b", "beta")],
        ),
        (
            "user_groups",
            vec![
                json!({ "id": "g_1", "workspace": "w_a", "handle": "team", "name": "Team",
                         "default_conversations": ["c_a", "c_b"], "members": ["u_bob"] }),
            ],
        ),
    ]);
    run_import(&srv, d.path(), opts("six")).await;
    let db = peek(&srv);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM user_group_channels g
               JOIN user_groups ug ON ug.id = g.\"group\"
               JOIN conversations c ON c.id = g.conversation
             WHERE c.workspace <> ug.workspace"
        ),
        0
    );
    assert_eq!(
        count(&db, "SELECT count(*) FROM user_group_channels"),
        1,
        "same workspace kept"
    );
}

#[tokio::test]
async fn adding_to_a_group_never_joins_a_channel_of_another_workspace() {
    if common::pg::sqlite_only("it plants a row only an old or hostile import could leave") {
        return;
    }
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.patch_json(
        "/v1/admin/org",
        &json!({ "members_create_workspaces": true }),
    )
    .await
    .expect(200);
    let l = new_ws(&a, "Labs").await;
    let foreign = l.create_channel("foreign", "channel", &[]).await;
    let g = a
        .wpost("/user-groups", &json!({ "handle": "team", "name": "Team" }))
        .await
        .expect(201)
        .json();
    let gid = g["id"].as_str().unwrap().to_owned();
    {
        let w = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
        w.execute(
            "INSERT INTO user_group_channels (\"group\", conversation) VALUES (?1, ?2)",
            [&gid, &foreign.id],
        )
        .unwrap();
    }
    a.wpost(
        &format!("/user-groups/{gid}/members"),
        &json!({ "user_ids": [b.user_id] }),
    )
    .await
    .expect(200);
    assert!(!l.members_of(&foreign.id).await.contains(&b.user_id));
}

#[tokio::test]
async fn imported_retention_is_bounded_like_the_api() {
    if common::pg::sqlite_only(SQLITE_ONLY) {
        return;
    }
    let srv = start().await;
    let huge: i64 = 1_000_000_000_000;
    let d = arch(&[
        (
            "workspaces",
            vec![
                json!({ "id": "w_a", "name": "Alpha", "retention_days": huge,
                         "retention_public_days": huge, "retention_private_days": huge,
                         "retention_direct_days": huge, "retention_files_days": huge }),
            ],
        ),
        ("users", people()),
        ("memberships", vec![member_of("u_alice", "w_a")]),
        (
            "conversations",
            vec![
                json!({ "id": "c_a", "workspace": "w_a", "kind": "channel", "name": "alpha",
                         "retention_days": huge }),
            ],
        ),
    ]);
    run_import(&srv, d.path(), opts("seven")).await;
    let db = peek(&srv);
    let over = count(
        &db,
        "SELECT count(*) FROM workspaces WHERE
           retention_days > 36500 OR retention_public_days > 36500 OR retention_private_days > 36500
           OR retention_direct_days > 36500 OR retention_files_days > 36500",
    );
    assert_eq!(over, 0, "workspace periods stay within 1..=36500");
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM conversations WHERE retention_days > 36500"
        ),
        0
    );
}

#[tokio::test]
async fn an_archive_cannot_make_a_guest_a_manager_or_a_guest_of_a_foreign_conversation() {
    if common::pg::sqlite_only(SQLITE_ONLY) {
        return;
    }
    let srv = start().await;
    let mut users = people();
    users.push(json!({ "id": "u_g1", "handle": "guesty", "email": "guesty@example.net" }));
    users.push(json!({ "id": "u_g2", "handle": "guestz", "email": "guestz@example.net" }));
    let guest = |u: &str, ws: &str, conv: &str| json!({ "workspace": ws, "user": u, "role": "guest", "guest_kind": "single", "guest_conv": conv });
    let cm = |c: &str, u: &str, role: &str| json!({ "conversation": c, "user": u, "role": role });
    let d = arch(&[
        ("workspaces", two_ws()),
        ("users", users),
        (
            "memberships",
            vec![
                member_of("u_alice", "w_a"),
                // g1 names a conversation of the other workspace.
                guest("u_g1", "w_a", "c_b"),
                // g2 is in two conversations of its own workspace.
                guest("u_g2", "w_a", "c_a1"),
            ],
        ),
        (
            "conversations",
            vec![
                chan("c_a1", "w_a", "one"),
                chan("c_a2", "w_a", "two"),
                chan("c_b", "w_b", "beta"),
            ],
        ),
        (
            "conversation_members",
            vec![
                cm("c_a1", "u_g1", "manager"),
                cm("c_a1", "u_g2", "member"),
                cm("c_a2", "u_g2", "manager"),
            ],
        ),
    ]);
    run_import(
        &srv,
        d.path(),
        ImportOptions {
            keep_roles: true,
            ..opts("eight")
        },
    )
    .await;
    let db = peek(&srv);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM conversation_members cm
               JOIN memberships m ON m.user = cm.user
               JOIN conversations c ON c.id = cm.conversation AND c.workspace = m.workspace
             WHERE m.role = 'guest' AND cm.role = 'manager'"
        ),
        0,
        "no guest manages anything"
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM memberships m
               LEFT JOIN conversations c ON c.id = m.guest_conv
             WHERE m.role = 'guest' AND m.guest_kind = 'single'
               AND (c.id IS NULL OR c.workspace <> m.workspace
                    OR (SELECT count(*) FROM conversation_members x
                          JOIN conversations cc ON cc.id = x.conversation
                        WHERE x.user = m.user AND cc.workspace = m.workspace) <> 1)"
        ),
        0,
        "a single guest has exactly the one conversation, in its own workspace"
    );
}

#[tokio::test]
async fn imported_link_domains_arrive_pending_and_only_for_apps() {
    if common::pg::sqlite_only(SQLITE_ONLY) {
        return;
    }
    let mut users = people();
    users.push(
        json!({ "id": "u_app", "handle": "app", "email": "app@example.net", "is_bot": true }),
    );
    let domains = vec![
        json!({ "workspace": "w_a", "bot": "u_app", "domain": "docs.example.com", "state": "approved" }),
        json!({ "workspace": "w_a", "bot": "u_bob", "domain": "human.example.com", "state": "approved" }),
    ];
    let files = |extra: Vec<Value>| -> Vec<(&'static str, Vec<Value>)> {
        vec![
            ("workspaces", vec![json!({ "id": "w_a", "name": "Alpha" })]),
            ("users", users.clone()),
            ("memberships", vec![member_of("u_alice", "w_a")]),
            ("link_domains", extra),
        ]
    };
    let srv = start().await;
    let d = arch(&files(domains.clone()));
    let r = run_import(&srv, d.path(), opts("thirteen")).await;
    assert_eq!(
        r.skipped.get("link_domains"),
        Some(&1),
        "a person is not an app: {r:?}"
    );
    let db = peek(&srv);
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM link_domains WHERE state = 'approved'"
        ),
        0
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM link_domains WHERE state = 'pending'"
        ),
        1
    );
    // The operator may ask for the archive's approvals to be kept.
    let srv2 = start().await;
    let d2 = arch(&files(domains));
    run_import(
        &srv2,
        d2.path(),
        ImportOptions {
            approve_link_domains: true,
            ..opts("thirteen-b")
        },
    )
    .await;
    assert_eq!(
        count(
            &peek(&srv2),
            "SELECT count(*) FROM link_domains WHERE state = 'approved'"
        ),
        1
    );
}

fn para_json(t: &str) -> Value {
    json!({ "blocks": [{ "type": "paragraph", "inlines": [{ "type": "text", "text": t }] }] })
}

#[tokio::test]
async fn imported_documents_stay_in_their_workspace_and_size_limits() {
    if common::pg::sqlite_only(SQLITE_ONLY) {
        return;
    }
    let srv = start().await;
    let doc = |id: &str, ws: &str, conv: Option<&str>| {
        json!({ "id": id, "workspace": ws, "title": id, "conversation": conv,
                "author": "u_alice", "content": para_json("hello") })
    };
    let big = "x".repeat(300_000);
    let d = arch(&[
        ("workspaces", two_ws()),
        ("users", people()),
        (
            "memberships",
            vec![member_of("u_alice", "w_a"), member_of("u_alice", "w_b")],
        ),
        (
            "conversations",
            vec![chan("c_a", "w_a", "alpha"), chan("c_b", "w_b", "beta")],
        ),
        (
            "documents",
            vec![
                doc("d_ok", "w_a", Some("c_a")),
                doc("d_foreign", "w_a", Some("c_b")),
                doc("d_free", "w_a", None),
            ],
        ),
        (
            "document_revisions",
            vec![
                json!({ "document": "d_free", "revision": 2, "author": "u_alice", "content": para_json("small") }),
                json!({ "document": "d_free", "revision": 3, "author": "u_alice", "content": para_json(&big) }),
            ],
        ),
    ]);
    let r = run_import(&srv, d.path(), opts("fourteen")).await;
    assert_eq!(r.skipped.get("documents"), Some(&1), "{r:?}");
    assert_eq!(r.created.get("documents"), Some(&2), "{r:?}");
    assert_eq!(r.skipped.get("document_revisions"), Some(&1), "{r:?}");
    assert_eq!(
        count(
            &peek(&srv),
            "SELECT count(*) FROM documents d JOIN conversations c ON c.id = d.conversation
             WHERE c.workspace <> d.workspace"
        ),
        0
    );
}

#[tokio::test]
async fn a_document_cannot_land_in_a_private_channel_merged_by_name() {
    if common::pg::sqlite_only(SQLITE_ONLY) {
        return;
    }
    let srv = start().await;
    let a = srv.client("alice").await;
    let first = arch(&[
        ("workspaces", vec![json!({ "id": "w_a", "name": "Alpha" })]),
        ("users", people()),
        ("memberships", vec![member_of("u_alice", "w_a")]),
    ]);
    run_import(&srv, first.path(), opts("fourteen-b")).await;
    let hush = a.on("w_a").create_channel("hush", "private", &[]).await;
    let second = arch(&[
        ("workspaces", vec![json!({ "id": "w_a", "name": "Alpha" })]),
        ("users", people()),
        ("memberships", vec![member_of("u_alice", "w_a")]),
        (
            "conversations",
            vec![json!({ "id": "c_p", "workspace": "w_a", "kind": "channel", "name": "hush" })],
        ),
        (
            "documents",
            vec![json!({ "id": "d_1", "workspace": "w_a", "title": "planted",
                         "conversation": "c_p", "author": "u_alice", "content": para_json("x") })],
        ),
        (
            "lists",
            vec![json!({ "id": "l_1", "workspace": "w_a", "title": "planted",
                         "conversation": "c_p", "author": "u_alice", "columns": [], "views": [] })],
        ),
    ]);
    let r = run_import(&srv, second.path(), opts("fourteen-b")).await;
    assert_eq!(r.created.get("documents"), None, "{r:?}");
    assert_eq!(r.created.get("lists"), None, "{r:?}");
    assert_eq!(
        count(
            &peek(&srv),
            &format!(
                "SELECT count(*) FROM documents WHERE conversation = '{}'",
                hush.id
            )
        ),
        0
    );
}

#[tokio::test]
async fn imported_lists_keep_rows_comments_and_sizes_within_the_api_limits() {
    if common::pg::sqlite_only(SQLITE_ONLY) {
        return;
    }
    let srv = start().await;
    let list = |id: &str| {
        json!({ "id": id, "workspace": "w_a", "title": id, "author": "u_alice",
                "columns": [], "views": [] })
    };
    let row = |id: &str, l: &str, cells: Value| json!({ "id": id, "list": l, "updated_by": "u_alice", "cells": cells });
    let mut rows = vec![
        row("r_1", "l_1", json!({})),
        row("r_fat", "l_1", json!({ "c": "y".repeat(30_000) })),
    ];
    for i in 0..5001 {
        rows.push(row(&format!("r_many{i}"), "l_2", json!({})));
    }
    let d = arch(&[
        ("workspaces", vec![json!({ "id": "w_a", "name": "Alpha" })]),
        ("users", people()),
        ("memberships", vec![member_of("u_alice", "w_a")]),
        ("lists", vec![list("l_1"), list("l_2")]),
        ("list_rows", rows),
        (
            "list_row_comments",
            vec![
                json!({ "id": "lc_ok", "list": "l_1", "row": "r_1", "author": "u_alice", "text": "fine" }),
                // The row belongs to l_1, not to l_2.
                json!({ "id": "lc_bad", "list": "l_2", "row": "r_1", "author": "u_alice", "text": "crossed" }),
            ],
        ),
    ]);
    let r = run_import(&srv, d.path(), opts("fourteen-c")).await;
    assert_eq!(r.skipped.get("list_row_comments"), Some(&1), "{r:?}");
    let db = peek(&srv);
    assert_eq!(
        count(&db, "SELECT count(*) FROM list_rows WHERE list = 'l_2'"),
        5000
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM list_rows WHERE length(cells_json) > 20000"
        ),
        0
    );
    assert_eq!(
        count(
            &db,
            "SELECT count(*) FROM list_row_comments c JOIN list_rows r ON r.id = c.row_id
             WHERE r.list <> c.list"
        ),
        0
    );
}

fn now_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64
}

#[tokio::test]
async fn an_archive_message_from_the_far_future_is_refused() {
    if common::pg::sqlite_only(SQLITE_ONLY) {
        return;
    }
    let srv = start().await;
    let a = srv.client("alice").await;
    let msg = |uuid: &str, ts: u64| json!({ "conversation": "c_a", "ts": ts, "uuid": uuid, "author": "u_alice", "text": uuid });
    let d = arch(&[
        ("workspaces", vec![json!({ "id": "w_a", "name": "Alpha" })]),
        ("users", people()),
        ("memberships", vec![member_of("u_alice", "w_a")]),
        ("conversations", vec![chan("c_a", "w_a", "alpha")]),
        (
            "conversation_members",
            vec![json!({ "conversation": "c_a", "user": "u_alice" })],
        ),
        (
            "messages",
            vec![
                msg("m_past", now_us() - 3_600_000_000),
                msg("m_future", now_us() + 10 * 365 * 86_400 * 1_000_000),
            ],
        ),
    ]);
    let r = run_import(&srv, d.path(), opts("fifteen")).await;
    assert_eq!(r.skipped.get("messages"), Some(&1), "{r:?}");
    let posted = a.on("w_a").post("c_a", "after the import").await;
    assert!(
        posted.ts < now_us() + 86_400 * 1_000_000,
        "a later post is not pushed into the future: {}",
        posted.ts
    );
}

fn jwrite(root: &std::path::Path, rel: &str, v: &Value) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, serde_json::to_vec_pretty(v).unwrap()).unwrap();
}

#[tokio::test]
async fn a_channel_export_message_from_the_far_future_is_refused() {
    use parla_server::store::{NewUser, OpenOptions, SqliteStorage, Storage};
    use parla_server::{AppState, Config};
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::new("http://127.0.0.1:1", dir.path());
    let _pg = common::pg::select_backend(&mut cfg);
    {
        let s = match &cfg.storage.postgres {
            Some(pg) if cfg.storage.backend == parla_server::store::StorageBackend::Postgres => {
                SqliteStorage::open_pg(pg, OpenOptions::default()).unwrap()
            }
            _ => SqliteStorage::open(cfg.data_dir.join("org.db"), OpenOptions::default()).unwrap(),
        };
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
    }
    let src = tempfile::tempdir().unwrap();
    jwrite(
        src.path(),
        "users.json",
        &json!([{"id": "U1", "name": "ann", "email": "root@example.org"}]),
    );
    jwrite(
        src.path(),
        "channels.json",
        &json!([{"id": "C1", "name": "general", "members": ["U1"], "created": 1704067200}]),
    );
    jwrite(
        src.path(),
        "general/2024-01-02.json",
        &json!([
            {"ts": "1704153600.000100", "user": "U1", "text": "from the past"},
            {"ts": "9999999999.000100", "user": "U1", "text": "from the far future"}
        ]),
    );
    let report = parla_server::channel_json::run(&cfg, src.path(), false).unwrap();
    assert!(report.contains("messages imported: 1"), "{report}");
    let mut cfg = cfg;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    cfg.public_url = base.clone();
    cfg.seed_demo = false;
    cfg.dev_tokens = [("tok-root".to_owned(), "root".to_owned())]
        .into_iter()
        .collect();
    let state = AppState::open(cfg).unwrap();
    let st = state.clone();
    tokio::spawn(async move {
        let _ = parla_server::serve_with_shutdown(listener, st, std::future::pending::<()>()).await;
    });
    let c = Client::new(&base, "tok-root").await;
    let general = c
        .bootstrap()
        .await
        .conversations
        .into_iter()
        .find(|x| x.name.as_deref() == Some("general"))
        .unwrap();
    let posted = c.post(&general.id, "after the import").await;
    assert!(
        posted.ts < now_us() + 86_400 * 1_000_000,
        "a later post is not pushed into the future: {}",
        posted.ts
    );
}

fn archive_dir(files: &[(&str, Vec<Value>)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(
        d.path().join("manifest.json"),
        serde_json::to_vec(&json!({
            "format": "parla-archive", "version": 1, "counts": {}, "files": {}
        }))
        .unwrap(),
    )
    .unwrap();
    for (name, rows) in files {
        let mut body = String::new();
        for r in rows {
            body.push_str(&r.to_string());
            body.push('\n');
        }
        std::fs::write(d.path().join(format!("{name}.jsonl")), body).unwrap();
    }
    d
}

#[tokio::test]
async fn one_future_dated_message_is_skipped_and_counted_not_fatal() {
    use parla_server::archive::import::{ImportOptions, import};
    if common::pg::sqlite_only("the archive importer runs on a SQLite data directory") {
        return;
    }
    let srv = TestServer::start().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64;
    let msg = |uuid: &str, ts: u64| json!({ "conversation": "c_a", "ts": ts, "uuid": uuid, "author": "u_alice", "text": uuid });
    let d = archive_dir(&[
        ("workspaces", vec![json!({ "id": "w_a", "name": "Alpha" })]),
        (
            "users",
            vec![json!({ "id": "u_alice", "handle": "alice", "email": "alice@example.org" })],
        ),
        (
            "memberships",
            vec![json!({ "workspace": "w_a", "user": "u_alice", "role": "member" })],
        ),
        (
            "conversations",
            vec![json!({ "id": "c_a", "workspace": "w_a", "kind": "channel", "name": "alpha" })],
        ),
        (
            "conversation_members",
            vec![json!({ "conversation": "c_a", "user": "u_alice" })],
        ),
        (
            "messages",
            vec![
                msg("m1", now - 7_200_000_000),
                // Just over an hour ahead of this server's clock.
                msg("m2", now + 3_700_000_000),
                msg("m3", now - 3_600_000_000),
            ],
        ),
    ]);
    let r = import(
        srv.storage(),
        srv.dir.path().to_owned(),
        d.path().to_owned(),
        ImportOptions {
            source: Some("eleven".into()),
            ..ImportOptions::default()
        },
    )
    .await
    .expect("the import as a whole succeeds");
    assert_eq!(r.skipped.get("messages"), Some(&1), "{r:?}");
    assert_eq!(r.created.get("messages"), Some(&2), "{r:?}");
    assert!(
        r.reasons
            .iter()
            .any(|x| x.contains("timestamp in the future")),
        "{r:?}"
    );
}

#[tokio::test]
async fn import_drops_invalid_preferences_and_says_so() {
    if common::pg::sqlite_only("it runs the command line on the SQLite data directory") {
        return;
    }
    use std::process::Command;
    let src = TestServer::start().await;
    let (a, b) = (src.client("alice").await, src.client("bob").await);
    a.patch_json("/v1/me/preferences", &json!({"skin_tone": 2}))
        .await
        .expect(200);
    b.patch_json("/v1/me/preferences", &json!({"skin_tone": 3}))
        .await
        .expect(200);
    let parla = |data: &std::path::Path, args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_parla-server"))
            .env_clear()
            .current_dir(data.parent().unwrap())
            .env("PARLA_SERVER_DATA_DIR", data)
            .env("PARLA_SERVER_PUBLIC_URL", "http://127.0.0.1:1")
            .args(args)
            .output()
            .expect("run parla-server");
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let work = tempfile::tempdir().unwrap();
    let arch = work.path().join("arch");
    let (code, _, err) = parla(src.dir.path(), &["export", arch.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    // Bob's document is altered into one a patch would refuse.
    let users = std::fs::read_to_string(arch.join("users.jsonl")).unwrap();
    let mut out = String::new();
    for line in users.lines() {
        let mut v: Value = serde_json::from_str(line).unwrap();
        if v["handle"] == "bob" {
            v["preferences"] = json!({"skin_tone": 9});
        }
        out.push_str(&v.to_string());
        out.push('\n');
    }
    std::fs::write(arch.join("users.jsonl"), &out).unwrap();
    let mut m: Value =
        serde_json::from_slice(&std::fs::read(arch.join("manifest.json")).unwrap()).unwrap();
    {
        use sha2::{Digest, Sha256};
        m["files"]["users.jsonl"] = json!(parla_server::archive::export::hex(&Sha256::digest(
            out.as_bytes()
        )));
    }
    std::fs::write(arch.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
    let dst = work.path().join("dst");
    std::fs::create_dir_all(&dst).unwrap();
    let (code, out, err) = parla(&dst, &["import", arch.to_str().unwrap()]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("the preferences of bob were dropped"), "{out}");
    let c = rusqlite::Connection::open(dst.join("org.db")).unwrap();
    let has = |handle: &str| -> bool {
        c.query_row(
            "SELECT EXISTS (SELECT 1 FROM user_prefs p JOIN users u ON u.id = p.user WHERE u.handle = ?1)",
            [handle],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert!(has("alice"), "a valid document is imported");
    assert!(!has("bob"), "an invalid one is dropped");
}

async fn wait_export_done(c: &Client, path: &str) {
    for _ in 0..200 {
        let v = c.get(path).await.expect(200).json();
        match v["state"].as_str() {
            Some("done") => return,
            Some("failed") => panic!("export failed: {v}"),
            _ => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    panic!("export did not finish");
}

#[tokio::test]
async fn a_public_export_carries_no_per_member_state() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let open = a.create_channel("ideas", "channel", &[]).await;
    b.post_json(
        &b.wpath(&format!("/conversations/{}/join", open.id)),
        &json!({}),
    )
    .await
    .expect(200);
    a.post(&open.id, "public words zebra").await;
    let wp = a.wpath("/exports");
    let started = a.post_json(&wp, &json!({"no_files": true})).await;
    started.expect(202);
    let id = started.json()["id"].as_str().unwrap().to_owned();
    wait_export_done(&a, &format!("{wp}/{id}")).await;
    let link = a
        .post_json(&format!("{wp}/{id}/link"), &json!({}))
        .await
        .expect(200)
        .json();
    let dl = srv
        .stranger()
        .get(&link["url"].as_str().unwrap().replace(&srv.base, ""))
        .await;
    dl.expect(200);
    let text = String::from_utf8_lossy(&dl.body).into_owned();
    assert!(text.contains("public words zebra"));
    assert!(text.contains("\"public_only\": true"));
    for private in [
        "\"last_read\"",
        "\"notify_level\"",
        "\"is_muted\"",
        "\"push_level\"",
    ] {
        assert!(!text.contains(private), "{private} is per-member state");
    }
}

/// A mailer that takes a moment to accept a message, as a busy queue does.
#[derive(Default)]
struct SlowMailer {
    sent: std::sync::Mutex<Vec<parla_server::auth::Mail>>,
}

impl parla_server::auth::Mailer for SlowMailer {
    fn enabled(&self) -> bool {
        true
    }
    fn send(&self, mail: parla_server::auth::Mail) -> Result<(), String> {
        std::thread::sleep(Duration::from_millis(600));
        self.sent.lock().unwrap().push(mail);
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_export_mail_is_queued_before_the_export_reads_as_done() {
    let srv = start().await;
    let mailer = std::sync::Arc::new(SlowMailer::default());
    srv.state.auth.set_mailer(mailer.clone());
    let a = srv.client("alice").await;
    let started = a
        .post_json("/v1/admin/exports", &json!({ "no_files": true }))
        .await;
    started.expect(202);
    let id = started.json()["id"].as_str().unwrap().to_owned();
    wait_export_done(&a, &format!("/v1/admin/exports/{id}")).await;
    let mails = mailer.sent.lock().unwrap().clone();
    assert_eq!(mails.len(), 1, "{mails:?}");
    assert_eq!(mails[0].subject, "Your Parla export is ready");
}
