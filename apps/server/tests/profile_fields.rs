//! Profile fields: types, hints and order, values written
//! per workspace, person fields, the events of a profile change, and values
//! across export, import and removal.

use crate::common;

use common::accounts::labs_with_member;
use common::adm::pat_client;
use common::auth::start;
use common::auto::*;
use common::db::run_cli;
use common::http::{Client, TestServer};
use parla_protocol::ErrorCode;
use serde_json::{Value, json};

async fn put_fields(c: &Client, v: Value) -> common::http::Resp {
    c.patch_json("/v1/me/profile", &json!({ "workspace": c.ws, "fields": v }))
        .await
}

#[tokio::test]
async fn profile_fields_have_types_hints_order_and_validated_values() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let defs = json!({ "profile_fields": [
        { "id": "team", "label": "Team" },
        { "id": "start", "label": "Start date", "type": "date", "hint": "When you joined", "order": 1 },
        { "id": "site", "label": "Website", "type": "link", "order": 2 },
        { "id": "tier", "label": "Tier", "type": "choice", "options": ["gold", "silver"], "order": 0 },
        { "id": "buddy", "label": "Buddy", "type": "person", "order": 3 }
    ] });
    // Other settings survive a change of fields.
    a.patch_settings(&json!({ "hide_member_email": true }))
        .await
        .expect(200);
    let r = a.patch_settings(&defs).await;
    r.expect(200);
    assert_eq!(a.settings().await["hide_member_email"], true);
    let got = a.settings().await;
    let ids: Vec<&str> = got["profile_fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    // Ordered by `order`, then as given; plain text fields keep the old shape.
    assert_eq!(ids, ["team", "tier", "start", "site", "buddy"]);
    assert_eq!(
        got["profile_fields"][0],
        json!({ "id": "team", "label": "Team" })
    );
    assert_eq!(got["profile_fields"][2]["hint"], "When you joined");
    assert_eq!(
        got["profile_fields"][1]["options"],
        json!(["gold", "silver"])
    );
    // Definitions are validated.
    for bad in [
        json!([{ "id": "x", "label": "X", "type": "magic" }]),
        json!([{ "id": "x", "label": "X", "type": "choice" }]),
        json!([{ "id": "x", "label": "X", "type": "choice", "options": ["a", "a"] }]),
        json!([{ "id": "x", "label": "X", "type": "text", "options": ["a"] }]),
        json!([{ "id": "x", "label": "X", "hint": "h".repeat(201) }]),
        json!([{ "id": "x", "label": "X", "type": "choice", "options": (0..21).map(|n| format!("o{n}")).collect::<Vec<_>>() }]),
    ] {
        a.patch_settings(&json!({ "profile_fields": bad }))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    // Values are validated by type.
    put_fields(
        &b,
        json!({ "team": "Core", "start": "2024-02-29", "site": "https://example.com/me",
                "tier": "gold", "buddy": a.user_id }),
    )
    .await
    .expect(200);
    let p = b
        .wget(&format!("/members/{}/profile", b.user_id))
        .await
        .expect(200)
        .json();
    assert_eq!(p["fields"]["start"], "2024-02-29");
    for bad in [
        json!({ "start": "2023-02-29" }),
        json!({ "start": "yesterday" }),
        json!({ "site": "ftp://example.com" }),
        json!({ "site": "not a link" }),
        json!({ "tier": "bronze" }),
        json!({ "buddy": "u_nobody" }),
        json!({ "team": 5 }),
    ] {
        put_fields(&b, bad)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    put_fields(&b, json!({ "tier": null })).await.expect(200);
}

fn exported_users(srv: &TestServer) -> Vec<Value> {
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("a");
    let (code, err) = run_cli(srv.dir.path(), &["export", archive.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    std::fs::read_to_string(archive.join("users.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[tokio::test]
async fn field_values_are_exported_per_workspace() {
    if common::pg::sqlite_only("it runs the command line on the SQLite data directory") {
        return;
    }
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let def = json!({"profile_fields": [{"id": "team", "label": "Team"}]});
    a.patch_settings(&def).await.expect(200);
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": a.ws, "fields": {"team": "A"}}),
    )
    .await
    .expect(200);
    let users = exported_users(&srv);
    let carol = users
        .iter()
        .find(|u| u["id"] == c.user_id.as_str())
        .unwrap();
    assert!(carol.get("fields").is_none(), "{carol}");
    assert_eq!(carol["workspace_fields"][&a.ws]["team"], "A", "{carol}");
}

#[tokio::test]
async fn an_unchanged_person_value_is_not_checked_again() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.patch_settings(&json!({"profile_fields": [
        {"id": "buddy", "label": "Buddy", "type": "person"},
        {"id": "team", "label": "Team"}]}))
        .await
        .expect(200);
    let patch = |fields: Value| {
        let (c, ws) = (&c, a.ws.clone());
        async move {
            c.patch_json(
                "/v1/me/profile",
                &json!({"workspace": ws, "fields": fields}),
            )
            .await
        }
    };
    patch(json!({"buddy": b.user_id})).await.expect(200);
    a.patch_member(&b.user_id, &json!({"deactivated": true}))
        .await
        .expect(200);
    // Re-sending the stored value beside a real change is fine.
    patch(json!({"buddy": b.user_id, "team": "red"}))
        .await
        .expect(200);
    // A changed value is still checked (bob is deactivated now).
    patch(json!({"buddy": b.user_id.clone(), "team": "blue"}))
        .await
        .expect(200);
    a.patch_member(&b.user_id, &json!({"deactivated": false}))
        .await
        .expect(200);
    patch(json!({"buddy": a.user_id.clone()})).await.expect(200);
    a.patch_member(&b.user_id, &json!({"deactivated": true}))
        .await
        .expect(200);
    patch(json!({"buddy": b.user_id}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

async fn profile(viewer: &Client, user: &str) -> Value {
    viewer
        .get(&viewer.wpath(&format!("/members/{user}/profile")))
        .await
        .expect(200)
        .json()
}

#[tokio::test]
async fn field_values_do_not_cross_into_a_workspace_that_defines_the_same_id() {
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    a.patch_settings(&json!({"profile_fields": [{"id": "team", "label": "Team"}]}))
        .await
        .expect(200);
    let labs_with_member = labs_with_member(&srv, &a, &c).await;
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": c.ws, "fields": {"team": "zephyr crew"}}),
    )
    .await
    .expect(200);
    assert_eq!(
        profile(&a, &c.user_id).await["fields"]["team"],
        "zephyr crew"
    );
    // Labs now defines the same id: carol never gave it a value there.
    labs_with_member
        .patch_settings(&json!({"profile_fields": [{"id": "team", "label": "Team"}]}))
        .await
        .expect(200);
    let seen = profile(&labs_with_member, &c.user_id).await;
    assert!(seen["fields"].get("team").is_none(), "{seen}");
    let found = labs_with_member
        .get(&labs_with_member.wpath("/members?query=zephyr"))
        .await
        .expect(200)
        .json();
    assert!(found["items"].as_array().unwrap().is_empty(), "{found}");
    // The main workspace still has it.
    assert_eq!(
        profile(&a, &c.user_id).await["fields"]["team"],
        "zephyr crew"
    );
}

#[tokio::test]
async fn deleting_a_field_removes_its_values() {
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let def = json!({"profile_fields": [{"id": "team", "label": "Team"}]});
    a.patch_settings(&def).await.expect(200);
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": c.ws, "fields": {"team": "zephyr crew"}}),
    )
    .await
    .expect(200);
    a.patch_settings(&json!({"profile_fields": []}))
        .await
        .expect(200);
    a.patch_settings(&def).await.expect(200);
    let seen = profile(&a, &c.user_id).await;
    assert!(seen["fields"].get("team").is_none(), "revived: {seen}");
    let found = a
        .get(&a.wpath("/members?query=zephyr"))
        .await
        .expect(200)
        .json();
    assert!(found["items"].as_array().unwrap().is_empty(), "{found}");
}

#[tokio::test]
async fn field_values_need_a_workspace_and_go_to_that_one() {
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let def = json!({"profile_fields": [{"id": "team", "label": "Team"}]});
    a.patch_settings(&def).await.expect(200);
    let labs_with_member = labs_with_member(&srv, &a, &c).await;
    labs_with_member.patch_settings(&def).await.expect(200);
    // No workspace: refused.
    c.patch_json("/v1/me/profile", &json!({"fields": {"team": "zephyr"}}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Labs only.
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": labs_with_member.ws, "fields": {"team": "zephyr"}}),
    )
    .await
    .expect(200);
    assert_eq!(
        profile(&labs_with_member, &c.user_id).await["fields"]["team"],
        "zephyr"
    );
    let seen = profile(&a, &c.user_id).await;
    assert!(seen["fields"].get("team").is_none(), "{seen}");
    // Clearing is per workspace too.
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": a.ws, "fields": {"team": "main crew"}}),
    )
    .await
    .expect(200);
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": labs_with_member.ws, "fields": {"team": null}}),
    )
    .await
    .expect(200);
    assert_eq!(profile(&a, &c.user_id).await["fields"]["team"], "main crew");
    let seen = profile(&labs_with_member, &c.user_id).await;
    assert!(seen["fields"].get("team").is_none(), "{seen}");
}

#[tokio::test]
async fn a_value_refused_by_the_named_workspace_saves_nothing() {
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    a.patch_settings(&json!({"profile_fields": [
        {"id": "team", "label": "Team"},
        {"id": "since", "label": "Since", "type": "date"}]}))
        .await
        .expect(200);
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": a.ws, "title": "Lead",
                "fields": {"team": "x", "since": "not a date"}}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let seen = profile(&a, &c.user_id).await;
    assert!(seen["fields"].get("team").is_none(), "{seen}");
    assert_ne!(seen["title"], "Lead");
}

#[tokio::test]
async fn only_a_member_names_a_workspace() {
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let other = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Secret"}))
        .await
        .expect(201)
        .json();
    let id = other["id"].as_str().unwrap().to_owned();
    a.on(&id)
        .patch_settings(&json!({"profile_fields": [{"id": "team", "label": "Team"}]}))
        .await
        .expect(200);
    let r = c
        .patch_json(
            "/v1/me/profile",
            &json!({"workspace": id, "fields": {"team": "x"}}),
        )
        .await;
    assert!(r.status == 403 || r.status == 404, "{}", r.status);
}

#[tokio::test]
async fn removing_a_member_removes_their_field_values() {
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    a.patch_settings(&json!({"profile_fields": [{"id": "team", "label": "Team"}]}))
        .await
        .expect(200);
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": c.ws, "fields": {"team": "zephyr crew"}}),
    )
    .await
    .expect(200);
    a.delete(&a.wpath(&format!("/admin/members/{}", c.user_id)))
        .await
        .expect(204);
    srv.storage()
        .add_workspace_member(&a.ws, &c.user_id, "member")
        .unwrap();
    let seen = profile(&a, &c.user_id).await;
    assert!(seen["fields"].get("team").is_none(), "{seen}");
    let found = a
        .get(&a.wpath("/members?query=zephyr"))
        .await
        .expect(200)
        .json();
    assert!(found["items"].as_array().unwrap().is_empty(), "{found}");
}

#[tokio::test]
async fn an_import_stores_no_values_for_undefined_fields() {
    if common::pg::sqlite_only("it runs the command line on the SQLite data directory") {
        return;
    }
    use std::process::Command;
    let src = TestServer::start().await;
    let (a, c) = (src.client("alice").await, src.client("carol").await);
    a.patch_settings(&json!({"profile_fields": [{"id": "team", "label": "Team"}]}))
        .await
        .expect(200);
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": c.ws, "fields": {"team": "zephyr crew"}}),
    )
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
    // Carol's record also names a field nobody defines.
    let users = std::fs::read_to_string(arch.join("users.jsonl")).unwrap();
    let mut out = String::new();
    for line in users.lines() {
        let mut v: Value = serde_json::from_str(line).unwrap();
        if v["handle"] == "carol" {
            let by = v["workspace_fields"]
                .as_object_mut()
                .expect("per workspace");
            for m in by.values_mut() {
                m["ghost"] = json!("boo");
            }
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
    let db = rusqlite::Connection::open(dst.join("org.db")).unwrap();
    let fields: Vec<String> = db
        .prepare("SELECT field FROM user_field_values ORDER BY field")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(fields, ["team"]);
}

fn member_updates(frames: &[Value]) -> usize {
    of_kind(frames, "member_updated").len()
}

#[tokio::test]
async fn a_field_written_in_one_workspace_is_told_there_only() {
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let def = json!({"profile_fields": [{"id": "team", "label": "Team"}]});
    a.patch_settings(&def).await.expect(200);
    let labs_with_member = labs_with_member(&srv, &a, &c).await;
    labs_with_member.patch_settings(&def).await.expect(200);
    // The main workspace holds team A first.
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": a.ws, "fields": {"team": "A"}}),
    )
    .await
    .expect(200);
    let (mut in_main, mut in_labs) = (a.live().await, labs_with_member.live().await);
    let r = c
        .patch_json(
            "/v1/me/profile",
            &json!({"workspace": labs_with_member.ws, "fields": {"team": "B"}}),
        )
        .await;
    r.expect(200);
    // The answer carries the named workspace's value, not the first one's.
    assert_eq!(r.json()["fields"]["team"], "B", "{}", r.json());
    assert_eq!(member_updates(&quiet_jsons(&mut in_labs).await), 1);
    assert_eq!(member_updates(&quiet_jsons(&mut in_main).await), 0);
    // A second write of the same value changes nothing: no event.
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": labs_with_member.ws, "fields": {"team": "B"}}),
    )
    .await
    .expect(200);
    assert_eq!(member_updates(&quiet_jsons(&mut in_labs).await), 0);
    // The main workspace's value is untouched.
    let seen = a
        .get(&a.wpath(&format!("/members/{}/profile", c.user_id)))
        .await
        .expect(200)
        .json();
    assert_eq!(seen["fields"]["team"], "A", "{seen}");
}

#[tokio::test]
async fn a_change_outside_the_fields_is_told_in_every_workspace() {
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let labs_with_member = labs_with_member(&srv, &a, &c).await;
    let (mut in_main, mut in_labs) = (a.live().await, labs_with_member.live().await);
    c.patch_json("/v1/me/profile", &json!({"title": "Lead"}))
        .await
        .expect(200);
    assert_eq!(member_updates(&quiet_jsons(&mut in_main).await), 1);
    assert_eq!(member_updates(&quiet_jsons(&mut in_labs).await), 1);
}

#[tokio::test]
async fn a_person_field_holds_only_a_person_the_writer_may_pick() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.patch_settings(
        &json!({"profile_fields": [{"id": "buddy", "label": "Buddy", "type": "person"}]}),
    )
    .await
    .expect(200);
    let set = |who: String| {
        let c = &c;
        let ws = a.ws.clone();
        async move {
            c.patch_json(
                "/v1/me/profile",
                &json!({"workspace": ws, "fields": {"buddy": who}}),
            )
            .await
        }
    };
    // An active member is fine.
    set(b.user_id.clone()).await.expect(200);
    // A bot is not a person.
    let bot = make_bot(&a, "reader").await;
    set(bot).await.expect_error(400, ErrorCode::InvalidRequest);
    // A deactivated member is not pickable (a value sent back unchanged is not
    // checked again, so the stored one is first moved to someone else).
    set(a.user_id.clone()).await.expect(200);
    a.patch_member(&b.user_id, &json!({"deactivated": true}))
        .await
        .expect(200);
    set(b.user_id.clone())
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.patch_member(&b.user_id, &json!({"deactivated": false}))
        .await
        .expect(200);
    // A guest cannot probe who is a member: someone they share nothing with
    // is refused like a stranger.
    if common::pg::sqlite_only("it edits the SQLite file to make Carol share nothing") {
        return;
    }
    a.patch_member(&c.user_id, &json!({"role": "guest"}))
        .await
        .expect(200);
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute(
        "DELETE FROM conversation_members WHERE user = ?1",
        [&c.user_id],
    )
    .unwrap();
    set(b.user_id.clone())
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    set(c.user_id.clone()).await.expect(200);
}

#[tokio::test]
async fn a_profile_write_needs_a_write_scope() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let body = json!({"title": "Lead"});
    // Personal tokens.
    let (read, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    read.patch_json("/v1/me/profile", &body).await.expect(403);
    let (files, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::FILES]),
    )
    .await;
    files.patch_json("/v1/me/profile", &body).await.expect(403);
    let (write, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    write.patch_json("/v1/me/profile", &body).await.expect(200);
    // Bot tokens.
    let bot = make_bot(&a, "reader").await;
    for scopes in [
        &crate::common::sc::of(&[crate::common::sc::READS])[..],
        &["commands"][..],
        &["subscriptions"][..],
    ] {
        let t = bot_client(&srv, &a, &bot, scopes).await;
        t.patch_json("/v1/me/profile", &body).await.expect(403);
    }
    // An app acting for a member has no way to this call.
    assert!(
        parla_server::auth::user_token::check(
            &"PATCH".parse().unwrap(),
            "/v1/me/profile",
            &format!("chat ws:{} status_write", a.ws),
        )
        .is_err()
    );
}
