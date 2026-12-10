//! The command-line and settings tests split from `lists` (they need the `parla-server`
//! binary or its settings, which live in this crate).
use common::auth::start;
use common::blocks::s;
use common::docs::new_list;
use common::http::Client;
use serde_json::json;
use test_support as common;

#[tokio::test]
async fn the_archive_keeps_edit_rules_and_card_order() {
    if common::pg::sqlite_only("it runs the command line on the SQLite data directory") {
        return;
    }
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a.create_channel("rules", "channel", &[&b.user_id]).await;
    let doc = a
        .wpost(
            "/documents",
            &json!({ "title": "R", "conversation": ch.id }),
        )
        .await
        .expect(201)
        .json();
    a.wput(
        &format!("/documents/{}/access", s(&doc, "id")),
        &json!({ "edit": "list", "editors": [b.user_id], "share_by": "editors" }),
    )
    .await
    .expect(200);
    let (lid, rows) = board_list(&a).await;
    a.wput(
        &format!("/lists/{lid}/views/k"),
        &json!({ "name": "K", "layout": "board", "group_by": "c2" }),
    )
    .await
    .expect(200);
    a.wput(
        &format!("/lists/{lid}/views/k/order"),
        &json!({ "group": "Todo", "rows": [rows[1], rows[0]] }),
    )
    .await
    .expect(200);
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("a");
    let run = |data: &std::path::Path, args: &[&str]| {
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_parla-server"))
            .env_clear()
            .current_dir(data.parent().unwrap())
            .env("PARLA_SERVER_DATA_DIR", data)
            .env("PARLA_SERVER_PUBLIC_URL", "http://127.0.0.1:1")
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    run(srv.dir.path(), &["export", archive.to_str().unwrap()]);
    let dst = work.path().join("dst");
    std::fs::create_dir_all(&dst).unwrap();
    run(&dst, &["import", archive.to_str().unwrap()]);
    let db = rusqlite::Connection::open(dst.join("org.db")).unwrap();
    let n = |q: &str| -> i64 { db.query_row(q, [], |r| r.get(0)).unwrap() };
    assert_eq!(n("SELECT COUNT(*) FROM document_editors"), 1);
    assert_eq!(
        n(
            "SELECT COUNT(*) FROM documents WHERE edit_mode = 'list' AND share_by = 'editors' AND uuid IS NOT NULL"
        ),
        1
    );
    assert_eq!(n("SELECT COUNT(*) FROM list_card_order"), 2);
    assert_eq!(n("SELECT COUNT(*) FROM lists WHERE uuid IS NOT NULL"), 1);
}

async fn board_list(a: &Client) -> (String, Vec<String>) {
    let l = new_list(
        a,
        "Board",
        json!([
            { "name": "Title", "type": "text" },
            { "name": "State", "type": "select", "options": ["Todo", "Doing", "Done"] },
            { "name": "Owner", "type": "person" },
        ]),
    )
    .await;
    let id = s(&l, "id");
    let mut rows = vec![];
    for (t, st) in [("a", "Todo"), ("b", "Todo"), ("c", "Doing"), ("d", "Done")] {
        let r = a
            .wpost(
                &format!("/lists/{id}/rows"),
                &json!({ "cells": { "c1": t, "c2": st } }),
            )
            .await
            .expect(201)
            .json();
        rows.push(s(&r, "id"));
    }
    (id, rows)
}
