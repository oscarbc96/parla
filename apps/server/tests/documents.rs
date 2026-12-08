//! Documents (protocol 9.10): content, sharing with people, the workspace or
//! editors of a channel, who may edit a channel document, and the
//! notifications of mentions and comments in documents (push, email digest and
//! the activity view).

use crate::common;

use common::adm::pat_client;
use common::apps::{device, relay_key};
use common::auth::start;
use common::auto::*;
use common::blocks::{para, s};
use common::convs_people::{SEC, T0, clock};
use common::docs::{doc_shared_with, new_doc};
use common::http::{Client, Opts, Resp, TestServer};
use common::waits::wait_mail;
use parla_protocol::ErrorCode;
use parla_server::push::PushConfig;
use parla_server::store::ManualClock;
use serde_json::{Value, json};
use std::time::Duration;

fn body(blocks: Vec<Value>) -> Value {
    json!({ "blocks": blocks })
}

async fn create(c: &Client, title: &str, text: &str) -> Resp {
    c.wpost(
        "/documents",
        &json!({ "title": title, "content": body(vec![para(text)]) }),
    )
    .await
}

async fn create_id(c: &Client, title: &str, text: &str) -> String {
    let r = create(c, title, text).await;
    r.expect(201);
    r.json()["id"].as_str().unwrap().to_owned()
}

async fn share(c: &Client, doc: &str, who: Value) -> Resp {
    c.wpost(&format!("/documents/{doc}/shares"), &who).await
}

async fn put_content(c: &Client, doc: &str, rev: u64, blocks: Vec<Value>) -> Resp {
    c.wput(
        &format!("/documents/{doc}/content"),
        &json!({ "revision": rev, "content": body(blocks) }),
    )
    .await
}

#[tokio::test]
async fn a_document_is_created_read_listed_and_keeps_its_rich_blocks() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let blocks = vec![
        json!({ "type": "heading", "level": 1, "inlines": [{ "type": "text", "text": "Plan" }] }),
        para("intro"),
        json!({ "type": "checklist", "items": [
            { "inlines": [{ "type": "text", "text": "write" }], "checked": true },
            { "inlines": [{ "type": "text", "text": "ship" }], "checked": false, "indent": 1 } ] }),
        json!({ "type": "divider" }),
        json!({ "type": "table", "header": true, "rows": [[[{ "type": "text", "text": "a" }], [{ "type": "text", "text": "b" }]]] }),
    ];
    let r = a
        .wpost(
            "/documents",
            &json!({ "title": "Launch plan", "content": body(blocks.clone()) }),
        )
        .await;
    r.expect(201);
    let doc = r.json();
    assert_eq!(
        (
            doc["title"].as_str(),
            doc["revision"].as_u64(),
            doc["author"].as_str()
        ),
        (Some("Launch plan"), Some(1), Some(a.user_id.as_str()))
    );
    assert_eq!(doc["can_edit"], true);
    assert!(doc["size"].as_u64().unwrap() > 20);
    let id = doc["id"].as_str().unwrap();
    let got = a.wget(&format!("/documents/{id}")).await.expect(200).json();
    assert_eq!(got["content"]["blocks"], json!(blocks));
    // The listing carries summaries without content.
    let list = a.wget("/documents").await.expect(200).json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert!(list["items"][0].get("content").is_none());
    // An empty body is fine.
    let empty = a.wpost("/documents", &json!({ "title": "Blank" })).await;
    empty.expect(201);
    assert_eq!(empty.json()["revision"], 1);
}

#[tokio::test]
async fn titles_blocks_and_sizes_are_validated() {
    let srv = start().await;
    let a = srv.client("alice").await;
    for t in ["", "   ", &"t".repeat(201)] {
        a.wpost("/documents", &json!({ "title": t }))
            .await
            .expect(400);
    }
    for bad in [
        json!({ "type": "card", "url": "https://example.org" }),
        json!({ "type": "call", "call_id": "x" }),
        json!({ "type": "actions", "elements": [] }),
        json!({ "type": "image", "file": "f_notmine" }),
    ] {
        let r = a
            .wpost(
                "/documents",
                &json!({ "title": "x", "content": body(vec![bad]) }),
            )
            .await;
        assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
    }
    let huge = "x".repeat(300 * 1024);
    a.wpost(
        "/documents",
        &json!({ "title": "big", "content": body(vec![para(&huge)]) }),
    )
    .await
    .expect_error(413, parla_protocol::ErrorCode::TooLarge);
    let many: Vec<Value> = (0..5001).map(|_| json!({ "type": "divider" })).collect();
    a.wpost(
        "/documents",
        &json!({ "title": "many", "content": body(many) }),
    )
    .await
    .expect(413);
}

#[tokio::test]
async fn a_standalone_document_is_invisible_until_shared() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let id = create_id(&a, "Private notes", "secret plans").await;
    for who in [&b, &c] {
        who.wget(&format!("/documents/{id}"))
            .await
            .expect_error(404, parla_protocol::ErrorCode::NotFound);
        assert!(
            who.wget("/documents?scope=shared").await.json()["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(
            who.wget("/documents").await.json()["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        who.wget("/search/documents?q=secret").await.expect(200);
        assert!(
            who.wget("/search/documents?q=secret").await.json()["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        who.wpatch(&format!("/documents/{id}"), &json!({ "title": "x" }))
            .await
            .expect(404);
        who.wdelete(&format!("/documents/{id}")).await.expect(404);
        who.wget(&format!("/documents/{id}/revisions"))
            .await
            .expect(404);
        share(
            who,
            &id,
            json!({ "user": who.user_id, "permission": "edit" }),
        )
        .await
        .expect(404);
    }
    srv.stranger()
        .wget(&format!("/documents/{id}"))
        .await
        .expect(401);
}

#[tokio::test]
async fn sharing_gives_read_or_edit_and_unsharing_takes_it_back_with_events() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let id = create_id(&a, "Shared", "text").await;
    let mut bob_ev = b.live().await;
    let mut carol_ev = c.live().await;

    let r = share(&a, &id, json!({ "user": b.user_id, "permission": "read" })).await;
    r.expect(201);
    let sid = r.json()["id"].as_str().unwrap().to_owned();
    let got = b.wget(&format!("/documents/{id}")).await.expect(200).json();
    assert_eq!(got["can_edit"], false);
    assert_eq!(
        b.wget("/documents?scope=shared").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        b.wget("/documents").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty(),
        "mine is only my own"
    );
    put_content(&b, &id, 1, vec![para("hack")])
        .await
        .expect(403);
    b.wpatch(&format!("/documents/{id}"), &json!({ "title": "x" }))
        .await
        .expect(403);
    b.wdelete(&format!("/documents/{id}")).await.expect(403);
    let bobs = quiet_jsons(&mut bob_ev).await;
    assert_eq!(of_kind(&bobs, "document_updated").len(), 1, "{bobs:?}");
    assert!(
        quiet_jsons(&mut carol_ev)
            .await
            .iter()
            .all(|f| f["type"] != "document_updated")
    );

    // Re-sharing changes the permission: 200, not a second share.
    share(&a, &id, json!({ "user": b.user_id, "permission": "edit" }))
        .await
        .expect(200);
    quiet_jsons(&mut bob_ev).await;
    let r = put_content(&b, &id, 1, vec![para("bob was here")]).await;
    r.expect(200);
    assert_eq!(r.json()["revision"], 2);
    assert_eq!(r.json()["updated_by"], json!(b.user_id));
    // Bob may not manage sharing.
    share(&b, &id, json!({ "user": c.user_id, "permission": "read" }))
        .await
        .expect(403);
    assert_eq!(
        a.wget(&format!("/documents/{id}/shares")).await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    quiet_jsons(&mut bob_ev).await;
    a.wdelete(&format!("/documents/{id}/shares/{sid}"))
        .await
        .expect(204);
    b.wget(&format!("/documents/{id}")).await.expect(404);
    let frames = quiet_jsons(&mut bob_ev).await;
    assert_eq!(of_kind(&frames, "document_removed").len(), 1, "{frames:?}");
    assert_eq!(
        of_kind(&frames, "document_removed")[0]["document"],
        json!(id)
    );
    assert!(quiet_jsons(&mut carol_ev).await.is_empty());
    // Sharing needs a real, active target and a valid permission.
    share(&a, &id, json!({ "user": "u_nobody", "permission": "read" }))
        .await
        .expect(400);
    share(&a, &id, json!({ "user": b.user_id, "permission": "own" }))
        .await
        .expect(400);
    share(&a, &id, json!({ "permission": "read" }))
        .await
        .expect(400);
}

#[tokio::test]
async fn a_document_shared_with_a_conversation_is_readable_by_its_members_only() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let p = a.create_channel("team", "private", &[&b.user_id]).await;
    let id = create_id(&a, "Team doc", "for the team").await;
    // Only a member of the conversation may share into it.
    share(
        &c,
        &id,
        json!({ "conversation": p.id, "permission": "read" }),
    )
    .await
    .expect(404);
    share(
        &a,
        &id,
        json!({ "conversation": p.id, "permission": "read" }),
    )
    .await
    .expect(201);
    b.wget(&format!("/documents/{id}")).await.expect(200);
    c.wget(&format!("/documents/{id}")).await.expect(404);
    let listed = b
        .wget(&format!(
            "/documents?scope=conversation&conversation={}",
            p.id
        ))
        .await
        .expect(200)
        .json();
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    c.wget(&format!(
        "/documents?scope=conversation&conversation={}",
        p.id
    ))
    .await
    .expect(404);
    // Leaving the conversation takes the access away.
    b.wpost(&format!("/conversations/{}/leave", p.id), &json!({}))
        .await
        .expect(204);
    b.wget(&format!("/documents/{id}")).await.expect(404);
}

#[tokio::test]
async fn a_conversation_has_at_most_one_channel_document_that_follows_its_audience() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let p = a.create_channel("ops", "private", &[&b.user_id]).await;
    let r = a.wpost("/documents", &json!({ "title": "Runbook", "conversation": p.id, "content": body(vec![para("steps")]) })).await;
    r.expect(201);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    assert_eq!(r.json()["conversation"], json!(p.id));
    let dup = b
        .wpost(
            "/documents",
            &json!({ "title": "Another", "conversation": p.id }),
        )
        .await;
    dup.expect_error(409, parla_protocol::ErrorCode::Conflict);
    assert_eq!(dup.json()["error"]["detail"]["document"], json!(id));
    // Non-members cannot create one, read it, find it or edit it.
    c.wpost("/documents", &json!({ "title": "x", "conversation": p.id }))
        .await
        .expect(403);
    c.wget(&format!("/documents/{id}")).await.expect(404);
    assert!(
        c.wget("/search/documents?q=steps").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // Members read and edit it; sharing it separately is not a thing.
    let r = put_content(&b, &id, 1, vec![para("steps, revised")]).await;
    r.expect(200);
    share(&a, &id, json!({ "user": c.user_id, "permission": "read" }))
        .await
        .expect(400);
    let tab = b
        .wget(&format!(
            "/documents?scope=conversation&conversation={}",
            p.id
        ))
        .await
        .json();
    assert_eq!(tab["items"][0]["id"], json!(id));
    // Adding a member gives access at once; removing takes it away with an event.
    a.wpost(
        &format!("/conversations/{}/members", p.id),
        &json!({ "user_ids": [c.user_id] }),
    )
    .await
    .expect(200);
    c.wget(&format!("/documents/{id}")).await.expect(200);
    let mut ev = c.live().await;
    a.wdelete(&format!("/conversations/{}/members/{}", p.id, c.user_id))
        .await
        .expect(204);
    c.wget(&format!("/documents/{id}")).await.expect(404);
    let frames = quiet_jsons(&mut ev).await;
    assert!(
        of_kind(&frames, "document_removed")
            .iter()
            .any(|f| f["document"] == json!(id)),
        "{frames:?}"
    );
}

#[tokio::test]
async fn a_public_channel_document_is_readable_by_non_members_but_editable_by_members() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let ch = a.create_channel("announce", "channel", &[]).await;
    let id = a
        .wpost(
            "/documents",
            &json!({ "title": "Notes", "conversation": ch.id }),
        )
        .await
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let got = b.wget(&format!("/documents/{id}")).await.expect(200).json();
    assert_eq!(got["can_edit"], false);
    put_content(&b, &id, 1, vec![para("x")]).await.expect(403);
    b.wpost(&format!("/conversations/{}/join", ch.id), &json!({}))
        .await
        .expect(200);
    put_content(&b, &id, 1, vec![para("x")]).await.expect(200);
}

#[tokio::test]
async fn bots_read_a_channel_document_only_as_members() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let ch = a.create_channel("announce", "channel", &[]).await;
    let id = a
        .wpost(
            "/documents",
            &json!({ "title": "Notes", "conversation": ch.id }),
        )
        .await
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (bot_id, bot) = full_bot(&srv, &a, "reader", None).await;
    bot.wget(&format!("/documents/{id}")).await.expect(404);
    a.wpost(
        &format!("/conversations/{}/members", ch.id),
        &json!({ "user_ids": [bot_id] }),
    )
    .await
    .expect(200);
    bot.wget(&format!("/documents/{id}")).await.expect(200);
}

#[tokio::test]
async fn edits_are_guarded_by_the_revision_and_conflicts_name_the_current_one() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let id = create_id(&a, "Doc", "v1").await;
    share(&a, &id, json!({ "user": b.user_id, "permission": "edit" }))
        .await
        .expect(201);
    put_content(&a, &id, 1, vec![para("v2")]).await.expect(200);
    // Bob still edits from revision 1.
    let r = put_content(&b, &id, 1, vec![para("bob v2")]).await;
    r.expect_error(409, parla_protocol::ErrorCode::Conflict);
    assert_eq!(r.json()["error"]["detail"]["revision"], 2);
    let fresh = b.wget(&format!("/documents/{id}")).await.json();
    assert_eq!(
        fresh["content"]["blocks"][0]["inlines"][0]["text"], "v2",
        "unchanged by the refused edit"
    );
    let r = put_content(&b, &id, 2, vec![para("bob v3")]).await;
    r.expect(200);
    assert_eq!(r.json()["revision"], 3);
    // A missing or future revision is also refused.
    a.wput(
        &format!("/documents/{id}/content"),
        &json!({ "content": body(vec![]) }),
    )
    .await
    .expect(400);
    put_content(&a, &id, 9, vec![]).await.expect(409);
    // Replacing the content may rename in the same step.
    let r = a
        .wput(
            &format!("/documents/{id}/content"),
            &json!({ "revision": 3, "content": body(vec![para("v4")]), "title": "Renamed" }),
        )
        .await;
    r.expect(200);
    assert_eq!(
        (r.json()["title"].as_str(), r.json()["revision"].as_u64()),
        (Some("Renamed"), Some(4))
    );
}

#[tokio::test]
async fn block_operations_apply_in_order_or_not_at_all() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let id = a
        .wpost(
            "/documents",
            &json!({ "title": "Doc", "content": body(vec![para("a"), para("b"), para("c")]) }),
        )
        .await
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let patch = |rev: u64, ops: Value| {
        let a = a.clone();
        let id = id.clone();
        async move {
            a.wpatch(
                &format!("/documents/{id}/blocks"),
                &json!({ "revision": rev, "ops": ops }),
            )
            .await
        }
    };
    let r = patch(
        1,
        json!([
            { "op": "replace", "index": 0, "block": para("A") },
            { "op": "delete", "index": 1 },
            { "op": "insert", "index": 2, "block": para("d") },
            { "op": "insert", "index": 0, "block": para("first") },
        ]),
    )
    .await;
    r.expect(200);
    assert_eq!(r.json()["revision"], 2);
    let texts = |d: &Value| {
        d["content"]["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["inlines"][0]["text"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let got = a.wget(&format!("/documents/{id}")).await.json();
    assert_eq!(texts(&got), vec!["first", "A", "c", "d"]);
    // One bad index and nothing is applied.
    patch(2, json!([{ "op": "replace", "index": 0, "block": para("X") }, { "op": "delete", "index": 99 }])).await.expect(400);
    patch(
        2,
        json!([{ "op": "insert", "index": 5, "block": para("x") }]),
    )
    .await
    .expect(400);
    patch(2, json!([{ "op": "frobnicate", "index": 0 }]))
        .await
        .expect(400);
    patch(2, json!([{ "op": "insert", "index": 0, "block": { "type": "card", "url": "https://example.org" } }])).await.expect(400);
    let still = a.wget(&format!("/documents/{id}")).await.json();
    assert_eq!(
        (still["revision"].as_u64(), texts(&still)),
        (
            Some(2),
            vec!["first".into(), "A".into(), "c".into(), "d".into()]
        )
    );
    // Stale revision, and the cap on operations.
    patch(1, json!([{ "op": "delete", "index": 0 }]))
        .await
        .expect_error(409, parla_protocol::ErrorCode::Conflict);
    let many: Vec<Value> = (0..101)
        .map(|_| json!({ "op": "insert", "index": 0, "block": para("x") }))
        .collect();
    patch(2, json!(many)).await.expect(400);
}

#[tokio::test]
async fn history_keeps_fifty_revisions_and_restore_adds_a_new_one() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let id = create_id(&a, "Doc", "rev 1").await;
    for rev in 1..=59u64 {
        put_content(&a, &id, rev, vec![para(&format!("rev {}", rev + 1))])
            .await
            .expect(200);
    }
    let list = a
        .wget(&format!("/documents/{id}/revisions?limit=200"))
        .await
        .expect(200)
        .json();
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 50);
    assert_eq!(items[0]["revision"], 60, "newest first");
    assert_eq!(items[49]["revision"], 11);
    assert_eq!(items[0]["author"], json!(a.user_id));
    a.wget(&format!("/documents/{id}/revisions/10"))
        .await
        .expect(404);
    let old = a
        .wget(&format!("/documents/{id}/revisions/20"))
        .await
        .expect(200)
        .json();
    assert_eq!(old["content"]["blocks"][0]["inlines"][0]["text"], "rev 20");
    // Paging.
    let page = a
        .wget(&format!("/documents/{id}/revisions?limit=20"))
        .await
        .json();
    assert_eq!(page["items"].as_array().unwrap().len(), 20);
    let next = page["next_cursor"].as_str().unwrap();
    let page2 = a
        .wget(&format!("/documents/{id}/revisions?limit=20&cursor={next}"))
        .await
        .json();
    assert_eq!(page2["items"][0]["revision"], 40);

    // Restore: guarded, and history is never rewritten.
    a.wpost(
        &format!("/documents/{id}/revisions/20/restore"),
        &json!({ "revision": 59 }),
    )
    .await
    .expect(409);
    let r = a
        .wpost(
            &format!("/documents/{id}/revisions/20/restore"),
            &json!({ "revision": 60 }),
        )
        .await;
    r.expect(200);
    assert_eq!(r.json()["revision"], 61);
    let now = a.wget(&format!("/documents/{id}")).await.json();
    assert_eq!(now["content"]["blocks"][0]["inlines"][0]["text"], "rev 20");
    assert_eq!(
        a.wget(&format!("/documents/{id}/revisions/60"))
            .await
            .json()["content"]["blocks"][0]["inlines"][0]["text"],
        "rev 60"
    );
    a.wpost(
        &format!("/documents/{id}/revisions/10/restore"),
        &json!({ "revision": 61 }),
    )
    .await
    .expect(404);
}

#[tokio::test]
async fn updates_go_to_readers_only_and_carry_the_new_revision() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let id = create_id(&a, "Doc", "v1").await;
    share(&a, &id, json!({ "user": b.user_id, "permission": "read" }))
        .await
        .expect(201);
    let mut ev_a = a.live().await;
    let mut ev_b = b.live().await;
    let mut ev_c = c.live().await;
    put_content(&a, &id, 1, vec![para("v2")]).await.expect(200);
    a.wpatch(&format!("/documents/{id}"), &json!({ "title": "Renamed" }))
        .await
        .expect(200);
    for ev in [&mut ev_a, &mut ev_b] {
        let frames = quiet_jsons(ev).await;
        let ups = of_kind(&frames, "document_updated");
        assert_eq!(ups.len(), 2, "{frames:?}");
        assert_eq!(ups[0]["document"]["revision"], 2);
        assert_eq!(ups[1]["document"]["title"], "Renamed");
        assert_eq!(
            ups[1]["document"]["revision"], 2,
            "a rename keeps the revision"
        );
        assert!(
            ups[0]["document"].get("content").is_none(),
            "events carry the summary only"
        );
        assert!(ups[0]["seq"].is_u64());
    }
    assert!(quiet_jsons(&mut ev_c).await.is_empty());
    // Replay after a reconnect filters the same way.
    let mut again = c.events(Some(0), None).await;
    let replay = jsons(&mut again, Duration::from_millis(400)).await;
    assert!(replay.iter().all(|f| f["type"] != "document_updated"));
}

#[tokio::test]
async fn only_the_author_or_an_admin_deletes_and_readers_hear_of_it() {
    let srv = start().await;
    let a = srv.client("alice").await; // owner
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let id = create_id(&b, "Bobs", "text").await;
    share(&b, &id, json!({ "user": c.user_id, "permission": "edit" }))
        .await
        .expect(201);
    c.wdelete(&format!("/documents/{id}")).await.expect(403);
    let mut ev = c.live().await;
    // An admin may delete without being able to read it.
    a.wget(&format!("/documents/{id}")).await.expect(404);
    a.wdelete(&format!("/documents/{id}")).await.expect(204);
    let frames = quiet_jsons(&mut ev).await;
    assert_eq!(of_kind(&frames, "document_removed").len(), 1, "{frames:?}");
    c.wget(&format!("/documents/{id}")).await.expect(404);
    b.wdelete(&format!("/documents/{id}")).await.expect(404);
    let id2 = create_id(&b, "Again", "x").await;
    b.wdelete(&format!("/documents/{id2}")).await.expect(204);
}

#[tokio::test]
async fn presence_goes_to_the_other_readers_and_is_never_stored() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let id = create_id(&a, "Doc", "x").await;
    share(&a, &id, json!({ "user": b.user_id, "permission": "edit" }))
        .await
        .expect(201);
    let mut ev_a = a.live().await;
    let mut ev_b = b.live().await;
    let mut ev_c = c.live().await;
    b.wput(
        &format!("/documents/{id}/presence"),
        &json!({ "state": "editing" }),
    )
    .await
    .expect(204);
    let frames = quiet_jsons(&mut ev_a).await;
    let p = of_kind(&frames, "document_presence");
    assert_eq!(p.len(), 1, "{frames:?}");
    assert_eq!(
        (
            p[0]["document"].as_str(),
            p[0]["user"].as_str(),
            p[0]["state"].as_str()
        ),
        (Some(id.as_str()), Some(b.user_id.as_str()), Some("editing"))
    );
    assert!(p[0].get("seq").is_none());
    assert!(
        quiet_jsons(&mut ev_b)
            .await
            .iter()
            .all(|f| f["type"] != "document_presence"),
        "not to the sender"
    );
    assert!(
        quiet_jsons(&mut ev_c).await.is_empty(),
        "not to non-readers"
    );
    // Non-readers cannot announce; bad states are refused; rapid repeats are limited.
    c.wput(
        &format!("/documents/{id}/presence"),
        &json!({ "state": "viewing" }),
    )
    .await
    .expect(404);
    b.wput(
        &format!("/documents/{id}/presence"),
        &json!({ "state": "dancing" }),
    )
    .await
    .expect(400);
    b.wput(
        &format!("/documents/{id}/presence"),
        &json!({ "state": "editing" }),
    )
    .await
    .expect(204);
    b.wput(
        &format!("/documents/{id}/presence"),
        &json!({ "state": "editing" }),
    )
    .await
    .expect(429);
}

#[tokio::test]
async fn search_finds_titles_and_text_among_readable_documents() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let id = a
        .wpost("/documents", &json!({ "title": "Quarterly roadmap", "content": body(vec![
            para("we will migrate the zebrafish cluster"),
            json!({ "type": "checklist", "items": [{ "inlines": [{ "type": "text", "text": "order pineapples" }], "checked": false }] }),
        ]) }))
        .await.json()["id"].as_str().unwrap().to_owned();
    let found = |c: &Client, q: &str| {
        let c = c.clone();
        let q = q.to_owned();
        async move {
            c.wget(&format!("/search/documents?q={q}"))
                .await
                .expect(200)
                .json()
        }
    };
    for q in ["roadmap", "zebrafish", "pineapples"] {
        let r = found(&a, q).await;
        assert_eq!(r["items"].as_array().unwrap().len(), 1, "{q}: {r}");
        assert_eq!(r["items"][0]["document"]["id"], json!(id));
    }
    assert!(
        found(&a, "zebrafish").await["items"][0]["snippet"]
            .as_str()
            .unwrap()
            .contains("zebrafish")
    );
    assert!(
        found(&b, "zebrafish").await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    share(&a, &id, json!({ "user": b.user_id, "permission": "read" }))
        .await
        .expect(201);
    assert_eq!(
        found(&b, "zebrafish").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // New text is found, old text is not, and deletion removes it.
    put_content(&a, &id, 1, vec![para("now about walruses")])
        .await
        .expect(200);
    assert!(
        found(&a, "zebrafish").await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        found(&a, "walruses").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    a.wdelete(&format!("/documents/{id}")).await.expect(204);
    assert!(
        found(&b, "walruses").await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    a.wget("/search/documents?q=").await.expect(400);
}

#[tokio::test]
async fn listings_page_by_recent_update() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let mut ids = vec![];
    for i in 0..5 {
        ids.push(create_id(&a, &format!("Doc {i}"), "x").await);
    }
    put_content(&a, &ids[0], 1, vec![para("touched")])
        .await
        .expect(200);
    let p1 = a.wget("/documents?limit=2").await.expect(200).json();
    assert_eq!(p1["items"].as_array().unwrap().len(), 2);
    assert_eq!(
        p1["items"][0]["id"],
        json!(ids[0]),
        "the most recently updated first"
    );
    let cur = p1["next_cursor"].as_str().unwrap();
    let p2 = a
        .wget(&format!("/documents?limit=2&cursor={cur}"))
        .await
        .json();
    assert_eq!(p2["items"].as_array().unwrap().len(), 2);
    let p3 = a
        .wget(&format!(
            "/documents?limit=2&cursor={}",
            p2["next_cursor"].as_str().unwrap()
        ))
        .await
        .json();
    assert_eq!(p3["items"].as_array().unwrap().len(), 1);
    assert!(p3["next_cursor"].is_null());
    a.wget("/documents?scope=weird").await.expect(400);
}

#[tokio::test]
async fn tokens_without_write_scope_cannot_change_documents() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (ro, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let id = create_id(&a, "Doc", "x").await;
    ro.wget(&format!("/documents/{id}")).await.expect(200);
    ro.wpost("/documents", &json!({ "title": "x" }))
        .await
        .expect(403);
    put_content(&ro, &id, 1, vec![]).await.expect(403);
}

#[tokio::test]
async fn readers_comment_on_a_document_and_authors_edit_delete_and_resolve() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let id = create_id(&a, "Spec", "text").await;
    share(&a, &id, json!({ "user": b.user_id, "permission": "read" }))
        .await
        .expect(201);
    let mut a_ev = a.live().await;
    let mut b_ev = b.live().await;
    let mut c_ev = c.live().await;
    let path = format!("/documents/{id}/comments");

    // A stranger neither reads nor writes; a reader comments.
    c.wget(&path).await.expect(404);
    c.wpost(&path, &json!({ "text": "hi" })).await.expect(404);
    let r = b.wpost(&path, &json!({ "text": "first thoughts" })).await;
    r.expect(201);
    let first = r.json();
    let cid = first["id"].as_str().unwrap().to_owned();
    assert_eq!(first["author"], json!(b.user_id));
    assert_eq!(first["text"], "first thoughts");
    assert_eq!(first["resolved"], false);
    b.wpost(&path, &json!({ "text": "  " })).await.expect(400);
    b.wpost(&path, &json!({ "text": "x".repeat(4001) }))
        .await
        .expect(400);
    let second = a.wpost(&path, &json!({ "text": "reply" })).await;
    second.expect(201);
    let second_id = second.json()["id"].as_str().unwrap().to_owned();

    // Oldest first, with paging.
    let page = b.wget(&format!("{path}?limit=1")).await.expect(200).json();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], json!(cid));
    let cursor = page["next_cursor"].as_str().unwrap().to_owned();
    let page = b
        .wget(&format!("{path}?limit=1&cursor={cursor}"))
        .await
        .expect(200)
        .json();
    assert_eq!(page["items"][0]["id"], json!(second_id));
    assert!(page["next_cursor"].is_null());

    // Only the author edits or deletes.
    a.wpatch(&format!("{path}/{cid}"), &json!({ "text": "mine now" }))
        .await
        .expect(403);
    a.wdelete(&format!("{path}/{cid}")).await.expect(403);
    let r = b
        .wpatch(
            &format!("{path}/{cid}"),
            &json!({ "text": "better thoughts" }),
        )
        .await;
    r.expect(200);
    assert_eq!(r.json()["text"], "better thoughts");
    assert!(r.json()["edited"].as_u64().is_some());

    // Editors (the document's author here) resolve; a plain reader does not
    // resolve someone else's comment.
    b.wpatch(&format!("{path}/{second_id}"), &json!({ "resolved": true }))
        .await
        .expect(403);
    let r = a
        .wpatch(&format!("{path}/{cid}"), &json!({ "resolved": true }))
        .await;
    r.expect(200);
    assert_eq!(r.json()["resolved"], true);
    assert_eq!(r.json()["resolved_by"], json!(a.user_id));
    let open = b
        .wget(&format!("{path}?resolved=false"))
        .await
        .expect(200)
        .json();
    assert_eq!(open["items"].as_array().unwrap().len(), 1);
    b.wdelete(&format!("{path}/{cid}")).await.expect(204);
    b.wdelete(&format!("{path}/{cid}")).await.expect(404);

    // Everyone who can read the document hears about it; nobody else does.
    let a_frames = quiet_jsons(&mut a_ev).await;
    let kinds: Vec<&str> = of_kind(&a_frames, "document_comment")
        .iter()
        .map(|f| f["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        vec!["created", "created", "edited", "resolved", "deleted"]
    );
    assert!(!of_kind(&quiet_jsons(&mut b_ev).await, "document_comment").is_empty());
    assert!(of_kind(&quiet_jsons(&mut c_ev).await, "document_comment").is_empty());

    // Comments go with the document.
    a.wdelete(&format!("/documents/{id}")).await.expect(204);
    a.wget(&path).await.expect(404);
}

async fn notify_server(rx: &Receiver, clk: std::sync::Arc<ManualClock>) -> TestServer {
    let allow = allow_receiver(rx);
    let url = rx.url("/push");
    TestServer::start_with_clock(
        clk,
        Opts {
            tweak: Box::new(move |c| {
                allow(c);
                c.push = Some(PushConfig {
                    relay_url: url,
                    relay_key: relay_key(),
                });
            }),
            ..Opts::default()
        },
    )
    .await
}

async fn shared_doc(owner: &Client, with: &Client) -> String {
    let doc = owner
        .wpost(
            "/documents",
            &json!({ "title": "Quarterly plan", "content": { "blocks": [para("secret body text")] } }),
        )
        .await
        .expect(201)
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    owner
        .wpost(
            &format!("/documents/{doc}/shares"),
            &json!({ "user": with.user_id, "permission": "edit" }),
        )
        .await
        .expect(201);
    doc
}

#[tokio::test]
async fn document_mentions_and_comments_reach_push_and_the_email_digest() {
    let rx = start_receiver(|_| common::auto::Answer::ok()).await;
    let clk = clock();
    let srv = notify_server(&rx, clk.clone()).await;
    srv.state.start_background();
    let mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    b.post_json("/v1/me/push-devices", &device("bob-token"))
        .await
        .expect(201);
    a.post_json("/v1/me/push-devices", &device("alice-token"))
        .await
        .expect(201);
    b.wput("/prefs/email", &json!({"mode": "mentions", "delay_s": 60}))
        .await
        .expect(200);
    a.wput(
        "/prefs/email",
        &json!({"mode": "all_direct", "delay_s": 60}),
    )
    .await
    .expect(200);
    let doc = shared_doc(&a, &b).await;
    // A mention in a comment: push at the account's level, digest line.
    a.wpost(
        &format!("/documents/{doc}/comments"),
        &json!({ "text": "see this", "mentions": [b.user_id] }),
    )
    .await
    .expect(201);
    srv.advance(&clk, 10);
    let hits = rx.wait_deliveries(1).await;
    let body = hits[0].json();
    assert_eq!(body["token"], "bob-token");
    assert_eq!(body["payload"]["document"], doc.as_str());
    let text = body["payload"].to_string();
    assert!(text.contains("Quarterly plan"), "{text}");
    assert!(
        !text.contains("secret body text") && !text.contains("see this"),
        "{text}"
    );
    srv.advance(&clk, 61);
    let mails = wait_mail(&mailer, 1).await;
    assert!(
        mails[0].body.contains("Quarterly plan"),
        "{}",
        mails[0].body
    );
    assert!(!mails[0].body.contains("see this"), "no text by default");
    // A comment by the other person: the document's author hears of it.
    b.wpost(
        &format!("/documents/{doc}/comments"),
        &json!({ "text": "thanks", "mentions": [] }),
    )
    .await
    .expect(201);
    srv.advance(&clk, 10);
    let hits = rx.wait_deliveries(2).await;
    assert_eq!(hits[1].json()["token"], "alice-token");
    srv.advance(&clk, 61);
    let mails = wait_mail(&mailer, 1).await;
    assert!(
        mails[0].body.contains("Quarterly plan"),
        "{}",
        mails[0].body
    );
    // Notification preferences apply as for messages: do-not-disturb holds
    // the push back, level `none` and a mode of `off` stop it entirely.
    b.put_json("/v1/me/dnd", &json!({"snooze_until": T0 + 3600 * SEC}))
        .await
        .expect(200);
    let before = rx.deliveries().len();
    a.wpost(
        &format!("/documents/{doc}/comments"),
        &json!({ "text": "again", "mentions": [b.user_id] }),
    )
    .await
    .expect(201);
    // A mention of someone who can be reached works as the barrier.
    b.put_json("/v1/me/dnd", &json!({"snooze_until": Value::Null}))
        .await
        .expect(200);
    b.wput("/prefs/email", &json!({"mode": "off"}))
        .await
        .expect(200);
    srv.advance(&clk, 10);
    a.wpost(
        &format!("/documents/{doc}/comments"),
        &json!({ "text": "barrier", "mentions": [b.user_id] }),
    )
    .await
    .expect(201);
    srv.advance(&clk, 10);
    let hits = rx.wait_deliveries(before + 1).await;
    assert_eq!(hits.len(), before + 1, "the snoozed mention sent nothing");
    srv.advance(&clk, 2000);
    assert!(mailer.sent().is_empty(), "mode off: no digest");
}

fn mention_para(user: &str, text: &str) -> Value {
    json!({ "type": "paragraph", "inlines": [
        { "type": "text", "text": text }, { "type": "user", "id": user } ] })
}

fn plain_para(text: &str) -> Value {
    json!({ "type": "paragraph", "inlines": [{ "type": "text", "text": text }] })
}

async fn doc_of(c: &Client, blocks: Vec<Value>) -> (String, u64) {
    let r = c
        .wpost(
            "/documents",
            &json!({ "title": "Plan", "content": { "blocks": blocks } }),
        )
        .await
        .expect(201)
        .json();
    (
        r["id"].as_str().unwrap().to_owned(),
        r["revision"].as_u64().unwrap(),
    )
}

async fn doc_share(c: &Client, doc: &str, user: &str) {
    c.wpost(
        &format!("/documents/{doc}/shares"),
        &json!({ "user": user, "permission": "read" }),
    )
    .await
    .expect(201);
}

async fn doc_put(c: &Client, doc: &str, rev: u64, blocks: Vec<Value>) -> u64 {
    c.wput(
        &format!("/documents/{doc}/content"),
        &json!({ "revision": rev, "content": { "blocks": blocks } }),
    )
    .await
    .expect(200)
    .json()["revision"]
        .as_u64()
        .unwrap()
}

async fn items_of(c: &Client, ty: &str) -> Vec<Value> {
    c.activity(&format!("types={ty}")).await["items"]
        .as_array()
        .unwrap()
        .clone()
}

#[tokio::test]
async fn a_mention_in_a_document_notifies_a_reader_once() {
    use common::convs_people::{events_of, quiet};
    use common::feat::of_json;
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let mut wc = c.live().await;
    // Carol is named but cannot read the document: nothing for her.
    let (doc, rev) = doc_of(&a, vec![mention_para(&c.user_id, "ping ")]).await;
    assert!(items_of(&c, "document_mention").await.is_empty());
    assert!(of_json(&events_of(&quiet(&mut wc).await), "activity_added").is_empty());
    // Shared documents notify the people named in them at creation.
    let (doc2, rev2) = doc_of(&a, vec![plain_para("start")]).await;
    doc_share(&a, &doc2, &b.user_id).await;
    doc_share(&a, &doc2, &c.user_id).await;
    let rev2 = doc_put(&a, &doc2, rev2, vec![mention_para(&b.user_id, "hello ")]).await;
    let got = items_of(&b, "document_mention").await;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["actor"], a.user_id);
    assert_eq!(got[0]["document"]["id"], doc2);
    // An edit that keeps the mention does not notify again.
    let rev2 = doc_put(
        &a,
        &doc2,
        rev2,
        vec![mention_para(&b.user_id, "hello again "), plain_para("more")],
    )
    .await;
    assert_eq!(items_of(&b, "document_mention").await.len(), 1);
    // Removing it and putting it back is not news: nobody is told twice.
    let rev2 = doc_put(&a, &doc2, rev2, vec![plain_para("gone")]).await;
    doc_put(&a, &doc2, rev2, vec![mention_para(&b.user_id, "back ")]).await;
    assert_eq!(items_of(&b, "document_mention").await.len(), 1);
    // Mentioning yourself notifies nobody; plain text is never a mention.
    let before = items_of(&a, "document_mention").await.len();
    let (doc3, rev3) = doc_of(&a, vec![plain_para("start")]).await;
    doc_put(
        &a,
        &doc3,
        rev3,
        vec![mention_para(&a.user_id, "me "), plain_para("@bob")],
    )
    .await;
    assert_eq!(items_of(&a, "document_mention").await.len(), before);
    assert!(items_of(&b, "document_mention").await.len() == 1);
    // Access that comes later: a later edit notifies the person now allowed.
    let _ = (doc, rev);
    // The item is live to the reader and can be marked read.
    let mut wb = b.live().await;
    let (doc4, rev4) = doc_of(&a, vec![plain_para("start")]).await;
    doc_share(&a, &doc4, &b.user_id).await;
    doc_put(&a, &doc4, rev4, vec![mention_para(&b.user_id, "live ")]).await;
    assert!(!of_json(&events_of(&quiet(&mut wb).await), "activity_added").is_empty());
    b.wpost("/activity/read", &json!({ "all": true }))
        .await
        .expect_success();
    assert_eq!(
        b.activity("unread=true").await["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[tokio::test]
async fn a_new_comment_notifies_the_author_and_earlier_commenters_who_can_read() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let (doc, _) = doc_of(&a, vec![plain_para("text")]).await;
    doc_share(&a, &doc, &b.user_id).await;
    doc_share(&a, &doc, &c.user_id).await;
    let comment = |who: &Client, text: &str, mentions: Value| {
        let (path, body) = (
            format!("/documents/{doc}/comments"),
            json!({ "text": text, "mentions": mentions }),
        );
        let who = who.clone();
        async move { who.wpost(&path, &body).await }
    };
    // Bob comments: the author hears, nobody else.
    comment(&b, "first", json!([])).await.expect(201);
    let got = items_of(&a, "document_comment").await;
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0]["actor"].as_str(), got[0]["document"]["id"].as_str()),
        (Some(b.user_id.as_str()), Some(doc.as_str()))
    );
    assert!(got[0]["comment"].as_str().is_some());
    assert!(
        items_of(&b, "document_comment").await.is_empty(),
        "not the commenter"
    );
    assert!(
        items_of(&c, "document_comment").await.is_empty(),
        "not yet involved"
    );
    // Carol comments: the author and the earlier commenter hear.
    comment(&c, "second", json!([])).await.expect(201);
    assert_eq!(items_of(&a, "document_comment").await.len(), 2);
    assert_eq!(items_of(&b, "document_comment").await.len(), 1);
    assert!(items_of(&c, "document_comment").await.is_empty());
    // A mention is one item, not two, and it is for readers only.
    let r = comment(&a, "for bob", json!([b.user_id]))
        .await
        .expect(201)
        .json();
    assert_eq!(r["mentions"], json!([b.user_id]));
    assert_eq!(items_of(&b, "document_mention").await.len(), 1);
    assert_eq!(
        items_of(&b, "document_comment").await.len(),
        1,
        "no extra comment item for bob"
    );
    assert_eq!(
        items_of(&c, "document_comment").await.len(),
        1,
        "carol is an earlier commenter"
    );
    // Editing the text keeps the mention: no new item; a new mention notifies.
    let cid = r["id"].as_str().unwrap().to_owned();
    let patch = |body: Value| {
        let path = format!("/documents/{doc}/comments/{cid}");
        let a = a.clone();
        async move { a.wpatch(&path, &body).await }
    };
    patch(json!({ "text": "for bob, edited" }))
        .await
        .expect(200);
    assert_eq!(items_of(&b, "document_mention").await.len(), 1);
    patch(json!({ "text": "bob and carol", "mentions": [b.user_id, c.user_id] }))
        .await
        .expect(200);
    assert_eq!(
        items_of(&b, "document_mention").await.len(),
        1,
        "bob is not told twice"
    );
    assert_eq!(items_of(&c, "document_mention").await.len(), 1);
    // A person without access is not told, and a bad list is refused.
    let (private, _) = doc_of(&a, vec![plain_para("secret")]).await;
    doc_share(&a, &private, &b.user_id).await;
    b.wpost(
        &format!("/documents/{private}/comments"),
        &json!({ "text": "psst", "mentions": [c.user_id] }),
    )
    .await
    .expect(201);
    assert_eq!(
        items_of(&c, "document_mention").await.len(),
        1,
        "carol cannot read it"
    );
    b.wpost(
        &format!("/documents/{private}/comments"),
        &json!({ "text": "x", "mentions": "carol" }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    // Losing access hides the item.
    let shares = a
        .wget(&format!("/documents/{doc}/shares"))
        .await
        .expect(200)
        .json();
    let carol_share = shares["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["user"] == c.user_id)
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    a.wdelete(&format!("/documents/{doc}/shares/{carol_share}"))
        .await
        .expect_success();
    assert!(items_of(&c, "document_mention").await.is_empty());
}

#[tokio::test]
async fn a_document_shared_with_the_workspace_reads_or_edits() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let d = new_doc(&a, "Handbook").await;
    let id = s(&d, "id");
    b.wget(&format!("/documents/{id}")).await.expect(404);
    // The body names exactly one target.
    a.wpost(
        &format!("/documents/{id}/shares"),
        &json!({ "workspace": true, "user": b.user_id, "permission": "read" }),
    )
    .await
    .expect(400);
    a.wpost(
        &format!("/documents/{id}/shares"),
        &json!({ "workspace": true, "permission": "maybe" }),
    )
    .await
    .expect(400);
    let sh = a
        .wpost(
            &format!("/documents/{id}/shares"),
            &json!({ "workspace": true, "permission": "read" }),
        )
        .await
        .expect(201)
        .json();
    assert_eq!(sh["workspace"], true);
    assert_eq!(sh["permission"], "read");
    for x in [&b, &c] {
        let g = x.wget(&format!("/documents/{id}")).await.expect(200).json();
        assert_eq!(g["can_edit"], false);
    }
    b.wput(
        &format!("/documents/{id}/content"),
        &json!({ "revision": 1, "content": { "blocks": [para("no")] } }),
    )
    .await
    .expect(403);
    // It is listed under "shared" for everyone but the author.
    let shared = b.wget("/documents?scope=shared").await.json();
    assert!(
        shared["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == id.as_str())
    );
    // Sharing again changes the permission (200, same share).
    let again = a
        .wpost(
            &format!("/documents/{id}/shares"),
            &json!({ "workspace": true, "permission": "edit" }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(again["id"], sh["id"]);
    let g = c.wget(&format!("/documents/{id}")).await.json();
    assert_eq!(g["can_edit"], true);
    b.wput(
        &format!("/documents/{id}/content"),
        &json!({ "revision": 1, "content": { "blocks": [para("yes")] } }),
    )
    .await
    .expect(200);
    let list = a.wget(&format!("/documents/{id}/shares")).await.json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["workspace"], true);
    // Removing it takes the access away.
    a.wdelete(&format!("/documents/{id}/shares/{}", s(&sh, "id")))
        .await
        .expect(204);
    c.wget(&format!("/documents/{id}")).await.expect(404);
}

#[tokio::test]
async fn a_workspace_share_does_not_reach_guests_or_channel_documents() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let d = new_doc(&a, "Open").await;
    let id = s(&d, "id");
    a.wpost(
        &format!("/documents/{id}/shares"),
        &json!({ "workspace": true, "permission": "edit" }),
    )
    .await
    .expect(201);
    b.wget(&format!("/documents/{id}")).await.expect(200);
    // Bob becomes a guest: the share no longer reaches him.
    a.patch_member(&b.user_id, &json!({ "role": "guest" }))
        .await
        .expect(200);
    b.wget(&format!("/documents/{id}")).await.expect(404);
    // A channel document follows its conversation: no workspace share.
    let ch = a
        .wpost(
            "/documents",
            &json!({ "title": "Notes", "conversation": g.id }),
        )
        .await
        .expect(201)
        .json();
    a.wpost(
        &format!("/documents/{}/shares", s(&ch, "id")),
        &json!({ "workspace": true, "permission": "read" }),
    )
    .await
    .expect(400);
}

#[tokio::test]
async fn who_shares_on_is_a_setting_of_the_document() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let d = new_doc(&a, "Spec").await;
    let id = s(&d, "id");
    assert_eq!(d["share_by"], "author");
    a.wpost(
        &format!("/documents/{id}/shares"),
        &json!({ "user": b.user_id, "permission": "edit" }),
    )
    .await
    .expect(201);
    let body = json!({ "user": c.user_id, "permission": "read" });
    // By default only the author (or an admin) shares.
    b.wpost(&format!("/documents/{id}/shares"), &body)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Only the author changes the setting.
    b.wput(
        &format!("/documents/{id}/access"),
        &json!({ "share_by": "editors" }),
    )
    .await
    .expect(403);
    a.wput(
        &format!("/documents/{id}/access"),
        &json!({ "share_by": "nobody" }),
    )
    .await
    .expect(400);
    let acc = a
        .wput(
            &format!("/documents/{id}/access"),
            &json!({ "share_by": "editors" }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(acc["share_by"], "editors");
    assert_eq!(
        a.wget(&format!("/documents/{id}")).await.json()["share_by"],
        "editors"
    );
    // An editor shares on; a reader still may not.
    let r = b
        .wpost(&format!("/documents/{id}/shares"), &body)
        .await
        .expect(201)
        .json();
    c.wpost(
        &format!("/documents/{id}/shares"),
        &json!({ "user": a.user_id, "permission": "read" }),
    )
    .await
    .expect(403);
    // Editors may remove what they can add.
    b.wdelete(&format!("/documents/{id}/shares/{}", s(&r, "id")))
        .await
        .expect(204);
    // Switching it back closes the door again.
    a.wput(
        &format!("/documents/{id}/access"),
        &json!({ "share_by": "author" }),
    )
    .await
    .expect(200);
    b.wpost(&format!("/documents/{id}/shares"), &body)
        .await
        .expect(403);
}

#[tokio::test]
async fn a_channel_document_can_be_limited_to_managers_or_named_editors() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let ch = a
        .create_channel("handbook", "channel", &[&b.user_id, &c.user_id])
        .await;
    a.wpatch(
        &format!("/conversations/{}/members/{}", ch.id, b.user_id),
        &json!({ "role": "manager" }),
    )
    .await
    .expect(200);
    let doc = a
        .wpost(
            "/documents",
            &json!({ "title": "Rules", "conversation": ch.id }),
        )
        .await
        .expect(201)
        .json();
    let id = s(&doc, "id");
    assert_eq!(doc["edit"], "members");
    let put = |x: &Client, rev: u64, t: &str| {
        let x = x.clone();
        let path = format!("/documents/{id}/content");
        let body = json!({ "revision": rev, "content": { "blocks": [para(t)] } });
        async move { x.wput(&path, &body).await }
    };
    // Everyone in the channel edits at first.
    put(&c, 1, "c").await.expect(200);
    // A plain member may not change the rule; a manager may.
    c.wput(
        &format!("/documents/{id}/access"),
        &json!({ "edit": "managers" }),
    )
    .await
    .expect(403);
    a.wput(
        &format!("/documents/{id}/access"),
        &json!({ "edit": "everyone" }),
    )
    .await
    .expect(400);
    b.wput(
        &format!("/documents/{id}/access"),
        &json!({ "edit": "managers" }),
    )
    .await
    .expect(200);
    let seen = c.wget(&format!("/documents/{id}")).await.json();
    assert_eq!(seen["edit"], "managers");
    assert_eq!(seen["can_edit"], false);
    put(&c, 2, "no").await.expect(403);
    assert_eq!(
        b.wget(&format!("/documents/{id}")).await.json()["can_edit"],
        true
    );
    put(&b, 2, "b").await.expect(200);
    // Named editors: only the list (plus managers and admins).
    a.wput(
        &format!("/documents/{id}/access"),
        &json!({ "edit": "list", "editors": [c.user_id] }),
    )
    .await
    .expect(200);
    put(&c, 3, "c2").await.expect(200);
    let acc = a
        .wget(&format!("/documents/{id}/access"))
        .await
        .expect(200)
        .json();
    assert_eq!(acc["edit"], "list");
    assert_eq!(acc["editors"], json!([c.user_id]));
    // Editors must be members of the channel; a list needs at least one entry
    // only when the rule is `list`; a rule other than `list` takes none.
    a.wput(
        &format!("/documents/{id}/access"),
        &json!({ "edit": "list", "editors": ["u_nobody"] }),
    )
    .await
    .expect(400);
    let small = a.create_channel("small", "channel", &[&b.user_id]).await;
    let sdoc = a
        .wpost(
            "/documents",
            &json!({ "title": "S", "conversation": small.id }),
        )
        .await
        .expect(201)
        .json();
    a.wput(
        &format!("/documents/{}/access", s(&sdoc, "id")),
        &json!({ "edit": "list", "editors": [c.user_id] }),
    )
    .await
    .expect(400);
    a.wput(
        &format!("/documents/{id}/access"),
        &json!({ "edit": "managers", "editors": [c.user_id] }),
    )
    .await
    .expect(400);
    // Back to everyone.
    a.wput(
        &format!("/documents/{id}/access"),
        &json!({ "edit": "members" }),
    )
    .await
    .expect(200);
    put(&b, 4, "back").await.expect(200);
    assert_eq!(
        a.wget(&format!("/documents/{id}/access")).await.json()["editors"],
        json!([])
    );
}

#[tokio::test]
async fn a_standalone_document_has_no_edit_rule() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let d = new_doc(&a, "Mine").await;
    let id = s(&d, "id");
    a.wput(
        &format!("/documents/{id}/access"),
        &json!({ "edit": "managers" }),
    )
    .await
    .expect(400);
    let acc = a
        .wget(&format!("/documents/{id}/access"))
        .await
        .expect(200)
        .json();
    assert_eq!(acc["share_by"], "author");
    assert!(acc.get("edit").is_none() || acc["edit"].is_null());
}

#[tokio::test]
async fn a_channel_document_author_loses_access_when_leaving_the_channel() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let p = a.create_channel("ops", "private", &[&b.user_id]).await;
    let r = b
        .wpost(
            "/documents",
            &json!({ "title": "Runbook", "conversation": p.id,
                     "content": { "blocks": [{ "type": "paragraph", "inlines": [
                         { "type": "text", "text": "steps" }] }] } }),
        )
        .await;
    r.expect(201);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let mut ev = b.live().await;
    b.wpost(&format!("/conversations/{}/leave", p.id), &json!({}))
        .await
        .expect(204);
    b.wget(&format!("/documents/{id}")).await.expect(404);
    let frames = quiet_jsons(&mut ev).await;
    assert_eq!(of_kind(&frames, "document_removed").len(), 1, "{frames:?}");
}

#[tokio::test]
async fn removing_and_re_adding_a_mention_does_not_notify_again() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let r = a
        .wpost(
            "/documents",
            &json!({ "title": "Plan", "content": { "blocks": [plain_para("start")] } }),
        )
        .await
        .expect(201)
        .json();
    let doc = r["id"].as_str().unwrap().to_owned();
    let mut rev = r["revision"].as_u64().unwrap();
    a.wpost(
        &format!("/documents/{doc}/shares"),
        &json!({ "user": b.user_id, "permission": "read" }),
    )
    .await
    .expect(201);
    let mut put = async |blocks: Vec<Value>| {
        rev = a
            .wput(
                &format!("/documents/{doc}/content"),
                &json!({ "revision": rev, "content": { "blocks": blocks } }),
            )
            .await
            .expect(200)
            .json()["revision"]
            .as_u64()
            .unwrap();
    };
    put(vec![mention_para(&b.user_id, "hello ")]).await;
    for round in 0..3 {
        put(vec![plain_para(&format!("gone {round}"))]).await;
        put(vec![mention_para(&b.user_id, &format!("back {round} "))]).await;
    }
    let items = b.activity("types=document_mention").await["items"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(items, 1);
}

#[tokio::test]
async fn a_queued_document_push_is_not_sent_to_someone_who_lost_access() {
    let rx = start_receiver(|_| common::auto::Answer::ok()).await;
    let clk = clock();
    let srv = notify_server(&rx, clk.clone()).await;
    srv.state.start_background();
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    for (u, t) in [(&b, "bob-token"), (&c, "carol-token")] {
        u.post_json("/v1/me/push-devices", &device(t))
            .await
            .expect(201);
    }
    let (doc, shares) = doc_shared_with(&a, &[&b, &c]).await;
    for u in [&b, &c] {
        a.wpost(
            &format!("/documents/{doc}/comments"),
            &json!({ "text": "see", "mentions": [u.user_id] }),
        )
        .await
        .expect(201);
    }
    // Bob loses access before the delayed push is sent.
    a.wdelete(&format!("/documents/{doc}/shares/{}", shares[0]))
        .await
        .expect(204);
    srv.advance(&clk, 10);
    let hits = rx.wait_deliveries(1).await;
    srv.advance(&clk, 10);
    let all = rx.deliveries();
    let tokens: Vec<String> = all.iter().map(|h| h.json()["token"].to_string()).collect();
    assert_eq!(tokens, vec!["\"carol-token\""], "{tokens:?} {}", hits.len());
    let text: String = all.iter().map(|h| h.json().to_string()).collect();
    assert!(!text.contains("bob-token"));
}
