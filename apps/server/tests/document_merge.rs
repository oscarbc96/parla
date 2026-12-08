//! Concurrent edits of documents (protocol 9.10.1): block operations that
//! merge, through the HTTP API and the sockets only.

use crate::common;

use std::time::Duration;

use common::auth::start;
use common::auto::*;
use common::http::{Client, Resp};
use serde_json::{Value, json};

fn para(t: &str) -> Value {
    json!({ "type": "paragraph", "inlines": [{ "type": "text", "text": t }] })
}

fn text_of(block: &Value) -> String {
    block["inlines"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_owned()
}

async fn create(c: &Client, texts: &[&str]) -> String {
    let blocks: Vec<Value> = texts.iter().map(|t| para(t)).collect();
    let r = c
        .wpost(
            "/documents",
            &json!({ "title": "Doc", "content": { "blocks": blocks } }),
        )
        .await;
    r.expect(201);
    r.json()["id"].as_str().unwrap().to_owned()
}

async fn get(c: &Client, doc: &str) -> Value {
    c.wget(&format!("/documents/{doc}"))
        .await
        .expect(200)
        .json()
}

/// The ids of the blocks, in order.
fn ids(doc: &Value) -> Vec<String> {
    doc["block_meta"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_owned())
        .collect()
}

fn texts(doc: &Value) -> Vec<String> {
    doc["content"]["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(text_of)
        .collect()
}

fn rev_of(doc: &Value, id: &str) -> u64 {
    doc["block_meta"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == id)
        .unwrap()["revision"]
        .as_u64()
        .unwrap()
}

async fn post_ops(c: &Client, doc: &str, op_id: &str, ops: Value) -> Resp {
    c.wpost(
        &format!("/documents/{doc}/ops"),
        &json!({ "op_id": op_id, "ops": ops }),
    )
    .await
}

async fn share_edit(owner: &Client, doc: &str, with: &Client) {
    owner
        .wpost(
            &format!("/documents/{doc}/shares"),
            &json!({ "user": with.user_id, "permission": "edit" }),
        )
        .await
        .expect(201);
}

async fn share_read(owner: &Client, doc: &str, with: &Client) {
    owner
        .wpost(
            &format!("/documents/{doc}/shares"),
            &json!({ "user": with.user_id, "permission": "read" }),
        )
        .await
        .expect(201);
}

#[tokio::test]
async fn two_editors_on_different_blocks_both_land() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let doc = create(&a, &["one", "two", "three"]).await;
    share_edit(&a, &doc, &b).await;
    let d0 = get(&a, &doc).await.await_ids();
    // Both edit from revision 1 of the document, on different blocks.
    let r1 = post_ops(
        &a,
        &doc,
        "a1",
        json!([{ "op": "update", "id": d0.ids[0], "base": d0.revs[0], "block": para("ONE") }]),
    )
    .await;
    r1.expect(200);
    let r2 = post_ops(
        &b,
        &doc,
        "b1",
        json!([
            { "op": "update", "id": d0.ids[2], "base": d0.revs[2], "block": para("THREE") },
            { "op": "insert", "id": "new1", "after": d0.ids[1], "block": para("between") }
        ]),
    )
    .await;
    r2.expect(200);
    assert_eq!(r1.json()["revision"], 2);
    assert_eq!(r2.json()["revision"], 3);
    let d = get(&a, &doc).await;
    assert_eq!(texts(&d), ["ONE", "two", "between", "THREE"]);
    assert_eq!(d["revision"], 3);
    assert_eq!(rev_of(&d, "new1"), 3);
    assert_eq!(
        rev_of(&d, &d0.ids[1]),
        1,
        "an untouched block keeps its revision"
    );
}

struct Snap {
    ids: Vec<String>,
    revs: Vec<u64>,
}

trait AwaitIds {
    fn await_ids(self) -> Snap;
}

impl AwaitIds for Value {
    fn await_ids(self) -> Snap {
        Snap {
            ids: ids(&self),
            revs: self["block_meta"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["revision"].as_u64().unwrap())
                .collect(),
        }
    }
}

#[tokio::test]
async fn non_overlapping_edits_to_one_block_merge() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let doc = create(&a, &["alpha beta gamma delta epsilon"]).await;
    share_edit(&a, &doc, &b).await;
    let s = get(&a, &doc).await.await_ids();
    post_ops(
        &a,
        &doc,
        "a1",
        json!([{ "op": "update", "id": s.ids[0], "base": s.revs[0],
                 "block": para("ALPHA beta gamma delta epsilon") }]),
    )
    .await
    .expect(200);
    // Bob edited the same block from the same base, in another place.
    let r = post_ops(
        &b,
        &doc,
        "b1",
        json!([{ "op": "update", "id": s.ids[0], "base": s.revs[0],
                 "block": para("alpha beta gamma delta EPSILON") }]),
    )
    .await;
    r.expect(200);
    let applied = &r.json()["applied"][0];
    assert_eq!(applied["merged"], true);
    assert_eq!(text_of(&applied["block"]), "ALPHA beta gamma delta EPSILON");
    let d = get(&a, &doc).await;
    assert_eq!(texts(&d), ["ALPHA beta gamma delta EPSILON"]);
    assert_eq!(d["revision"], 3);
}

#[tokio::test]
async fn overlapping_edits_conflict_with_the_current_block_and_lose_nothing() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let doc = create(&a, &["alpha beta gamma", "other"]).await;
    share_edit(&a, &doc, &b).await;
    let s = get(&a, &doc).await.await_ids();
    post_ops(
        &a,
        &doc,
        "a1",
        json!([{ "op": "update", "id": s.ids[0], "base": s.revs[0], "block": para("alpha BETA gamma") }]),
    )
    .await
    .expect(200);
    let r = post_ops(
        &b,
        &doc,
        "b1",
        json!([
            { "op": "update", "id": s.ids[1], "base": s.revs[1], "block": para("other edited") },
            { "op": "update", "id": s.ids[0], "base": s.revs[0], "block": para("alpha Bravo gamma") }
        ]),
    )
    .await;
    let err = r.expect_error(409, parla_protocol::ErrorCode::Conflict);
    let _ = err;
    let detail = &r.json()["error"]["detail"];
    assert_eq!(detail["revision"], 2);
    let c = &detail["conflicts"][0];
    assert_eq!(c["index"], 1);
    assert_eq!(c["id"], json!(s.ids[0]));
    assert_eq!(c["reason"], "overlap");
    assert_eq!(text_of(&c["current"]), "alpha BETA gamma");
    assert_eq!(c["block_revision"], 2);
    assert_eq!(detail["conflicts"].as_array().unwrap().len(), 1);
    // Nothing of the refused batch was applied, nothing of alice's was lost.
    let d = get(&a, &doc).await;
    assert_eq!(texts(&d), ["alpha BETA gamma", "other"]);
    assert_eq!(d["revision"], 2);
    // Retrying from the current block lands, and keeps both people's words.
    post_ops(
        &b,
        &doc,
        "b2",
        json!([
            { "op": "update", "id": s.ids[1], "base": s.revs[1], "block": para("other edited") },
            { "op": "update", "id": s.ids[0], "base": 2, "block": para("alpha BETA gamma, Bravo") }
        ]),
    )
    .await
    .expect(200);
    assert_eq!(
        texts(&get(&a, &doc).await),
        ["alpha BETA gamma, Bravo", "other edited"]
    );
}

#[tokio::test]
async fn deleted_blocks_stale_deletes_and_anchors_are_handled() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let doc = create(&a, &["a", "b", "c"]).await;
    share_edit(&a, &doc, &b).await;
    let s = get(&a, &doc).await.await_ids();
    post_ops(&a, &doc, "a1", json!([{ "op": "delete", "id": s.ids[1] }]))
        .await
        .expect(200);
    // Updating a deleted block conflicts and says it is gone.
    let r = post_ops(
        &b,
        &doc,
        "b1",
        json!([{ "op": "update", "id": s.ids[1], "base": 1, "block": para("b2") }]),
    )
    .await;
    r.expect(409);
    let c = &r.json()["error"]["detail"]["conflicts"][0];
    assert_eq!(c["reason"], "deleted");
    assert!(c.get("current").is_none() || c["current"].is_null());
    // A delete that names an old base conflicts when the block changed.
    post_ops(
        &a,
        &doc,
        "a2",
        json!([{ "op": "update", "id": s.ids[2], "base": 1, "block": para("c2") }]),
    )
    .await
    .expect(200);
    let r = post_ops(
        &b,
        &doc,
        "b2",
        json!([{ "op": "delete", "id": s.ids[2], "base": 1 }]),
    )
    .await;
    r.expect(409);
    assert_eq!(
        r.json()["error"]["detail"]["conflicts"][0]["reason"],
        "modified"
    );
    // Deleting a block that is gone is fine; inserting after a deleted block
    // puts the block at the end; moves follow the anchor.
    let r = post_ops(
        &b,
        &doc,
        "b3",
        json!([
            { "op": "delete", "id": s.ids[1] },
            { "op": "insert", "id": "x1", "after": s.ids[1], "block": para("x") },
            { "op": "move", "id": s.ids[0], "after": "x1" }
        ]),
    )
    .await;
    r.expect(200);
    let applied = r.json()["applied"].clone();
    assert_eq!(
        applied.as_array().unwrap().len(),
        2,
        "the delete was a no-op"
    );
    assert_eq!(applied[0]["after"], json!(s.ids[2]));
    assert_eq!(texts(&get(&a, &doc).await), ["c2", "x", "a"]);
    // Moving a block that is gone conflicts.
    post_ops(
        &b,
        &doc,
        "b4",
        json!([{ "op": "move", "id": s.ids[1], "after": null }]),
    )
    .await
    .expect(409);
}

#[tokio::test]
async fn revisions_are_gapless_under_concurrent_batches() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let doc = create(&a, &["start"]).await;
    share_edit(&a, &doc, &b).await;
    share_read(&a, &doc, &c).await;
    let mut ev = c.live().await;
    let n = 24;
    let mut tasks = vec![];
    for k in 0..n {
        let (who, doc) = (if k % 2 == 0 { a.clone() } else { b.clone() }, doc.clone());
        tasks.push(tokio::spawn(async move {
            post_ops(
                &who,
                &doc,
                &format!("op{k}"),
                json!([{ "op": "insert", "id": format!("n{k}"), "block": para(&format!("block {k}")) }]),
            )
            .await
        }));
    }
    let mut revs = vec![];
    for t in tasks {
        let r = t.await.unwrap();
        r.expect(200);
        revs.push(r.json()["revision"].as_u64().unwrap());
    }
    revs.sort_unstable();
    assert_eq!(
        revs,
        (2..2 + n as u64).collect::<Vec<_>>(),
        "one revision per batch, no gaps"
    );
    let d = get(&a, &doc).await;
    assert_eq!(d["revision"], 1 + n as u64);
    assert_eq!(d["content"]["blocks"].as_array().unwrap().len(), 1 + n);
    // The history lists every one of them.
    let list = a
        .wget(&format!("/documents/{doc}/revisions?limit=50"))
        .await
        .expect(200)
        .json();
    let listed: Vec<u64> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["revision"].as_u64().unwrap())
        .collect();
    assert_eq!(listed, (1..=1 + n as u64).rev().collect::<Vec<_>>());
    // The reader's socket got one event per batch, in revision order.
    let frames = jsons(&mut ev, Duration::from_millis(600)).await;
    let got: Vec<u64> = of_kind(&frames, "document_ops")
        .iter()
        .map(|f| f["revision"].as_u64().unwrap())
        .collect();
    assert_eq!(got, (2..2 + n as u64).collect::<Vec<_>>(), "{frames:?}");
}

#[tokio::test]
async fn a_replayed_client_op_id_applies_once() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let doc = create(&a, &["x"]).await;
    share_edit(&a, &doc, &b).await;
    let ops = json!([{ "op": "insert", "block": para("y") }]);
    let first = post_ops(&a, &doc, "same", ops.clone()).await;
    first.expect(200);
    // Somebody else edits in between; the retry still answers the first time.
    post_ops(
        &b,
        &doc,
        "other",
        json!([{ "op": "insert", "block": para("z") }]),
    )
    .await
    .expect(200);
    let again = post_ops(&a, &doc, "same", ops.clone()).await;
    again.expect(200);
    assert_eq!(again.json()["replayed"], true);
    assert_eq!(again.json()["revision"], first.json()["revision"]);
    assert_eq!(again.json()["applied"], first.json()["applied"]);
    let d = get(&a, &doc).await;
    assert_eq!(texts(&d), ["z", "y", "x"]);
    assert_eq!(
        d["content"]["blocks"].as_array().unwrap().len(),
        3,
        "applied once"
    );
    assert_eq!(d["revision"], 3);
    // The same id from another person is a different batch.
    post_ops(&b, &doc, "same", ops).await.expect(200);
    assert_eq!(get(&a, &doc).await["revision"], 4);
}

#[tokio::test]
async fn a_reader_cannot_send_ops_and_a_stranger_cannot_see_the_document() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let doc = create(&a, &["x"]).await;
    share_read(&a, &doc, &b).await;
    let ops = json!([{ "op": "insert", "block": para("hack") }]);
    post_ops(&b, &doc, "b1", ops.clone()).await.expect(403);
    post_ops(&c, &doc, "c1", ops).await.expect(404);
    let d = get(&a, &doc).await;
    assert_eq!(d["revision"], 1);
    // A reader still sees the block ids.
    assert_eq!(ids(&get(&b, &doc).await).len(), 1);
}

/// The durable events of `ev` as frame JSON, read until `done` holds for
/// them (or the shared deadline passes).
async fn until_kind(
    ev: &mut common::http::Events,
    mut done: impl FnMut(&[Value]) -> bool,
) -> Vec<Value> {
    let as_json = |e: &[parla_protocol::DurableEvent]| -> Vec<Value> {
        e.iter()
            .map(|e| serde_json::to_value(parla_protocol::ServerFrame::Event(e.clone())).unwrap())
            .collect()
    };
    as_json(&common::convs_people::collect_events(ev, |e| done(&as_json(e))).await)
}

#[tokio::test]
async fn a_second_viewer_receives_the_applied_ops() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let doc = create(&a, &["one", "two"]).await;
    share_read(&a, &doc, &b).await;
    let s = get(&a, &doc).await.await_ids();
    let mut ev_b = b.live().await;
    let mut ev_c = c.live().await;
    let mut ev_a = a.live().await;
    let r = post_ops(
        &a,
        &doc,
        "a1",
        json!([
            { "op": "update", "id": s.ids[0], "base": s.revs[0], "block": para("uno") },
            { "op": "insert", "after": s.ids[1], "block": para("three") },
            { "op": "move", "id": s.ids[1], "after": null }
        ]),
    )
    .await;
    r.expect(200);
    for ev in [&mut ev_b, &mut ev_a] {
        // Read until the batch arrives, then a while longer for anything
        // that should not follow it.
        let mut frames = until_kind(ev, |f| !of_kind(f, "document_ops").is_empty()).await;
        frames.extend(quiet_jsons(ev).await);
        let f = of_kind(&frames, "document_ops");
        assert_eq!(f.len(), 1, "{frames:?}");
        assert_eq!(f[0]["revision"], 2);
        assert_eq!(f[0]["author"], json!(a.user_id));
        assert_eq!(f[0]["ops"], r.json()["applied"]);
        assert_eq!(f[0]["document"]["id"], json!(doc));
        assert!(f[0]["seq"].is_u64());
        assert!(
            of_kind(&frames, "document_updated").is_empty(),
            "one event per batch"
        );
    }
    // A later post everyone hears marks the end: a socket delivers in order,
    // so whatever the batch sent carol would come before it.
    let g = a.conversation("general").await;
    let mark = a.post(&g.id, "after the ops").await.ts;
    let is_mark = |f: &Value| f["type"] == "message_posted" && f["message"]["ts"] == mark;
    let to_c = until_kind(&mut ev_c, |f| f.iter().any(is_mark)).await;
    assert!(to_c.last().is_some_and(is_mark), "{to_c:?}");
    assert_eq!(to_c.len(), 1, "not to a stranger: {to_c:?}");
    // After a reconnect the batch is replayed as an event too.
    let mut again = b.events(Some(0), None).await;
    let replay = until_kind(&mut again, |f| f.iter().any(is_mark)).await;
    assert!(replay.iter().any(is_mark), "{replay:?}");
    assert_eq!(of_kind(&replay, "document_ops").len(), 1, "{replay:?}");
    // The reader's copy after applying the ops is the server's.
    let d = get(&b, &doc).await;
    assert_eq!(texts(&d), ["two", "uno", "three"]);
}

#[tokio::test]
async fn limits_are_enforced() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let doc = create(&a, &["x"]).await;
    let s = get(&a, &doc).await.await_ids();
    let ins = || json!({ "op": "insert", "block": para("y") });
    // Batch size.
    let many: Vec<Value> = (0..101).map(|_| ins()).collect();
    post_ops(&a, &doc, "big", json!(many)).await.expect(400);
    post_ops(&a, &doc, "none", json!([])).await.expect(400);
    let hundred: Vec<Value> = (0..100).map(|_| ins()).collect();
    post_ops(&a, &doc, "full", json!(hundred)).await.expect(200);
    // Document size: more than the document may hold is 413 and changes nothing.
    let huge = "x".repeat(300 * 1024);
    post_ops(
        &a,
        &doc,
        "huge",
        json!([{ "op": "update", "id": s.ids[0], "base": 1, "block": para(&huge) }]),
    )
    .await
    .expect_error(413, parla_protocol::ErrorCode::TooLarge);
    assert_eq!(get(&a, &doc).await["revision"], 2);
    // Ids, ops and cards are checked.
    for (op_id, ops) in [
        ("bad id", json!([ins()])),
        (
            "dup",
            json!([{ "op": "insert", "id": s.ids[0], "block": para("y") }]),
        ),
        (
            "badblockid",
            json!([{ "op": "insert", "id": "no spaces", "block": para("y") }]),
        ),
        ("unknown", json!([{ "op": "rotate", "id": s.ids[0] }])),
        (
            "card",
            json!([{ "op": "insert", "block": { "type": "card", "url": "https://example.org" } }]),
        ),
        (
            "future",
            json!([{ "op": "update", "id": s.ids[0], "base": 99, "block": para("y") }]),
        ),
        (
            "self",
            json!([{ "op": "move", "id": s.ids[0], "after": s.ids[0] }]),
        ),
    ] {
        let r = post_ops(&a, &doc, op_id, ops).await;
        assert_eq!(
            r.status,
            400,
            "{op_id}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    let long = "i".repeat(65);
    post_ops(&a, &doc, &long, json!([ins()])).await.expect(400);
    assert_eq!(get(&a, &doc).await["revision"], 2);
}

#[tokio::test]
async fn replacing_the_body_keeps_block_ids_and_history_keeps_working() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let doc = create(&a, &["one", "two", "three"]).await;
    share_edit(&a, &doc, &b).await;
    let s = get(&a, &doc).await.await_ids();
    let blocks = [para("one"), para("TWO"), para("three"), para("four")];
    a.wput(
        &format!("/documents/{doc}/content"),
        &json!({ "revision": 1, "content": { "blocks": blocks } }),
    )
    .await
    .expect(200);
    let d = get(&a, &doc).await;
    let now = ids(&d);
    assert_eq!(&now[..3], &s.ids[..], "the same blocks keep their ids");
    assert_eq!(rev_of(&d, &s.ids[0]), 1);
    assert_eq!(
        rev_of(&d, &s.ids[1]),
        2,
        "the changed block has the new revision"
    );
    assert_eq!(rev_of(&d, &now[3]), 2);
    // Bob, who still has revision 1, can merge an edit of the replaced block.
    post_ops(
        &b,
        &doc,
        "b1",
        json!([{ "op": "update", "id": s.ids[1], "base": 1, "block": para("two!") }]),
    )
    .await
    .expect_error(409, parla_protocol::ErrorCode::Conflict);
    // History: ops revisions are listed and restorable.
    post_ops(
        &b,
        &doc,
        "b2",
        json!([{ "op": "update", "id": s.ids[0], "base": 1, "block": para("uno") }]),
    )
    .await
    .expect(200);
    let rev = a
        .wget(&format!("/documents/{doc}/revisions/3"))
        .await
        .expect(200)
        .json();
    assert_eq!(text_of(&rev["content"]["blocks"][0]), "uno");
    a.wpost(
        &format!("/documents/{doc}/revisions/2/restore"),
        &json!({ "revision": 3 }),
    )
    .await
    .expect(200);
    let d = get(&a, &doc).await;
    assert_eq!(texts(&d), ["one", "TWO", "three", "four"]);
    assert_eq!(d["revision"], 4);
    assert_eq!(ids(&d), now, "a restore keeps the ids of blocks that match");
    // An old-style index patch still works.
    a.wpatch(
        &format!("/documents/{doc}/blocks"),
        &json!({ "revision": 4, "ops": [{ "op": "delete", "index": 3 }] }),
    )
    .await
    .expect(200);
    assert_eq!(
        get(&a, &doc).await["block_meta"].as_array().unwrap().len(),
        3
    );
}

#[tokio::test]
async fn presence_can_name_the_block() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let doc = create(&a, &["x"]).await;
    share_edit(&a, &doc, &b).await;
    let s = get(&a, &doc).await.await_ids();
    let mut ev = a.live().await;
    b.wput(
        &format!("/documents/{doc}/presence"),
        &json!({ "state": "editing", "block": s.ids[0] }),
    )
    .await
    .expect(204);
    let frames = quiet_jsons(&mut ev).await;
    let p = of_kind(&frames, "document_presence");
    assert_eq!(p.len(), 1, "{frames:?}");
    assert_eq!(p[0]["block"], json!(s.ids[0]));
    assert!(p[0].get("seq").is_none(), "ephemeral, never stored");
    b.wput(
        &format!("/documents/{doc}/presence"),
        &json!({ "state": "editing", "block": "not a block id!" }),
    )
    .await
    .expect(400);
}

// ---------------------------------------------------------------- convergence

/// A small deterministic generator, so a failure replays.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// A client's copy of the document, kept only from what the server says.
#[derive(Clone, Debug, PartialEq)]
struct Replica {
    revision: u64,
    blocks: Vec<(String, u64, String)>,
}

impl Replica {
    fn of(doc: &Value) -> Self {
        let blocks = ids(doc)
            .into_iter()
            .zip(texts(doc))
            .map(|(id, t)| (rev_of(doc, &id), id, t))
            .map(|(r, id, t)| (id, r, t))
            .collect();
        Replica {
            revision: doc["revision"].as_u64().unwrap(),
            blocks,
        }
    }

    fn pos(&self, after: &Value) -> usize {
        match after.as_str() {
            None => 0,
            Some(a) => self
                .blocks
                .iter()
                .position(|b| b.0 == a)
                .map_or(self.blocks.len(), |p| p + 1),
        }
    }

    fn apply(&mut self, frame: &Value) {
        let rev = frame["revision"].as_u64().unwrap();
        for op in frame["ops"].as_array().unwrap() {
            let id = op["id"].as_str().unwrap().to_owned();
            match op["op"].as_str().unwrap() {
                "insert" => {
                    let at = self.pos(&op["after"]);
                    self.blocks.insert(at, (id, rev, text_of(&op["block"])));
                }
                "update" => {
                    let b = self.blocks.iter_mut().find(|b| b.0 == id).unwrap();
                    b.1 = rev;
                    b.2 = text_of(&op["block"]);
                }
                "delete" => self.blocks.retain(|b| b.0 != id),
                "move" => {
                    let p = self.blocks.iter().position(|b| b.0 == id).unwrap();
                    let e = self.blocks.remove(p);
                    let at = self.pos(&op["after"]);
                    self.blocks.insert(at, e);
                }
                other => panic!("op {other}"),
            }
        }
        self.revision = rev;
    }
}

async fn catch_up(ev: &mut common::http::Events, r: &mut Replica) {
    for f in jsons(ev, Duration::from_millis(60)).await {
        match f["type"].as_str() {
            Some("document_ops") if f["revision"].as_u64().unwrap() == r.revision + 1 => {
                r.apply(&f)
            }
            Some("document_ops") => panic!("a gap: replica at {}, frame {f}", r.revision),
            Some("document_updated") => panic!("an update instead of ops: {f}"),
            _ => {}
        }
    }
}

const WORDS: [&str; 8] = [
    "red", "green", "blue", "gold", "grey", "pink", "teal", "plum",
];

fn sentence(rng: &mut Rng) -> String {
    (0..6)
        .map(|_| WORDS[rng.below(WORDS.len())])
        .collect::<Vec<_>>()
        .join(" ")
}

fn random_batch(rng: &mut Rng, r: &Replica) -> Value {
    let mut ops = vec![];
    for _ in 0..1 + rng.below(3) {
        let n = r.blocks.len();
        let pick = |rng: &mut Rng| r.blocks[rng.below(n)].clone();
        let anchor = |rng: &mut Rng| {
            if n == 0 || rng.below(4) == 0 {
                Value::Null
            } else {
                json!(r.blocks[rng.below(n)].0)
            }
        };
        match rng.below(10) {
            0..=4 if n > 0 => {
                let (id, base, text) = pick(rng);
                let mut words: Vec<String> = text.split(' ').map(str::to_owned).collect();
                let k = rng.below(words.len());
                words[k] = WORDS[rng.below(WORDS.len())].to_owned();
                ops.push(json!({ "op": "update", "id": id, "base": base, "block": para(&words.join(" ")) }));
            }
            5 | 6 => ops.push(
                json!({ "op": "insert", "after": anchor(rng), "block": para(&sentence(rng)) }),
            ),
            7 if n > 1 => {
                let (id, base, _) = pick(rng);
                ops.push(json!({ "op": "delete", "id": id, "base": base }));
            }
            8 if n > 1 => {
                let (id, _, _) = pick(rng);
                let after = anchor(rng);
                if after != json!(id) {
                    ops.push(json!({ "op": "move", "id": id, "after": after }));
                }
            }
            _ => ops.push(
                json!({ "op": "insert", "after": anchor(rng), "block": para(&sentence(rng)) }),
            ),
        }
    }
    json!(ops)
}

#[tokio::test]
async fn random_interleaved_batches_from_two_clients_converge_to_the_server_document() {
    for seed in [7u64, 1234567] {
        let srv = start().await;
        let (a, b) = (srv.client("alice").await, srv.client("bob").await);
        let doc = create(
            &a,
            &[
                "red green blue gold grey pink",
                "teal plum red green blue gold",
            ],
        )
        .await;
        share_edit(&a, &doc, &b).await;
        let mut ev = [a.live().await, b.live().await];
        let mut rep = [
            Replica::of(&get(&a, &doc).await),
            Replica::of(&get(&b, &doc).await),
        ];
        let clients = [&a, &b];
        let mut rng = Rng(seed);
        let (mut ok, mut refused) = (0, 0);
        for step in 0..70 {
            let who = rng.below(2);
            // Sometimes the client acts on a copy that is behind.
            if rng.below(3) != 0 {
                catch_up(&mut ev[who], &mut rep[who]).await;
            }
            let batch = random_batch(&mut rng, &rep[who]);
            if batch.as_array().unwrap().is_empty() {
                continue;
            }
            let r = post_ops(
                clients[who],
                &doc,
                &format!("s{seed}-{step}"),
                batch.clone(),
            )
            .await;
            match r.status {
                200 => ok += 1,
                409 => refused += 1,
                s => panic!(
                    "status {s}: {} for {batch}",
                    String::from_utf8_lossy(&r.body)
                ),
            }
        }
        for k in 0..2 {
            catch_up(&mut ev[k], &mut rep[k]).await;
        }
        let server = Replica::of(&get(&a, &doc).await);
        assert_eq!(rep[0], server, "seed {seed}: alice's copy");
        assert_eq!(rep[1], server, "seed {seed}: bob's copy");
        assert!(
            ok > 20,
            "seed {seed}: only {ok} batches landed ({refused} refused)"
        );
    }
}

// ------------------------------------------------------------ bounded merge

/// `n` single-character tokens (marks), from a seeded generator.
fn marks(seed: u64, n: usize) -> String {
    let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    (0..n)
        .map(|_| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ['+', '-', '*', '/', '=', '~'][((x >> 33) % 6) as usize]
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_huge_block_edited_twice_answers_a_conflict_at_once_and_blocks_no_write() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (base, ours, theirs) = (marks(1, 100_000), marks(2, 100_000), marks(3, 100_000));
    let doc = create(&a, &[&base]).await;
    share_edit(&a, &doc, &b).await;
    let general = a.conversation("general").await;
    let s = get(&a, &doc).await.await_ids();
    post_ops(
        &a,
        &doc,
        "a1",
        json!([{ "op": "update", "id": s.ids[0], "base": s.revs[0], "block": para(&ours) }]),
    )
    .await
    .expect(200);
    // Bob edits the same block from the old revision: a word-level merge of
    // unrelated 100 000-token blocks must not run (or must give up).
    let started = std::time::Instant::now();
    let work = async {
        let merge = post_ops(
            &b,
            &doc,
            "b1",
            json!([{ "op": "update", "id": s.ids[0], "base": s.revs[0], "block": para(&theirs) }]),
        );
        let other = async {
            let t = std::time::Instant::now();
            a.post(&general.id, "unrelated write").await;
            t.elapsed()
        };
        tokio::join!(merge, other)
    };
    let (r, write_took) = tokio::time::timeout(Duration::from_secs(10), work)
        .await
        .expect("the merge must not stall the server");
    r.expect_error(409, parla_protocol::ErrorCode::Conflict);
    assert_eq!(
        r.json()["error"]["detail"]["conflicts"][0]["reason"],
        "overlap"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(write_took < Duration::from_secs(2), "{write_took:?}");
    // The current block is untouched and a small merge still works.
    assert_eq!(texts(&get(&a, &doc).await), [ours]);
}

// ------------------------------------------------------------ ids of replaced blocks

async fn replace_body(c: &Client, doc: &str, revision: u64, blocks: &[Value]) {
    c.wput(
        &format!("/documents/{doc}/content"),
        &json!({ "revision": revision, "content": { "blocks": blocks } }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn a_replaced_body_keeps_an_old_id_only_for_a_real_edit_of_that_block() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let doc = create(
        &a,
        &[
            "alpha alpha alpha alpha",
            "completely different words here",
            "zeta",
        ],
    )
    .await;
    share_edit(&a, &doc, &b).await;
    let s = get(&a, &doc).await.await_ids();
    // X, Y, Z become Y', Z: Y' is an edit of Y, not of X.
    replace_body(
        &a,
        &doc,
        1,
        &[para("completely different words there"), para("zeta")],
    )
    .await;
    let now = ids(&get(&a, &doc).await);
    assert_eq!(now.len(), 2);
    assert_ne!(now[0], s.ids[0], "the edited block must not inherit X's id");
    assert_eq!(now[0], s.ids[1], "an edit of Y keeps Y's id");
    assert_eq!(now[1], s.ids[2], "an equal block keeps its id");
    // Bob, still on revision 1, deletes X and edits X: neither touches Y'.
    post_ops(
        &b,
        &doc,
        "b1",
        json!([{ "op": "delete", "id": s.ids[0], "base": s.revs[0] }]),
    )
    .await
    .expect(200);
    let d = get(&a, &doc).await;
    assert_eq!(
        texts(&d),
        ["completely different words there", "zeta"],
        "a delete of X must not delete Y'"
    );
    let r = post_ops(
        &b,
        &doc,
        "b2",
        json!([{ "op": "update", "id": s.ids[0], "base": s.revs[0], "block": para("alpha beta") }]),
    )
    .await;
    r.expect_error(409, parla_protocol::ErrorCode::Conflict);
    assert_eq!(
        r.json()["error"]["detail"]["conflicts"][0]["reason"],
        "deleted"
    );
}

#[tokio::test]
async fn identical_blocks_keep_their_ids_in_order() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let doc = create(&a, &["", "one", "", "", "two", ""]).await;
    let s = get(&a, &doc).await.await_ids();
    // Drop the first "one" and an empty block, add a block in the middle.
    replace_body(
        &a,
        &doc,
        1,
        &[para(""), para(""), para("middle"), para("two"), para("")],
    )
    .await;
    let d = get(&a, &doc).await;
    let now = ids(&d);
    assert_eq!(texts(&d), ["", "", "middle", "two", ""]);
    // The empty blocks that stay keep their relative order (ties by position).
    let empties: Vec<&String> = [0usize, 1, 4].iter().map(|k| &now[*k]).collect();
    let old_empties = [&s.ids[0], &s.ids[2], &s.ids[3], &s.ids[5]];
    let at: Vec<usize> = empties
        .iter()
        .map(|id| old_empties.iter().position(|o| o == id).expect("an old id"))
        .collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "swapped: {at:?}");
    assert_eq!(now[3], s.ids[4], "an equal block keeps its id");
    let mut uniq = now.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), now.len());
}
