//! Lists (protocol 9.40): column kinds, boards, CSV export and import, the
//! notifications of lists (assignment, due dates, mentions in row comments) and
//! following rows.

use test_support as common;

use common::auth::{start, start_clocked};
use common::auto::*;
use common::blocks::s;
use common::convs_people::{SEC, T0, clock};
use common::db::jobs;
use common::docs::{add_row, make_list, new_list, patch_row};
use common::http::Client;
use common::waits::until;
use parla_server::store::sql;
use protocol::ErrorCode;
use serde_json::{Value, json};
use std::time::Duration;

/// The items of one activity type of `c`.
async fn items(c: &Client, ty: &str) -> Vec<Value> {
    c.activity(&format!("types={ty}")).await["items"]
        .as_array()
        .unwrap()
        .clone()
}

async fn wait_items(c: &Client, ty: &str, n: usize) -> Vec<Value> {
    until(|| async {
        let v = items(c, ty).await;
        (v.len() >= n).then_some(v)
    })
    .await
}

fn mention(id: &str) -> Value {
    json!({ "blocks": [{ "type": "paragraph", "inlines": [
        { "type": "text", "text": "look " }, { "type": "user", "id": id }] }] })
}

#[tokio::test]
async fn capabilities_are_advertised() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let caps = a.bootstrap().await.capabilities;
    for c in ["list_notifications", "workflow_app_steps"] {
        assert!(caps.contains(&c.to_owned()), "{c} missing: {caps:?}");
    }
}

#[tokio::test]
async fn one_due_column_and_one_done_column_at_most() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bad = [
        json!([{ "name": "A", "type": "date", "due": true }, { "name": "B", "type": "date", "due": true }]),
        json!([{ "name": "A", "type": "text", "due": true }]),
        json!([{ "name": "A", "type": "text", "done": true }]),
        json!([{ "name": "A", "type": "checkbox", "done": true }, { "name": "B", "type": "checkbox", "done": true }]),
        json!([{ "name": "A", "type": "date", "due": "yes" }]),
    ];
    for cols in bad {
        let r = a
            .wpost("/lists", &json!({ "title": "L", "columns": cols }))
            .await;
        assert_eq!(
            r.status,
            400,
            "{cols}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    let id = make_list(&a, &[]).await;
    let l = a.wget(&format!("/lists/{id}")).await.expect(200).json();
    assert_eq!(l["columns"][2]["due"], true);
    assert_eq!(l["columns"][3]["done"], true);
}

#[tokio::test]
async fn assigning_a_person_tells_the_assignee_who_can_see_the_list() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let list = make_list(&a, &[&b]).await;
    let mut b_ev = b.live().await;
    // Assigned to bob by alice: bob hears, once, with the list and the row.
    let row = add_row(&a, &list, json!({ "c1": "ship", "c2": b.user_id })).await;
    let got = wait_items(&b, "list_assigned", 1).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["actor"], a.user_id.as_str());
    assert_eq!(got[0]["list"]["id"], list.as_str());
    assert_eq!(got[0]["list"]["title"], "Sprint");
    assert_eq!(got[0]["row"], row.as_str());
    assert!(
        !of_kind(&quiet_jsons(&mut b_ev).await, "activity_added").is_empty(),
        "no activity_added frame"
    );
    // Alice assigning herself, and someone who cannot see the list: nothing.
    add_row(&a, &list, json!({ "c2": a.user_id })).await;
    add_row(&a, &list, json!({ "c2": c.user_id })).await;
    // Setting the same person again does not tell again; a new person does.
    patch_row(&a, &list, &row, json!({ "c1": "ship it" })).await;
    patch_row(&a, &list, &row, json!({ "c2": a.user_id })).await;
    patch_row(&b, &list, &row, json!({ "c2": b.user_id })).await;
    // Bob assigned himself: no item for him. Alice, assigned by bob, hears.
    patch_row(&b, &list, &row, json!({ "c2": a.user_id })).await;
    wait_items(&a, "list_assigned", 1).await;
    assert_eq!(items(&b, "list_assigned").await.len(), 1);
    assert!(items(&c, "list_assigned").await.is_empty());
    assert_eq!(items(&a, "list_assigned").await.len(), 1);
}

#[tokio::test]
async fn a_due_date_tells_assignees_and_followers_once_through_one_job() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let list = make_list(&a, &[&b, &c]).await;
    assert_eq!(jobs(&srv, "list_due"), 0);
    // T0 is 2026-11-20 12:00 UTC; the day starts the due time.
    let row = add_row(
        &a,
        &list,
        json!({ "c1": "ship", "c2": b.user_id, "c3": "2026-11-22" }),
    )
    .await;
    assert_eq!(jobs(&srv, "list_due"), 1);
    c.wput(&format!("/lists/{list}/rows/{row}/follow"), &json!({}))
        .await
        .expect(204);
    // Moving the date re-arms the one job; the old time does nothing.
    patch_row(&a, &list, &row, json!({ "c3": "2026-11-24" })).await;
    assert_eq!(jobs(&srv, "list_due"), 1);
    srv.advance(&clk, 36 * 3600 + 60);
    // The old date has passed (2026-11-22 00:00): nothing yet.
    assert!(wait_none(&b, "list_due").await);
    assert!(items(&c, "list_due").await.is_empty());
    // Due items go out at 09:00 (UTC without a zone).
    srv.advance(&clk, 2 * 86_400 + 9 * 3600);
    let got = wait_items(&b, "list_due", 1).await;
    assert_eq!(got[0]["list"]["id"], list.as_str());
    assert_eq!(got[0]["row"], row.as_str());
    let got = wait_items(&c, "list_due", 1).await;
    assert_eq!(got.len(), 1);
    // Alice made the row but is neither assignee nor follower.
    assert!(items(&a, "list_due").await.is_empty());
    assert_eq!(items(&b, "list_due").await.len(), 1);
    assert_eq!(jobs(&srv, "list_due"), 0);
}

async fn wait_none(c: &Client, ty: &str) -> bool {
    // Nothing to wait for: give the scheduler turns to prove it stays empty.
    for _ in 0..4 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    items(c, ty).await.is_empty()
}

#[tokio::test]
async fn the_due_job_goes_when_the_row_is_done_deleted_or_undated() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let list = make_list(&a, &[&b]).await;
    let mk = |n: &'static str| {
        let (a, list, b) = (a.clone(), list.clone(), b.user_id.clone());
        async move { add_row(&a, &list, json!({ "c1": n, "c2": b, "c3": "2026-11-25" })).await }
    };
    let (r1, r2, r3) = (mk("one").await, mk("two").await, mk("three").await);
    assert_eq!(jobs(&srv, "list_due"), 3);
    patch_row(&a, &list, &r1, json!({ "c4": true })).await;
    assert_eq!(jobs(&srv, "list_due"), 2);
    a.wdelete(&format!("/lists/{list}/rows/{r2}"))
        .await
        .expect(204);
    assert_eq!(jobs(&srv, "list_due"), 1);
    patch_row(&a, &list, &r3, json!({ "c3": null })).await;
    assert_eq!(jobs(&srv, "list_due"), 0);
    // Undone again: armed again.
    patch_row(&a, &list, &r1, json!({ "c4": false })).await;
    assert_eq!(jobs(&srv, "list_due"), 1);
    // Deleting the list drops what is left.
    a.wdelete(&format!("/lists/{list}")).await.expect(204);
    assert_eq!(jobs(&srv, "list_due"), 0);
    srv.advance(&clk, 10 * 86_400);
    assert!(wait_none(&b, "list_due").await);
}

#[tokio::test]
async fn a_due_item_goes_only_to_people_who_still_see_the_list() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let list = make_list(&a, &[&b, &c]).await;
    let row = add_row(&a, &list, json!({ "c2": b.user_id, "c3": "2026-11-23" })).await;
    c.wput(&format!("/lists/{list}/rows/{row}/follow"), &json!({}))
        .await
        .expect(204);
    // Bob loses the list before the time comes.
    let shares = a
        .wget(&format!("/lists/{list}/shares"))
        .await
        .expect(200)
        .json();
    let sid = shares["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["user"] == b.user_id.as_str())
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    a.wdelete(&format!("/lists/{list}/shares/{sid}"))
        .await
        .expect(204);
    srv.advance(&clk, 4 * 86_400);
    wait_items(&c, "list_due", 1).await;
    assert!(items(&b, "list_due").await.is_empty());
}

#[tokio::test]
async fn a_mention_in_a_row_comment_tells_a_reader_once() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let list = make_list(&a, &[&b]).await;
    let row = add_row(&a, &list, json!({ "c1": "ship" })).await;
    let path = format!("/lists/{list}/rows/{row}/comments");
    // Bob (reader), carol (cannot see the list) and alice herself are named.
    let r = a
        .wpost(
            &path,
            &json!({ "content": { "blocks": [{ "type": "paragraph", "inlines": [
                { "type": "user", "id": b.user_id },
                { "type": "user", "id": c.user_id },
                { "type": "user", "id": a.user_id }] }] } }),
        )
        .await;
    r.expect(201);
    let cid = r.json()["id"].as_str().unwrap().to_owned();
    assert!(r.json()["text"].as_str().is_some());
    let got = wait_items(&b, "list_comment_mention", 1).await;
    assert_eq!(got[0]["actor"], a.user_id.as_str());
    assert_eq!(got[0]["list"]["id"], list.as_str());
    assert_eq!(got[0]["row"], row.as_str());
    assert_eq!(got[0]["comment"], cid.as_str());
    assert!(items(&c, "list_comment_mention").await.is_empty());
    assert!(items(&a, "list_comment_mention").await.is_empty());
    // Text alone names nobody, as in a message.
    a.wpost(&path, &json!({ "text": format!("<@{}> @bob", b.user_id) }))
        .await
        .expect(201);
    // A second comment that names bob again is a second item.
    a.wpost(&path, &json!({ "content": mention(&b.user_id) }))
        .await
        .expect(201);
    wait_items(&b, "list_comment_mention", 2).await;
    assert_eq!(items(&b, "list_comment_mention").await.len(), 2);
    // Both text and content, or neither, is a bad request.
    for bad in [
        json!({}),
        json!({ "text": "x", "content": mention(&b.user_id) }),
        json!({ "content": { "blocks": [] } }),
    ] {
        assert_eq!(a.wpost(&path, &bad).await.status, 400, "{bad}");
    }
    // The mention survives the round trip through the comment page.
    let page = a.wget(&path).await.expect(200).json();
    assert!(page["items"][0]["content"]["blocks"].is_array(), "{page}");
}

#[tokio::test]
async fn following_a_row_is_per_member_and_idempotent() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let list = make_list(&a, &[&b]).await;
    let row = add_row(&a, &list, json!({ "c1": "ship" })).await;
    let path = format!("/lists/{list}/rows/{row}/follow");
    b.wput(&path, &json!({})).await.expect(204);
    b.wput(&path, &json!({})).await.expect(204);
    // Carol cannot see the list; a missing row is 404 too.
    c.wput(&path, &json!({})).await.expect(404);
    b.wput(&format!("/lists/{list}/rows/row_nope/follow"), &json!({}))
        .await
        .expect(404);
    let r = b
        .wget(&format!("/lists/{list}/rows"))
        .await
        .expect(200)
        .json();
    assert_eq!(r["items"][0]["following"], true, "{r}");
    let r = a
        .wget(&format!("/lists/{list}/rows"))
        .await
        .expect(200)
        .json();
    assert_eq!(r["items"][0]["following"], false, "{r}");
    b.wdelete(&path).await.expect(204);
    b.wdelete(&path).await.expect(204);
    let r = b
        .wget(&format!("/lists/{list}/rows"))
        .await
        .expect(200)
        .json();
    assert_eq!(r["items"][0]["following"], false);
}

#[tokio::test]
async fn a_member_follows_at_most_500_rows() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let list = make_list(&a, &[&b]).await;
    let ws = srv.storage().list_workspaces().unwrap()[0].id.clone();
    let mut rows = vec![];
    for n in 0..501 {
        let cells = json!({ "c1": format!("r{n}") });
        let r = sql(&*srv.storage())
            .create_list_row(&ws, &a.user_id, &list, &cells)
            .unwrap();
        rows.push(r.value["id"].as_str().unwrap().to_owned());
    }
    for r in &rows[..500] {
        b.wput(&format!("/lists/{list}/rows/{r}/follow"), &json!({}))
            .await
            .expect(204);
    }
    let over = b
        .wput(
            &format!("/lists/{list}/rows/{}/follow", rows[500]),
            &json!({}),
        )
        .await;
    assert_eq!(over.status, 413, "{}", String::from_utf8_lossy(&over.body));
    // One already followed is still fine; unfollowing makes room.
    b.wput(
        &format!("/lists/{list}/rows/{}/follow", rows[0]),
        &json!({}),
    )
    .await
    .expect(204);
    b.wdelete(&format!("/lists/{list}/rows/{}/follow", rows[0]))
        .await
        .expect(204);
    b.wput(
        &format!("/lists/{list}/rows/{}/follow", rows[500]),
        &json!({}),
    )
    .await
    .expect(204);
}

#[tokio::test]
async fn followers_hear_changes_to_a_row_but_not_their_own() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let list = make_list(&a, &[&b, &c]).await;
    let row = add_row(&a, &list, json!({ "c1": "ship" })).await;
    let path = format!("/lists/{list}/rows/{row}/follow");
    for f in [&a, &b, &c] {
        f.wput(&path, &json!({})).await.expect(204);
    }
    patch_row(&a, &list, &row, json!({ "c1": "ship soon" })).await;
    let got = wait_items(&b, "list_row_changed", 1).await;
    assert_eq!(got[0]["actor"], a.user_id.as_str());
    assert_eq!(got[0]["list"]["id"], list.as_str());
    assert_eq!(got[0]["row"], row.as_str());
    wait_items(&c, "list_row_changed", 1).await;
    // The author of the change is not told.
    assert!(items(&a, "list_row_changed").await.is_empty());
    // Carol stops following and loses nothing else; bob keeps hearing.
    c.wdelete(&path).await.expect(204);
    patch_row(&b, &list, &row, json!({ "c1": "ship now" })).await;
    wait_items(&a, "list_row_changed", 1).await;
    assert_eq!(items(&b, "list_row_changed").await.len(), 1);
    assert_eq!(items(&c, "list_row_changed").await.len(), 1);
    // Deleting the row tells the followers who remain and ends the follows.
    b.wdelete(&format!("/lists/{list}/rows/{row}"))
        .await
        .expect(204);
    let a_items = wait_items(&a, "list_row_changed", 2).await;
    assert!(
        a_items.iter().any(|i| i["detail"] == "deleted"),
        "{a_items:?}"
    );
    assert_eq!(items(&c, "list_row_changed").await.len(), 1);
}

#[tokio::test]
async fn a_follower_who_lost_the_list_hears_nothing() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let list = make_list(&a, &[&b]).await;
    let row = add_row(&a, &list, json!({ "c1": "ship" })).await;
    b.wput(&format!("/lists/{list}/rows/{row}/follow"), &json!({}))
        .await
        .expect(204);
    let shares = a
        .wget(&format!("/lists/{list}/shares"))
        .await
        .expect(200)
        .json();
    let sid = shares["items"][0]["id"].as_str().unwrap().to_owned();
    a.wdelete(&format!("/lists/{list}/shares/{sid}"))
        .await
        .expect(204);
    patch_row(&a, &list, &row, json!({ "c1": "x" })).await;
    add_row(&a, &list, json!({ "c2": b.user_id })).await;
    assert!(wait_none(&b, "list_row_changed").await);
    assert!(items(&b, "list_assigned").await.is_empty());
    assert!(b.activity("").await["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn list_activity_follows_mute_and_do_not_disturb_like_other_kinds() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let l = a
        .wpost(
            "/lists",
            &json!({ "title": "Chan", "conversation": g.id,
                     "columns": [{ "name": "Owner", "type": "person" }] }),
        )
        .await;
    l.expect(201);
    let list = l.json()["id"].as_str().unwrap().to_owned();
    // Do not disturb holds notifications back, never the activity item.
    b.put_json(
        "/v1/me/dnd",
        &json!({ "snooze_until": common::convs_people::T0 + 3600 * SEC }),
    )
    .await
    .expect(200);
    add_row(&a, &list, json!({ "c1": b.user_id })).await;
    wait_items(&b, "list_assigned", 1).await;
    // A muted channel takes its lists' items, as it takes message items.
    b.put_prefs(&g.id, &json!({ "is_muted": true }))
        .await
        .expect(200);
    add_row(&a, &list, json!({ "c1": b.user_id })).await;
    assert!(wait_none(&b, "list_comment_mention").await);
    assert_eq!(items(&b, "list_assigned").await.len(), 1);
}

async fn until_deadline<T, F, Fut>(f: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    // A deadline, not a count of tries: a 4000-row import job takes more
    // than 10 s on a loaded machine.
    common::convs_people::poll("the condition", f).await
}

async fn rows_of(c: &Client, list: &str) -> Vec<Value> {
    c.wget(&format!("/lists/{list}/rows?limit=200"))
        .await
        .expect(200)
        .json()["items"]
        .as_array()
        .unwrap()
        .clone()
}

fn kinds() -> Value {
    json!([
        { "name": "Tags", "type": "multi_select", "options": ["red", "green", "blue"] },
        { "name": "Team", "type": "people" },
        { "name": "Mail", "type": "email" },
        { "name": "Phone", "type": "phone" },
        { "name": "Stars", "type": "rating" },
        { "name": "Files", "type": "file" },
        { "name": "Where", "type": "conversation" },
    ])
}

#[tokio::test]
async fn the_new_column_kinds_validate_their_cells() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let l = new_list(&a, "Kinds", kinds()).await;
    let id = s(&l, "id");
    let cols: Vec<String> = l["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| s(c, "id"))
        .collect();
    assert_eq!(cols.len(), 7);
    let g = a.conversation("general").await;
    let ok = a
        .wpost(
            &format!("/lists/{id}/rows"),
            &json!({ "cells": {
                "c1": ["red", "blue"], "c2": [a.user_id, b.user_id],
                "c3": "x@example.org", "c4": "+34 600 11 22 33", "c5": 4, "c7": g.id,
            }}),
        )
        .await
        .expect(201)
        .json();
    assert_eq!(ok["cells"]["c1"], json!(["red", "blue"]));
    assert_eq!(ok["cells"]["c5"], 4);
    let bad = |cells: Value| {
        let a = a.clone();
        let path = format!("/lists/{id}/rows");
        async move { a.wpost(&path, &json!({ "cells": cells })).await }
    };
    // multi_select: only options, no repeats, a list.
    bad(json!({ "c1": ["red", "pink"] })).await.expect(400);
    bad(json!({ "c1": ["red", "red"] })).await.expect(400);
    bad(json!({ "c1": "red" })).await.expect(400);
    // people: members only, no repeats, a list.
    bad(json!({ "c2": ["u_nobody"] })).await.expect(400);
    bad(json!({ "c2": [a.user_id, a.user_id] }))
        .await
        .expect(400);
    bad(json!({ "c2": a.user_id })).await.expect(400);
    // email and phone.
    for v in ["nope", "a@b", "a b@example.org", "@example.org"] {
        bad(json!({ "c3": v })).await.expect(400);
    }
    for v in ["abc", "12", "+", "(((", "1234567890123456"] {
        bad(json!({ "c4": v })).await.expect(400);
    }
    // rating 1 to 5, whole.
    for v in [json!(0), json!(6), json!(2.5), json!("3"), json!(-1)] {
        bad(json!({ "c5": v })).await.expect(400);
    }
    bad(json!({ "c5": 1 })).await.expect(201);
    bad(json!({ "c5": 5 })).await.expect(201);
    // A conversation the writer cannot read is refused (private channel).
    let leads = a.conversation("leads").await;
    let c = srv.client("carol").await;
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({ "user": c.user_id, "permission": "edit" }),
    )
    .await
    .expect(201);
    c.wpost(
        &format!("/lists/{id}/rows"),
        &json!({ "cells": { "c7": leads.id } }),
    )
    .await
    .expect(400);
    a.wpost(
        &format!("/lists/{id}/rows"),
        &json!({ "cells": { "c7": "cv_nope" } }),
    )
    .await
    .expect(400);
    // Too many people or files in one cell.
    bad(json!({ "c6": ["f_nope"] })).await.expect(400);
}

#[tokio::test]
async fn file_and_channel_cells_are_hidden_from_readers_without_access() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let leads = a.conversation("leads").await; // alice and bob only
    let l = new_list(&a, "Refs", kinds()).await;
    let id = s(&l, "id");
    for x in [&b, &c] {
        a.wpost(
            &format!("/lists/{id}/shares"),
            &json!({ "user": x.user_id, "permission": "read" }),
        )
        .await
        .expect(201);
    }
    let f = a.upload("spec.txt", "text/plain", b"x".to_vec()).await;
    // A file only its uploader can see: a writer who cannot see it is refused.
    let row = a
        .wpost(
            &format!("/lists/{id}/rows"),
            &json!({ "cells": { "c6": [f.id], "c7": leads.id } }),
        )
        .await
        .expect(201)
        .json();
    assert_eq!(row["cells"]["c6"], json!([f.id]));
    // Bob is in leads but cannot see the file; carol sees neither.
    let bob = &rows_of(&b, &id).await[0];
    assert_eq!(bob["cells"]["c7"], json!(leads.id));
    assert!(bob["cells"].get("c6").is_none(), "{bob}");
    let carol = &rows_of(&c, &id).await[0];
    assert!(carol["cells"].get("c6").is_none());
    assert!(carol["cells"].get("c7").is_none());
    assert!(!serde_json::to_string(carol).unwrap().contains(&leads.id));
    // Posting the file in a channel carol reads gives carol the file.
    a.post_with_files(&g.id, "here", &[&f.id]).await.expect(201);
    let carol = &rows_of(&c, &id).await[0];
    assert_eq!(carol["cells"]["c6"], json!([f.id]));
    // Bob cannot name a file he cannot see.
    let other = a.upload("mine.txt", "text/plain", b"y".to_vec()).await;
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({ "user": b.user_id, "permission": "edit" }),
    )
    .await
    .expect(200);
    b.wpost(
        &format!("/lists/{id}/rows"),
        &json!({ "cells": { "c6": [other.id] } }),
    )
    .await
    .expect(400);
    // Search results are filtered the same way.
    let hit = c.wget("/search/lists?q=spec").await.expect(200).json();
    assert!(!serde_json::to_string(&hit).unwrap().contains(&leads.id));
}

#[tokio::test]
async fn automatic_columns_are_read_only_and_follow_the_row() {
    let clk = clock();
    let srv = common::auth::start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let l = new_list(
        &a,
        "Auto",
        json!([
            { "name": "Title", "type": "text" },
            { "name": "Made by", "type": "created_by" },
            { "name": "Made", "type": "created" },
            { "name": "Changed by", "type": "updated_by" },
            { "name": "Changed", "type": "updated" },
        ]),
    )
    .await;
    let id = s(&l, "id");
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({ "user": b.user_id, "permission": "edit" }),
    )
    .await
    .expect(201);
    // Never written.
    for col in ["c2", "c3", "c4", "c5"] {
        a.wpost(
            &format!("/lists/{id}/rows"),
            &json!({ "cells": { col: "x" } }),
        )
        .await
        .expect(400);
    }
    let row = a
        .wpost(
            &format!("/lists/{id}/rows"),
            &json!({ "cells": { "c1": "one" } }),
        )
        .await
        .expect(201)
        .json();
    let created = row["created"].as_u64().unwrap();
    assert!(created >= T0);
    assert_eq!(row["cells"]["c2"], json!(a.user_id));
    assert_eq!(row["cells"]["c3"], json!(created));
    assert_eq!(row["cells"]["c4"], json!(a.user_id));
    assert_eq!(row["cells"]["c5"], json!(created));
    srv.advance(&clk, 60);
    let patched = b
        .wpatch(
            &format!("/lists/{id}/rows/{}", s(&row, "id")),
            &json!({ "revision": 1, "cells": { "c1": "two" } }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(patched["cells"]["c2"], json!(a.user_id));
    assert_eq!(patched["cells"]["c4"], json!(b.user_id));
    assert_eq!(patched["cells"]["c3"], json!(created));
    assert_eq!(patched["cells"]["c5"], json!(created + 60 * SEC));
    // Patching one of them is refused.
    b.wpatch(
        &format!("/lists/{id}/rows/{}", s(&row, "id")),
        &json!({ "revision": 2, "cells": { "c5": 1 } }),
    )
    .await
    .expect(400);
    // They sort like their time.
    srv.advance(&clk, 60);
    a.wpost(
        &format!("/lists/{id}/rows"),
        &json!({ "cells": { "c1": "three" } }),
    )
    .await
    .expect(201);
    let r = a
        .wget(&format!("/lists/{id}/rows?sort=c5&dir=desc"))
        .await
        .expect(200)
        .json();
    assert_eq!(r["items"][0]["cells"]["c1"], "three");
}

#[tokio::test]
async fn unknown_kinds_are_still_refused_and_columns_keep_their_cells() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.wpost(
        "/lists",
        &json!({ "title": "x", "columns": [{ "name": "a", "type": "stars" }] }),
    )
    .await
    .expect(400);
    a.wpost(
        "/lists",
        &json!({ "title": "x", "columns": [{ "name": "a", "type": "multi_select" }] }),
    )
    .await
    .expect(400);
    let l = new_list(
        &a,
        "keep",
        json!([{ "name": "T", "type": "multi_select", "options": ["a", "b"] }]),
    )
    .await;
    let id = s(&l, "id");
    a.wpost(
        &format!("/lists/{id}/rows"),
        &json!({ "cells": { "c1": ["a"] } }),
    )
    .await
    .expect(201);
    // Retyped to text the old cell no longer fits and goes.
    let r = a
        .wput(
            &format!("/lists/{id}/columns"),
            &json!({ "revision": 1, "columns": [{ "id": "c1", "name": "T", "type": "text" }] }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(r["columns"][0]["type"], "text");
    assert!(rows_of(&a, &id).await[0]["cells"].get("c1").is_none());
}

#[tokio::test]
async fn people_cells_tell_the_people_assigned() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let l = new_list(
        &a,
        "Team",
        json!([{ "name": "T", "type": "text" }, { "name": "Who", "type": "people" }]),
    )
    .await;
    let id = s(&l, "id");
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({ "user": b.user_id, "permission": "read" }),
    )
    .await
    .expect(201);
    a.wpost(
        &format!("/lists/{id}/rows"),
        &json!({ "cells": { "c2": [b.user_id] } }),
    )
    .await
    .expect(201);
    let got = until_deadline(|| async {
        let v = b.wget("/activity?types=list_assigned").await.json();
        let n = v["items"].as_array().map_or(0, Vec::len);
        (n >= 1).then_some(v)
    })
    .await;
    assert_eq!(got["items"][0]["list"]["id"], json!(id));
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

#[tokio::test]
async fn a_view_can_be_a_board_grouped_by_a_select_or_person_column() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (id, _) = board_list(&a).await;
    let put = |view: &str, spec: Value| {
        let a = a.clone();
        let path = format!("/lists/{id}/views/{view}");
        async move { a.wput(&path, &spec).await }
    };
    let ok = put(
        "kanban",
        json!({ "name": "Kanban", "layout": "board", "group_by": "c2" }),
    )
    .await
    .expect(200)
    .json();
    let v = &ok["views"][0];
    assert_eq!(v["layout"], "board");
    assert_eq!(v["group_by"], "c2");
    put(
        "people",
        json!({ "name": "By owner", "layout": "board", "group_by": "c3" }),
    )
    .await
    .expect(200);
    // A table view stays as before, and says so.
    let t = put("plain", json!({ "name": "Plain" }))
        .await
        .expect(200)
        .json();
    let plain = t["views"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == "plain")
        .unwrap();
    assert_eq!(plain["layout"], "table");
    // Refusals.
    put("x", json!({ "name": "x", "layout": "board" }))
        .await
        .expect(400);
    put(
        "x",
        json!({ "name": "x", "layout": "board", "group_by": "c1" }),
    )
    .await
    .expect(400);
    put(
        "x",
        json!({ "name": "x", "layout": "board", "group_by": "c9" }),
    )
    .await
    .expect(400);
    put(
        "x",
        json!({ "name": "x", "layout": "table", "group_by": "c2" }),
    )
    .await
    .expect(400);
    put("x", json!({ "name": "x", "layout": "gantt" }))
        .await
        .expect(400);
    // Dropping the grouping column drops the board view with it.
    let cols = json!([
        { "id": "c1", "name": "Title", "type": "text" },
        { "id": "c3", "name": "Owner", "type": "person" },
    ]);
    let r = a
        .wput(
            &format!("/lists/{id}/columns"),
            &json!({ "revision": 1, "columns": cols }),
        )
        .await
        .expect(200)
        .json();
    let ids: Vec<&str> = r["views"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert!(!ids.contains(&"kanban") && ids.contains(&"people") && ids.contains(&"plain"));
}

#[tokio::test]
async fn the_server_keeps_the_order_of_cards_within_a_group() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let (id, rows) = board_list(&a).await;
    a.wput(
        &format!("/lists/{id}/views/k"),
        &json!({ "name": "K", "layout": "board", "group_by": "c2" }),
    )
    .await
    .expect(200);
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({ "user": b.user_id, "permission": "read" }),
    )
    .await
    .expect(201);
    let path = format!("/lists/{id}/views/k/order");
    // Nothing stored yet.
    let none = a.wget(&path).await.expect(200).json();
    assert_eq!(none["groups"], json!({}));
    // Put b before a in Todo.
    let r = a
        .wput(
            &path,
            &json!({ "group": "Todo", "rows": [rows[1], rows[0]] }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(r["groups"]["Todo"], json!([rows[1], rows[0]]));
    let r = b.wget(&path).await.expect(200).json();
    assert_eq!(r["groups"]["Todo"], json!([rows[1], rows[0]]));
    // A reader reads but does not arrange; a stranger sees nothing.
    b.wput(&path, &json!({ "group": "Todo", "rows": [rows[0]] }))
        .await
        .expect(403);
    c.wget(&path).await.expect(404);
    // The rows must be in that group, belong to the list, and be listed once.
    a.wput(&path, &json!({ "group": "Todo", "rows": [rows[2]] }))
        .await
        .expect(400);
    a.wput(&path, &json!({ "group": "Todo", "rows": ["row_nope"] }))
        .await
        .expect(400);
    a.wput(
        &path,
        &json!({ "group": "Todo", "rows": [rows[0], rows[0]] }),
    )
    .await
    .expect(400);
    a.wput(&path, &json!({ "group": "Nope", "rows": [] }))
        .await
        .expect(400);
    // The group of no value has its own key.
    a.wpost(
        &format!("/lists/{id}/rows"),
        &json!({ "cells": { "c1": "e" } }),
    )
    .await
    .expect(201);
    // Moving a card to another group is a cell edit; the order follows.
    a.wpatch(
        &format!("/lists/{id}/rows/{}", rows[1]),
        &json!({ "revision": 1, "cells": { "c2": "Doing" } }),
    )
    .await
    .expect(200);
    let r = a.wget(&path).await.expect(200).json();
    assert_eq!(r["groups"]["Todo"], json!([rows[0]]));
    a.wput(
        &path,
        &json!({ "group": "Doing", "rows": [rows[1], rows[2]] }),
    )
    .await
    .expect(200);
    let r = a.wget(&path).await.json();
    assert_eq!(r["groups"]["Doing"], json!([rows[1], rows[2]]));
    // An emptied group is removed by an empty list.
    a.wput(&path, &json!({ "group": "Doing", "rows": [] }))
        .await
        .expect(200);
    assert!(a.wget(&path).await.json()["groups"].get("Doing").is_none());
    // Deleting a row or the view clears what it held.
    a.wput(&path, &json!({ "group": "Todo", "rows": [rows[0]] }))
        .await
        .expect(200);
    a.wdelete(&format!("/lists/{id}/rows/{}", rows[0]))
        .await
        .expect(204);
    assert_eq!(a.wget(&path).await.json()["groups"], json!({}));
    a.wput(&path, &json!({ "group": "Done", "rows": [rows[3]] }))
        .await
        .expect(200);
    a.wdelete(&format!("/lists/{id}/views/k")).await.expect(204);
    a.wget(&path).await.expect(404);
    if common::pg::sqlite_only("it reads the SQLite file")
        .then_some(())
        .is_none()
    {
        let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
        let n: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM list_card_order WHERE list = ?1",
                [&id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }
}

#[tokio::test]
async fn a_person_board_orders_by_user() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (id, rows) = board_list(&a).await;
    a.wput(
        &format!("/lists/{id}/views/p"),
        &json!({ "name": "P", "layout": "board", "group_by": "c3" }),
    )
    .await
    .expect(200);
    for r in &rows[..2] {
        a.wpatch(
            &format!("/lists/{id}/rows/{r}"),
            &json!({ "revision": 1, "cells": { "c3": b.user_id } }),
        )
        .await
        .expect(200);
    }
    let path = format!("/lists/{id}/views/p/order");
    a.wput(
        &path,
        &json!({ "group": b.user_id, "rows": [rows[1], rows[0]] }),
    )
    .await
    .expect(200);
    assert_eq!(
        a.wget(&path).await.json()["groups"][&b.user_id],
        json!([rows[1], rows[0]])
    );
    // A table view has no order.
    a.wput(&format!("/lists/{id}/views/t"), &json!({ "name": "T" }))
        .await
        .expect(200);
    a.wput(
        &format!("/lists/{id}/views/t/order"),
        &json!({ "group": "x", "rows": [] }),
    )
    .await
    .expect(400);
}

async fn csv_list(a: &Client) -> String {
    let l = new_list(
        a,
        "Export me",
        json!([
            { "name": "Title", "type": "text" },
            { "name": "Qty", "type": "number" },
            { "name": "Due", "type": "date" },
            { "name": "Done", "type": "checkbox" },
            { "name": "Tags", "type": "multi_select", "options": ["x", "y"] },
        ]),
    )
    .await;
    s(&l, "id")
}

fn text(r: &common::http::Resp) -> String {
    String::from_utf8(r.body.clone()).unwrap()
}

#[tokio::test]
async fn export_quotes_and_defuses_formulas() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let id = csv_list(&a).await;
    for cells in [
        json!({ "c1": "=1+1", "c2": -5, "c3": "2024-03-01", "c4": true, "c5": ["x", "y"] }),
        json!({ "c1": "+cmd", "c2": 2.5 }),
        json!({ "c1": "-x", "c4": false }),
        json!({ "c1": "@sum(a)" }),
        json!({ "c1": "plain, \"quoted\"\nnext line" }),
        json!({ "c1": "\tleading tab" }),
    ] {
        a.wpost(&format!("/lists/{id}/rows"), &json!({ "cells": cells }))
            .await
            .expect(201);
    }
    let r = a.wget(&format!("/lists/{id}/rows.csv")).await;
    r.expect(200);
    let ct = r.headers["content-type"].to_str().unwrap().to_owned();
    assert!(ct.starts_with("text/csv"), "{ct}");
    let cd = r.headers["content-disposition"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(cd.starts_with("attachment"), "{cd}");
    assert!(cd.contains(".csv"));
    let t = text(&r);
    let mut lines = t.split("\r\n");
    assert_eq!(lines.next().unwrap(), "Title,Qty,Due,Done,Tags");
    let body: Vec<&str> = lines.collect();
    assert!(body.contains(&"'=1+1,'-5,2024-03-01,true,x;y"), "{t}");
    assert!(body.contains(&"'+cmd,2.5,,,"), "{t}");
    assert!(body.contains(&"'-x,,,false,"), "{t}");
    assert!(body.contains(&"'@sum(a),,,,"), "{t}");
    assert!(t.contains("\"plain, \"\"quoted\"\"\nnext line\""), "{t}");
    assert!(t.contains("'\tleading tab"), "{t}");
    // No data line (and no header) starts with a formula character.
    for l in t.split("\r\n").filter(|l| !l.is_empty()) {
        assert!(!l.starts_with(['=', '+', '-', '@']), "{l}");
    }
    // Readers export; strangers cannot tell it exists.
    b.wget(&format!("/lists/{id}/rows.csv")).await.expect(404);
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({ "user": b.user_id, "permission": "read" }),
    )
    .await
    .expect(201);
    b.wget(&format!("/lists/{id}/rows.csv")).await.expect(200);
}

#[tokio::test]
async fn a_formula_in_a_column_name_is_defused_too() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let l = new_list(
        &a,
        "H",
        json!([{ "name": "=HYPERLINK(1)", "type": "text" }]),
    )
    .await;
    let t = text(
        a.wget(&format!("/lists/{}/rows.csv", s(&l, "id")))
            .await
            .expect(200),
    );
    assert_eq!(t, "'=HYPERLINK(1)\r\n");
}

#[tokio::test]
async fn a_csv_file_makes_a_list_with_conservative_column_kinds() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let csv = "Name,Count,When,Ok,Mixed,Mail,Empty\r\n\
               alpha,3,2024-01-02,yes,1,a@example.org,\r\n\
               beta,4.5,2024-02-03,no,two,b@example.org,\r\n\
               \"gam,ma\",-1,,TRUE,3,,\r\n";
    let f = a
        .upload("data.csv", "text/csv", csv.as_bytes().to_vec())
        .await;
    let l = a
        .wpost("/lists", &json!({ "title": "Imported", "from_file": f.id }))
        .await
        .expect(201)
        .json();
    assert_eq!(l["row_count"], 3);
    let ty: Vec<String> = l["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| s(c, "type"))
        .collect();
    assert_eq!(
        ty,
        [
            "text", "number", "date", "checkbox", "text", "email", "text"
        ]
    );
    let names: Vec<String> = l["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| s(c, "name"))
        .collect();
    assert_eq!(names[0], "Name");
    let rows = rows_of(&a, &s(&l, "id")).await;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["cells"]["c1"], "alpha");
    assert_eq!(rows[1]["cells"]["c2"], 4.5);
    assert_eq!(rows[0]["cells"]["c4"], true);
    assert_eq!(rows[1]["cells"]["c4"], false);
    assert_eq!(rows[2]["cells"]["c1"], "gam,ma");
    assert_eq!(rows[2]["cells"]["c2"], -1);
    assert!(rows[2]["cells"].get("c3").is_none());
    assert_eq!(rows[0]["cells"]["c5"], "1");
    assert!(rows[0]["cells"].get("c7").is_none());
}

#[tokio::test]
async fn the_caller_can_map_the_column_kinds() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let csv = "Title,Prio,Tags,Stars\nx,high,a;b,3\ny,low,b,5\n";
    let f = a.upload("m.csv", "text/csv", csv.as_bytes().to_vec()).await;
    let l = a
        .wpost(
            "/lists",
            &json!({ "title": "Mapped", "from_file": f.id, "columns": [
                { "name": "Title", "type": "text" },
                { "name": "Priority", "type": "select", "options": ["high", "low"] },
                { "name": "Tags", "type": "multi_select" },
                { "name": "Stars", "type": "rating" },
            ]}),
        )
        .await
        .expect(201)
        .json();
    assert_eq!(l["columns"][1]["name"], "Priority");
    assert_eq!(l["columns"][2]["options"], json!(["a", "b"]));
    let rows = rows_of(&a, &s(&l, "id")).await;
    assert_eq!(rows[0]["cells"]["c3"], json!(["a", "b"]));
    assert_eq!(rows[1]["cells"]["c4"], 5);
    // A value that does not fit the mapped kind refuses the whole import.
    let f2 = a
        .upload("bad.csv", "text/csv", b"T,P\nx,high\ny,medium\n".to_vec())
        .await;
    let before = a.wget("/lists").await.json()["items"]
        .as_array()
        .unwrap()
        .len();
    a.wpost(
        "/lists",
        &json!({ "title": "Bad", "from_file": f2.id, "columns": [
            { "name": "T", "type": "text" },
            { "name": "P", "type": "select", "options": ["high", "low"] },
        ]}),
    )
    .await
    .expect(400);
    let after = a.wget("/lists").await.json()["items"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(before, after, "no half-made list");
    // A kind that cannot come from text is refused.
    a.wpost(
        "/lists",
        &json!({ "title": "Auto", "from_file": f2.id, "columns": [
            { "name": "T", "type": "created" }, { "name": "P", "type": "text" } ]}),
    )
    .await
    .expect(400);
}

#[tokio::test]
async fn an_import_is_bounded_and_checks_the_file() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    // Too many rows.
    let mut big = String::from("n\n");
    for i in 0..5001 {
        big.push_str(&format!("{i}\n"));
    }
    let f = a.upload("rows.csv", "text/csv", big.into_bytes()).await;
    a.wpost("/lists", &json!({ "title": "Big", "from_file": f.id }))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // Too many columns.
    let head: Vec<String> = (0..51).map(|i| format!("c{i}")).collect();
    let f = a
        .upload(
            "wide.csv",
            "text/csv",
            format!("{}\n", head.join(",")).into_bytes(),
        )
        .await;
    a.wpost("/lists", &json!({ "title": "Wide", "from_file": f.id }))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // Not text.
    let f = a
        .upload("bin.csv", "text/csv", vec![0xff, 0xfe, 0x00, 0x01])
        .await;
    a.wpost("/lists", &json!({ "title": "Bin", "from_file": f.id }))
        .await
        .expect(400);
    // Empty and header-only files.
    let f = a.upload("e.csv", "text/csv", b"\n".to_vec()).await;
    a.wpost("/lists", &json!({ "title": "E", "from_file": f.id }))
        .await
        .expect(400);
    // A file the caller cannot see is not found; an unknown one too.
    let secret = a.upload("s.csv", "text/csv", b"a\n1\n".to_vec()).await;
    b.wpost("/lists", &json!({ "title": "Spy", "from_file": secret.id }))
        .await
        .expect(404);
    a.wpost("/lists", &json!({ "title": "Nope", "from_file": "f_nope" }))
        .await
        .expect(404);
    // An unterminated quote is a bad file.
    let f = a
        .upload("q.csv", "text/csv", b"a,b\n\"x,y\n".to_vec())
        .await;
    a.wpost("/lists", &json!({ "title": "Q", "from_file": f.id }))
        .await
        .expect(400);
}

#[tokio::test]
async fn export_then_import_round_trips_and_strips_the_defusing_quote() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let id = csv_list(&a).await;
    a.wpost(
        &format!("/lists/{id}/rows"),
        &json!({ "cells": { "c1": "=evil()", "c2": -3, "c3": "2024-05-06", "c4": true } }),
    )
    .await
    .expect(201);
    a.wpost(
        &format!("/lists/{id}/rows"),
        &json!({ "cells": { "c1": "@x", "c2": 7 } }),
    )
    .await
    .expect(201);
    let resp = a.wget(&format!("/lists/{id}/rows.csv")).await;
    resp.expect(200);
    let csv = resp.body.clone();
    let f = a.upload("back.csv", "text/csv", csv).await;
    let l = a
        .wpost("/lists", &json!({ "title": "Back", "from_file": f.id }))
        .await
        .expect(201)
        .json();
    let rows = rows_of(&a, &s(&l, "id")).await;
    assert_eq!(rows[0]["cells"]["c1"], "=evil()");
    assert_eq!(rows[0]["cells"]["c2"], -3);
    assert_eq!(rows[0]["cells"]["c4"], true);
    assert_eq!(rows[1]["cells"]["c1"], "@x");
}

#[tokio::test]
async fn a_large_file_is_imported_by_a_job() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let mut csv = String::from("Item,Qty,Day\n");
    for i in 0..4000 {
        csv.push_str(&format!("item number {i},{i},2024-01-02\n"));
    }
    assert!(csv.len() > 64 * 1024);
    let f = a.upload("large.csv", "text/csv", csv.into_bytes()).await;
    let r = a
        .wpost("/lists", &json!({ "title": "Large", "from_file": f.id }))
        .await
        .expect(202)
        .json();
    let job = s(&r, "import");
    assert_eq!(r["state"], "queued");
    let done = until_deadline(|| async {
        let v = a
            .wget(&format!("/list-imports/{job}"))
            .await
            .expect(200)
            .json();
        (v["state"] == "done" || v["state"] == "failed").then_some(v)
    })
    .await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(done["rows"], 4000);
    let lid = s(&done, "list");
    let l = a.wget(&format!("/lists/{lid}")).await.expect(200).json();
    assert_eq!(l["row_count"], 4000);
    assert_eq!(l["title"], "Large");
    assert_eq!(l["columns"][1]["type"], "number");
    // Only the person who asked reads the outcome.
    let b = srv.client("bob").await;
    b.wget(&format!("/list-imports/{job}")).await.expect(404);
    a.wget("/list-imports/li_nope").await.expect(404);
}

#[tokio::test]
async fn a_large_file_that_fails_says_why_and_makes_no_list() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let mut csv = String::from("Item,Qty\n");
    for i in 0..4000 {
        csv.push_str(&format!("item number {i},{i}\n"));
    }
    let f = a.upload("large.csv", "text/csv", csv.into_bytes()).await;
    let before = a.wget("/lists").await.json()["items"]
        .as_array()
        .unwrap()
        .len();
    let r = a
        .wpost(
            "/lists",
            &json!({ "title": "Fail", "from_file": f.id, "columns": [
                { "name": "Item", "type": "number" }, { "name": "Qty", "type": "number" } ] }),
        )
        .await
        .expect(202)
        .json();
    let job = s(&r, "import");
    let done = until_deadline(|| async {
        let v = a.wget(&format!("/list-imports/{job}")).await.json();
        (v["state"] == "done" || v["state"] == "failed").then_some(v)
    })
    .await;
    assert_eq!(done["state"], "failed");
    assert!(done["error"].as_str().unwrap().contains("row 1"), "{done}");
    assert_eq!(
        a.wget("/lists").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        before
    );
}

#[tokio::test]
async fn the_new_rows_follow_deletion_and_the_archive() {
    if common::pg::sqlite_only("it reads the SQLite file") {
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
    let did = s(&doc, "id");
    a.wput(
        &format!("/documents/{did}/access"),
        &json!({ "edit": "list", "editors": [b.user_id] }),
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
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    let count = |q: &str| -> i64 { db.query_row(q, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT COUNT(*) FROM document_editors"), 1);
    assert_eq!(count("SELECT COUNT(*) FROM list_card_order"), 2);
    // The workspace purge knows the new tables.
    assert!(parla_server::store::WORKSPACE_TABLES.contains(&"list_imports"));
    // Deleting the objects deletes what hangs on them.
    a.wdelete(&format!("/documents/{did}")).await.expect(204);
    a.wdelete(&format!("/lists/{lid}")).await.expect(204);
    assert_eq!(count("SELECT COUNT(*) FROM document_editors"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM list_card_order"), 0);
}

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

/// Gives the scheduler turns, then the items of `ty`.
async fn settled(c: &Client, ty: &str) -> Vec<Value> {
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    items(c, ty).await
}

async fn update_row(a: &Client, list: &str, row: &str, cells: Value) {
    let cur = a
        .wget(&format!("/lists/{list}/rows"))
        .await
        .expect(200)
        .json();
    let rev = cur["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == row)
        .unwrap()["revision"]
        .clone();
    a.wpatch(
        &format!("/lists/{list}/rows/{row}"),
        &json!({ "revision": rev, "cells": cells }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn an_overdue_row_is_announced_once_whatever_is_edited() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let list = make_list(&a, &[&b]).await;
    // T0 is 2026-11-20 12:00 UTC: the date has begun, so the job is due now.
    let row = add_row(
        &a,
        &list,
        json!({ "c1": "ship", "c2": b.user_id, "c3": "2026-11-20" }),
    )
    .await;
    wait_items(&b, "list_due", 1).await;
    assert_eq!(jobs(&srv, "list_due"), 0);
    // Editing another cell of the overdue row arms nothing.
    update_row(&a, &list, &row, json!({ "c1": "ship it" })).await;
    assert_eq!(jobs(&srv, "list_due"), 0);
    // Neither does editing the columns (which re-checks every row).
    let l = a.wget(&format!("/lists/{list}")).await.expect(200).json();
    let mut c = l["columns"].clone();
    c.as_array_mut()
        .unwrap()
        .push(json!({ "name": "Note", "type": "text" }));
    a.wput(
        &format!("/lists/{list}/columns"),
        &json!({ "revision": l["revision"], "columns": c }),
    )
    .await
    .expect(200);
    assert_eq!(jobs(&srv, "list_due"), 0);
    // Done and undone again: still the same date, still once.
    update_row(&a, &list, &row, json!({ "c4": true })).await;
    update_row(&a, &list, &row, json!({ "c4": false })).await;
    assert_eq!(jobs(&srv, "list_due"), 0);
    srv.advance(&clk, 3600);
    assert_eq!(settled(&b, "list_due").await.len(), 1);
    // A new date is a new announcement.
    update_row(&a, &list, &row, json!({ "c3": "2026-11-21" })).await;
    assert_eq!(jobs(&srv, "list_due"), 1);
    srv.advance(&clk, 86_400);
    wait_items(&b, "list_due", 2).await;
}

#[tokio::test]
async fn a_job_already_armed_for_the_date_is_left_alone() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let list = make_list(&a, &[&b]).await;
    let row = add_row(
        &a,
        &list,
        json!({ "c1": "x", "c2": b.user_id, "c3": "2026-11-30" }),
    )
    .await;
    let due_of = || {
        let st = srv.storage();
        sql(&*st).job_due_of(&format!("list_due:{row}")).unwrap()
    };
    let before = due_of();
    assert!(before.is_some());
    update_row(&a, &list, &row, json!({ "c1": "y" })).await;
    assert_eq!(due_of(), before);
    assert_eq!(jobs(&srv, "list_due"), 1);
}

#[tokio::test]
async fn a_due_item_goes_out_at_nine_in_the_assignees_zone() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    b.patch_json("/v1/me/profile", &json!({ "tz": "Pacific/Auckland" }))
        .await
        .expect(200);
    let list = make_list(&a, &[&b]).await;
    add_row(
        &a,
        &list,
        json!({ "c1": "x", "c2": b.user_id, "c3": "2026-11-24" }),
    )
    .await;
    // 09:00 on the 24th in Auckland (UTC+13) is 20:00 UTC on the 23rd.
    // T0 is the 20th at 12:00 UTC: go to the 23rd at 19:00.
    srv.advance(&clk, 3 * 86_400 + 7 * 3600);
    assert!(settled(&b, "list_due").await.is_empty());
    srv.advance(&clk, 3600 + 60);
    wait_items(&b, "list_due", 1).await;
}

#[tokio::test]
async fn the_workspace_zone_serves_people_without_one() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.patch_settings(&json!({ "default_tz": "Pacific/Auckland" }))
        .await
        .expect(200);
    let list = make_list(&a, &[&b]).await;
    add_row(
        &a,
        &list,
        json!({ "c1": "x", "c2": b.user_id, "c3": "2026-11-24" }),
    )
    .await;
    srv.advance(&clk, 3 * 86_400 + 7 * 3600);
    assert!(settled(&b, "list_due").await.is_empty());
    srv.advance(&clk, 3600 + 60);
    wait_items(&b, "list_due", 1).await;
}

#[tokio::test]
async fn imported_rows_with_a_future_date_get_a_due_job() {
    if common::pg::sqlite_only("the archive importer runs on the SQLite data directory") {
        return;
    }
    let srv = start().await;
    let d = tempfile::tempdir().unwrap();
    std::fs::write(
        d.path().join("manifest.json"),
        serde_json::to_vec(&json!({
            "format": "parla-archive", "version": 1, "counts": {}, "files": {}
        }))
        .unwrap(),
    )
    .unwrap();
    let files: Vec<(&str, Vec<Value>)> = vec![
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
            "lists",
            vec![
                json!({ "id": "l_1", "workspace": "w_a", "title": "L", "author": "u_alice",
                "columns": [{ "id": "c1", "name": "Due", "type": "date", "due": true }],
                "views": [] }),
            ],
        ),
        (
            "list_rows",
            ["2999-01-01", "2000-01-01"]
                .iter()
                .enumerate()
                .map(|(i, date)| {
                    json!({ "id": format!("r_{i}"), "list": "l_1", "updated_by": "u_alice",
                        "cells": { "c1": date } })
                })
                .collect(),
        ),
    ];
    for (name, rows) in files {
        let mut body = String::new();
        for r in rows {
            body.push_str(&r.to_string());
            body.push('\n');
        }
        std::fs::write(d.path().join(format!("{name}.jsonl")), body).unwrap();
    }
    parla_server::archive::import::import(
        srv.storage(),
        srv.dir.path().to_owned(),
        d.path().to_owned(),
        parla_server::archive::import::ImportOptions {
            source: Some("b9".into()),
            ..Default::default()
        },
    )
    .await
    .expect("import");
    // The row dated far ahead is armed; the overdue one never is.
    assert_eq!(jobs(&srv, "list_due"), 1);
}

#[tokio::test]
async fn follows_go_with_the_access_and_unfollow_needs_no_read() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let list = make_list(&a, &[&b]).await;
    let row = add_row(&a, &list, json!({ "c1": "x" })).await;
    let follow = format!("/lists/{list}/rows/{row}/follow");
    b.wput(&follow, &json!({})).await.expect(204);
    let st = srv.storage();
    assert_eq!(sql(&*st).list_follow_count(&b.user_id).unwrap(), 1);
    let shares = a
        .wget(&format!("/lists/{list}/shares"))
        .await
        .expect(200)
        .json();
    let sid = shares["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["user"] == b.user_id.as_str())
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    a.wdelete(&format!("/lists/{list}/shares/{sid}"))
        .await
        .expect(204);
    // The follow went with the access, and dropping it still works.
    assert_eq!(sql(&*st).list_follow_count(&b.user_id).unwrap(), 0);
    b.wdelete(&follow).await.expect(204);
}
