//! The command-line and settings tests split from `workspaces` (they need the `parla-server`
//! binary or its settings, which live in this crate).

use crate::support::run_cli;
use common::auth::{GOOD_PASSWORD, give_password};
use common::http::{Client, TestServer};
use serde_json::json;
use test_support as common;

#[test]
fn the_command_line_deletes_and_restores_a_workspace() {
    use server_http::store::{OpenOptions, SqlStorage, sql};
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let pw = d.path().join("pw");
    std::fs::write(&pw, "correct horse battery staple\n").unwrap();
    let (code, err) = run_cli(
        &data,
        &[
            "admin",
            "create-owner",
            "--handle",
            "owner",
            "--email",
            "owner@example.org",
            "--password-file",
            pw.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{err}");
    let (owner, main, labs) = {
        let st = SqlStorage::open(data.join("org.db"), OpenOptions::default()).unwrap();
        let owner = sql(&st).find_user_by_login("owner").unwrap().unwrap();
        let main = server_http::store::Storage::list_workspaces(&st).unwrap()[0]
            .id
            .clone();
        let labs = sql(&st)
            .create_workspace_as(&owner.id, true, "Labs")
            .unwrap()
            .value
            .0
            .id;
        (owner.id, main, labs)
    };
    let _ = owner;
    let (code, err) = run_cli(&data, &["admin", "delete-workspace", &labs]);
    assert_eq!(code, 0, "{err}");
    // Not twice, and never the last one.
    assert_ne!(run_cli(&data, &["admin", "delete-workspace", &labs]).0, 0);
    let (code, err) = run_cli(&data, &["admin", "delete-workspace", &main]);
    assert_ne!(code, 0);
    assert!(err.contains("last workspace"), "{err}");
    let (code, err) = run_cli(&data, &["admin", "restore-workspace", &labs]);
    assert_eq!(code, 0, "{err}");
    assert_ne!(run_cli(&data, &["admin", "restore-workspace", &labs]).0, 0);
}

#[tokio::test]
async fn an_export_leaves_a_deleted_workspace_out() {
    if common::pg::sqlite_only("it runs the command line on the SQLite data directory") {
        return;
    }
    let clk = common::convs_people::clock();
    let srv = common::auth::start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let labs = labs_with_bob_only(&srv, &a, &b, &c).await;
    delete_ws(&a, &labs.ws, GOOD_PASSWORD).await.expect(200);
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("a");
    let (code, err) = run_cli(srv.dir.path(), &["export", archive.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    let ws = std::fs::read_to_string(archive.join("workspaces.jsonl")).unwrap();
    assert!(!ws.contains(&labs.ws), "{ws}");
    assert!(ws.contains(&a.ws));
}

async fn delete_ws(c: &Client, ws: &str, password: &str) -> common::http::Resp {
    c.send(
        reqwest::Method::DELETE,
        &format!("/v1/admin/workspaces/{ws}"),
        Some(serde_json::to_vec(&json!({ "password": password })).unwrap()),
    )
    .await
}

/// Labs: alice owns it, carol is a member and bob is in it only.
async fn labs_with_bob_only(srv: &TestServer, a: &Client, b: &Client, c: &Client) -> Client {
    let labs = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Labs"}))
        .await
        .expect(201)
        .json();
    let id = labs["id"].as_str().unwrap().to_owned();
    srv.storage()
        .add_workspace_member(&id, &c.user_id, "member")
        .unwrap();
    srv.storage()
        .add_workspace_member(&id, &b.user_id, "member")
        .unwrap();
    a.wdelete(&format!("/admin/members/{}", b.user_id))
        .await
        .expect(204);
    a.on(&id)
}
