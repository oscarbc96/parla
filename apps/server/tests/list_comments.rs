//! Comments on list rows (protocol 9.40.5).

use test_support as common;

use common::auth::*;
use common::auto::{of_kind, quiet_jsons};
use serde_json::{Value, json};

fn sql_one(srv: &common::http::TestServer, q: &str) -> i64 {
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.query_row(q, [], |r| r.get(0)).unwrap()
}

async fn list_with_row(c: &common::http::Client) -> (String, String) {
    let l = c
        .wpost(
            "/lists",
            &json!({"title": "Sprint", "columns": [{"name": "Task", "type": "text"}]}),
        )
        .await;
    l.expect(201);
    let id = l.json()["id"].as_str().unwrap().to_owned();
    let col = l.json()["columns"][0]["id"].as_str().unwrap().to_owned();
    let r = c
        .wpost(
            &format!("/lists/{id}/rows"),
            &json!({"cells": { col: "write docs" }}),
        )
        .await;
    r.expect(201);
    (id, r.json()["id"].as_str().unwrap().to_owned())
}

#[tokio::test]
async fn readers_comment_on_a_list_row_and_the_thread_follows_the_list() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let (id, row) = list_with_row(&b).await;
    b.wpost(
        &format!("/lists/{id}/shares"),
        &json!({ "user": c.user_id, "permission": "read" }),
    )
    .await
    .expect(201);
    let mut b_ev = b.live().await;
    let mut c_ev = c.live().await;
    let mut a_ev = a.live().await;
    let path = format!("/lists/{id}/rows/{row}/comments");

    // A stranger neither reads nor writes; an unknown row is 404.
    a.wget(&path).await.expect(404);
    a.wpost(&path, &json!({ "text": "hi" })).await.expect(404);
    b.wget(&format!("/lists/{id}/rows/row_nope/comments"))
        .await
        .expect(404);

    // A reader comments; the text is validated.
    let r = c.wpost(&path, &json!({ "text": "looks big" })).await;
    r.expect(201);
    let first = r.json();
    let cid = first["id"].as_str().unwrap().to_owned();
    assert_eq!(first["author"], json!(c.user_id));
    assert_eq!(first["row"], json!(row));
    assert_eq!(first["list"], json!(id));
    c.wpost(&path, &json!({ "text": "  " })).await.expect(400);
    c.wpost(&path, &json!({ "text": "x".repeat(4001) }))
        .await
        .expect(400);
    let second = b.wpost(&path, &json!({ "text": "split it" })).await;
    second.expect(201);
    let second_id = second.json()["id"].as_str().unwrap().to_owned();

    // Oldest first, paged.
    let page = c.wget(&format!("{path}?limit=1")).await.expect(200).json();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], json!(cid));
    let cursor = page["next_cursor"].as_str().unwrap().to_owned();
    let page = c
        .wget(&format!("{path}?limit=1&cursor={cursor}"))
        .await
        .expect(200)
        .json();
    assert_eq!(page["items"][0]["id"], json!(second_id));
    assert!(page["next_cursor"].is_null());

    // The row counts its comments.
    let rows = b
        .wget(&format!("/lists/{id}/rows"))
        .await
        .expect(200)
        .json();
    assert_eq!(rows["items"][0]["comment_count"], 2);

    // Only the author edits; the list's author is no moderator.
    b.wpatch(&format!("{path}/{cid}"), &json!({ "text": "mine now" }))
        .await
        .expect(403);
    b.wdelete(&format!("{path}/{cid}")).await.expect(403);
    let r = c
        .wpatch(&format!("{path}/{cid}"), &json!({ "text": "looks huge" }))
        .await;
    r.expect(200);
    assert_eq!(r.json()["text"], "looks huge");
    assert!(r.json()["edited"].as_u64().is_some());
    c.wpatch(&format!("{path}/{cid}"), &json!({ "text": "" }))
        .await
        .expect(400);

    // An admin deletes anyone's comment, even on a list not shared with them.
    a.wdelete(&format!("{path}/{second_id}")).await.expect(204);
    a.wdelete(&format!("{path}/{second_id}")).await.expect(404);
    c.wdelete(&format!("{path}/{cid}")).await.expect(204);
    let rows = b
        .wget(&format!("/lists/{id}/rows"))
        .await
        .expect(200)
        .json();
    assert_eq!(rows["items"][0]["comment_count"], 0);

    // Readers of the list hear about it; others do not.
    let b_frames = quiet_jsons(&mut b_ev).await;
    let kinds: Vec<&str> = of_kind(&b_frames, "list_row_comment")
        .iter()
        .map(|f| f["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        vec!["created", "created", "edited", "deleted", "deleted"]
    );
    assert_eq!(of_kind(&b_frames, "list_row_comment")[0]["row"], json!(row));
    assert!(!of_kind(&quiet_jsons(&mut c_ev).await, "list_row_comment").is_empty());
    assert!(of_kind(&quiet_jsons(&mut a_ev).await, "list_row_comment").is_empty());
}

#[tokio::test]
async fn deleting_a_row_or_its_list_removes_the_comments() {
    if common::pg::sqlite_only("it counts rows through the SQLite file") {
        return;
    }
    let srv = start().await;
    let b = srv.client("bob").await;
    let (id, row) = list_with_row(&b).await;
    let path = format!("/lists/{id}/rows/{row}/comments");
    b.wpost(&path, &json!({ "text": "one" })).await.expect(201);
    b.wpost(&path, &json!({ "text": "two" })).await.expect(201);
    let count = || sql_one(&srv, "SELECT COUNT(*) FROM list_row_comments");
    assert_eq!(count(), 2);
    b.wdelete(&format!("/lists/{id}/rows/{row}"))
        .await
        .expect(204);
    assert_eq!(count(), 0);
    b.wget(&path).await.expect(404);

    let r2 = b
        .wpost(&format!("/lists/{id}/rows"), &json!({"cells": {}}))
        .await;
    r2.expect(201);
    let row2 = r2.json()["id"].as_str().unwrap().to_owned();
    b.wpost(
        &format!("/lists/{id}/rows/{row2}/comments"),
        &json!({ "text": "three" }),
    )
    .await
    .expect(201);
    assert_eq!(count(), 1);
    b.wdelete(&format!("/lists/{id}")).await.expect(204);
    assert_eq!(count(), 0);
}

#[tokio::test]
async fn deleting_someone_elses_row_comment_needs_the_admin_token_scope() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    give_password(&srv, "alice", GOOD_PASSWORD);
    let mut req = auth_req();
    req.scope = "chat".into();
    let code = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    let s = Signed::from(&exchange(&srv, &code["code"], &req.pkce.verifier, &req.redirect).await);
    let narrow = s.client(&srv).await;
    let (id, row) = list_with_row(&b).await;
    let path = format!("/lists/{id}/rows/{row}/comments");
    let r = b.wpost(&path, &json!({ "text": "mine" })).await;
    r.expect(201);
    let cid = r.json()["id"].as_str().unwrap().to_owned();
    let r = narrow.wdelete(&format!("{path}/{cid}")).await;
    assert!(matches!(r.status, 403 | 404), "narrow: {}", r.status);
    let items: Value = b.wget(&path).await.expect(200).json();
    assert_eq!(items["items"].as_array().unwrap().len(), 1);
    a.wdelete(&format!("{path}/{cid}")).await.expect(204);
}
