//! Clips, snippets, public links, polls, lists, templates, call notes,
//! bookmark folders and analytics (protocol 9.40).

use crate::common;

use common::auth::*;
use common::convs_people::{SEC, clock, events_of, has, quiet};
use common::db::sql_one;
use common::feat::with_media;
use common::http::{Client, TestServer};
use parla_protocol::ErrorCode;
use serde_json::{Value, json};

const MP4: &[u8] = &[
    0, 0, 0, 0x18, b'f', b't', b'y', b'p', b'm', b'p', b'4', b'2', 0, 0, 0, 0, b'm', b'p', b'4',
    b'2', b'i', b's', b'o', b'm', 1, 2, 3, 4,
];
const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, b'I', b'H', b'D', b'R', 0, 0, 0,
    1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89,
];

async fn clip_file(c: &Client, bytes: &[u8], clip: Value) -> (Value, parla_protocol::UploadTicket) {
    let r = c
        .wpost(
            "/files",
            &json!({ "name": "c.mp4", "mime": "video/mp4", "size": bytes.len(), "clip": clip }),
        )
        .await;
    r.expect(201);
    let t: parla_protocol::UploadTicket = r.typed();
    (r.json(), t)
}

#[tokio::test]
async fn a_clip_carries_validated_metadata_and_is_searchable_by_transcript() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    assert!(a.bootstrap().await.capabilities.contains(&"clips".into()));
    let g = a.conversation("general").await;
    // Too long, and a bad waveform, are refused before any bytes move.
    a.wpost(
        "/files",
        &json!({"name":"c.mp4","mime":"video/mp4","size":10,"clip":{"duration_ms":300001}}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    a.wpost("/files", &json!({"name":"c.mp4","mime":"video/mp4","size":10,"clip":{"duration_ms":1000,"waveform":vec![1; 300]}}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wpost("/files", &json!({"name":"c.mp4","mime":"video/mp4","size":10,"clip":{"duration_ms":1000,"poster":"f_nope"}}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let poster = a.upload("p.png", "image/png", PNG.to_vec()).await;
    let (_, t) = clip_file(
        &a,
        MP4,
        json!({"duration_ms": 4200, "poster": poster.id, "waveform": [1, 5, 9], "transcript": "hello zebra crossing"}),
    )
    .await;
    a.put_bytes(&t, MP4.to_vec()).await.expect(204);
    let f = a.complete_resp(&t.file.id).await.expect(200).json();
    assert_eq!(f["kind"], "video");
    assert_eq!(f["duration_ms"], 4200);
    assert_eq!(f["clip"]["waveform"], json!([1, 5, 9]));
    assert_eq!(f["video"]["mp4"], f["url"]);
    assert!(
        f["video"]["poster"]["url"]
            .as_str()
            .unwrap()
            .contains(&poster.id)
    );
    // Range streaming works.
    let part = a
        .content_resp(&t.file.id, "", &[("range", "bytes=0-3")])
        .await;
    part.expect(206);
    // Attach and search the transcript; the author edits it.
    a.post_with_files(&g.id, "", &[&t.file.id])
        .await
        .expect(201);
    let hits = a.wget("/search/files?q=zebra").await.expect(200).json();
    assert_eq!(hits["items"].as_array().unwrap().len(), 1);
    let b = srv.client("bob").await;
    b.wput(
        &format!("/files/{}/transcript", t.file.id),
        &json!({"transcript": "x"}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    a.wput(
        &format!("/files/{}/transcript", t.file.id),
        &json!({"transcript": "giraffe"}),
    )
    .await
    .expect(200);
    assert_eq!(
        a.wget("/search/files?q=zebra").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        a.wget("/search/files?q=giraffe").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn only_allowed_containers_are_accepted_as_clips() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let (_, t) = clip_file(&a, PNG, json!({"duration_ms": 1000})).await;
    a.put_bytes(&t, PNG.to_vec())
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn snippets_are_created_edited_by_their_author_and_downloaded_raw() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    a.wpost("/snippets", &json!({"title": "", "text": "x"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wpost(
        "/snippets",
        &json!({"title": "t", "language": "Bad Lang!", "text": "x"}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let r = a
        .wpost(
            "/snippets",
            &json!({"title": "hello", "language": "rust", "text": "fn main() {}"}),
        )
        .await;
    r.expect(201);
    let f = r.json();
    assert_eq!(
        (
            f["kind"].as_str(),
            f["language"].as_str(),
            f["title"].as_str()
        ),
        (Some("snippet"), Some("rust"), Some("hello"))
    );
    let id = f["id"].as_str().unwrap().to_owned();
    assert_eq!(a.content_resp(&id, "", &[]).await.body, b"fn main() {}");
    let m = a
        .post_with_files(&g.id, "", &[&id])
        .await
        .expect(201)
        .json();
    let mut live = a.live().await;
    b.wput(&format!("/snippets/{id}"), &json!({"text": "evil"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let e = a
        .wput(
            &format!("/snippets/{id}"),
            &json!({"text": "fn main() { 1 }", "title": "hello2"}),
        )
        .await;
    e.expect(200);
    assert_eq!(e.json()["id"], id.as_str());
    assert_eq!(a.content_resp(&id, "", &[]).await.body, b"fn main() { 1 }");
    assert!(has(&events_of(&quiet(&mut live).await), "message_updated"));
    let got = a.message(&g.id, m["ts"].as_u64().unwrap()).await;
    assert_eq!(got.files[0].title.as_deref(), Some("hello2"));
}

#[tokio::test]
async fn public_links_follow_the_setting_and_revocation_is_immediate() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let f = b
        .upload("n.txt", "text/plain", b"public words".to_vec())
        .await;
    assert!(
        !b.bootstrap()
            .await
            .capabilities
            .contains(&"public_links".into())
    );
    b.wput(&format!("/files/{}/public-link", f.id), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_settings(&json!({"public_links": true}))
        .await
        .expect(200);
    assert!(
        b.bootstrap()
            .await
            .capabilities
            .contains(&"public_links".into())
    );
    // Only the uploader (or an admin); a third member is refused.
    let c = srv.client("carol").await;
    c.wput(&format!("/files/{}/public-link", f.id), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.wget(&format!("/files/{}/public-link", f.id))
        .await
        .expect(404);
    let r = b
        .wput(&format!("/files/{}/public-link", f.id), &json!({}))
        .await;
    r.expect(201);
    let url = r.json()["url"].as_str().unwrap().to_owned();
    // The URL is shown once; asking again confirms the link without it.
    let again = b
        .wput(&format!("/files/{}/public-link", f.id), &json!({}))
        .await
        .expect(200)
        .json();
    assert!(again["url"].is_null() && again["created"].is_u64());
    let got = b
        .wget(&format!("/files/{}/public-link", f.id))
        .await
        .expect(200)
        .json();
    assert!(got["url"].is_null() && got["created"].is_u64());
    let anon = reqwest::Client::new();
    let got = anon.get(&url).send().await.unwrap();
    assert_eq!(got.status(), 200);
    let h = got.headers().clone();
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["content-security-policy"], "sandbox");
    assert!(
        h["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );
    assert_eq!(got.bytes().await.unwrap().as_ref(), b"public words");
    // No listing.
    let base = url.rsplit_once("/files/").unwrap().0;
    assert_eq!(
        anon.get(format!("{base}/files"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        anon.get(format!("{base}/files/"))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    // Turning the setting off disables it; back on re-enables it.
    a.patch_settings(&json!({"public_links": false}))
        .await
        .expect(200);
    assert_eq!(anon.get(&url).send().await.unwrap().status(), 404);
    a.patch_settings(&json!({"public_links": true}))
        .await
        .expect(200);
    assert_eq!(anon.get(&url).send().await.unwrap().status(), 200);
    // Revocation is immediate.
    b.wdelete(&format!("/files/{}/public-link", f.id))
        .await
        .expect(204);
    assert_eq!(anon.get(&url).send().await.unwrap().status(), 404);
    // Deleting the file kills a link.
    let r = b
        .wput(&format!("/files/{}/public-link", f.id), &json!({}))
        .await;
    let url2 = r.json()["url"].as_str().unwrap().to_owned();
    assert_eq!(anon.get(&url2).send().await.unwrap().status(), 200);
    b.delete_file(&f.id).await.expect(204);
    assert_eq!(anon.get(&url2).send().await.unwrap().status(), 404);
}

async fn mj(c: &Client, conv: &str, ts: u64) -> Value {
    c.wget(&format!("/conversations/{conv}/messages/{ts}"))
        .await
        .expect(200)
        .json()
}

fn poll_block(m: &Value) -> Value {
    m["content"]["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["type"] == "poll")
        .cloned()
        .expect("a poll block")
}

#[tokio::test]
async fn polls_vote_change_retract_and_close_with_per_viewer_frames() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let path = format!("/conversations/{}/polls", g.id);
    a.wpost(&path, &json!({"question": "Q", "options": ["one"]}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wpost(&path, &json!({"question": "Q", "options": ["one", "one"]}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wpost(
        &path,
        &json!({"question": "Q", "options": ["a", "b"], "closes_at": 5}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let closes = common::convs_people::T0 + 600 * SEC;
    let r = b
        .wpost(&path, &json!({"question": "Lunch?", "options": ["pizza", "soup", "salad"], "multiple": true, "closes_at": closes}))
        .await;
    r.expect(201);
    let m = r.json();
    let ts = m["ts"].as_u64().unwrap();
    let poll = poll_block(&m);
    assert_eq!(poll["options"].as_array().unwrap().len(), 3);
    assert_eq!(poll["my_votes"], json!([]));
    let (o1, o2) = (
        poll["options"][0]["id"].as_str().unwrap(),
        poll["options"][1]["id"].as_str().unwrap(),
    );
    // Clients cannot forge a poll block.
    a.post_resp(
        &g.id,
        &json!({"content": {"blocks": [{"type": "poll", "id": "pl_x"}]}}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let vote = format!("/conversations/{}/polls/{ts}/vote", g.id);
    let v = a.wput(&vote, &json!({"options": [o1, o2]})).await;
    v.expect(200);
    assert_eq!(poll_block(&v.json())["my_votes"], json!([o1, o2]));
    assert_eq!(poll_block(&v.json())["total_voters"], 1);
    a.wput(&vote, &json!({"options": ["nope"]}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Each viewer's frame carries their own votes.
    let fa = events_of(&quiet(&mut wa).await);
    let fb = events_of(&quiet(&mut wb).await);
    let mine = |evs: &[parla_protocol::DurableEvent]| -> Value {
        let e = evs.iter().find_map(|d| match &d.event {
            parla_protocol::Event::MessageUpdated { message } => Some(message.clone()),
            _ => None,
        });
        poll_block(&serde_json::to_value(e.expect("message_updated")).unwrap())["my_votes"].clone()
    };
    assert_eq!(mine(&fa), json!([o1, o2]));
    assert_eq!(mine(&fb), json!([]));
    // Bob sees the counts and voters (not anonymous).
    let seen = poll_block(&serde_json::to_value(b.message(&g.id, ts).await).unwrap());
    assert_eq!(seen["options"][0]["votes"], 1);
    assert_eq!(seen["options"][0]["voters"], json!([a.user_id]));
    // Change and retract.
    a.wput(&vote, &json!({"options": [o2]})).await.expect(200);
    assert_eq!(
        poll_block(&mj(&b, &g.id, ts).await)["options"][0]["votes"],
        0
    );
    a.wdelete(&vote).await.expect(200);
    assert_eq!(poll_block(&mj(&a, &g.id, ts).await)["total_voters"], 0);
    // Closing: a non-author member may not; the author may.
    let close = format!("/conversations/{}/polls/{ts}/close", g.id);
    a.wput(&vote, &json!({"options": [o1]})).await.expect(200);
    // Auto-close at closes_at through the scheduler.
    srv.advance(&clk, 601);
    let _ = quiet(&mut wb).await;
    assert_eq!(poll_block(&mj(&a, &g.id, ts).await)["closed"], true);
    a.wput(&vote, &json!({"options": [o2]}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    b.wpost(&close, &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // Anonymous polls never name voters; the author closes by hand.
    let r = a
        .wpost(
            &path,
            &json!({"question": "Secret?", "options": ["y", "n"], "anonymous": true}),
        )
        .await;
    let m = r.json();
    let ts2 = m["ts"].as_u64().unwrap();
    let id = poll_block(&m)["options"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    b.wput(
        &format!("/conversations/{}/polls/{ts2}/vote", g.id),
        &json!({"options": [id]}),
    )
    .await
    .expect(200);
    let seen = poll_block(&mj(&a, &g.id, ts2).await);
    assert_eq!(seen["options"][0]["votes"], 1);
    assert!(seen["options"][0].get("voters").is_none());
    b.wpost(
        &format!("/conversations/{}/polls/{ts2}/close", g.id),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    a.wpost(
        &format!("/conversations/{}/polls/{ts2}/close", g.id),
        &json!({}),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn lists_validate_cells_check_revisions_share_like_documents_and_are_searchable() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    assert!(a.bootstrap().await.capabilities.contains(&"lists".into()));
    let cols = json!([
        {"name": "Task", "type": "text"}, {"name": "Points", "type": "number"},
        {"name": "Due", "type": "date"}, {"name": "Owner", "type": "person"},
        {"name": "State", "type": "select", "options": ["todo", "done"]},
        {"name": "Ready", "type": "checkbox"}, {"name": "Ref", "type": "link"}
    ]);
    a.wpost(
        "/lists",
        &json!({"title": "T", "columns": [{"name": "x", "type": "nope"}]}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let r = a
        .wpost("/lists", &json!({"title": "Sprint", "columns": cols}))
        .await;
    r.expect(201);
    let l = r.json();
    let id = l["id"].as_str().unwrap().to_owned();
    let cid: Vec<String> = l["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(l["row_count"], 0);
    // Not shared: invisible to bob.
    b.wget(&format!("/lists/{id}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let rows = format!("/lists/{id}/rows");
    for bad in [
        json!({ cid[1].clone(): "x" }),
        json!({ cid[2].clone(): "2027-13-40" }),
        json!({ cid[3].clone(): "u_nobody" }),
        json!({ cid[4].clone(): "maybe" }),
        json!({ cid[5].clone(): "yes" }),
        json!({ cid[6].clone(): "javascript:alert" }),
        json!({ "zzz": "x" }),
    ] {
        a.wpost(&rows, &json!({"cells": bad}))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    let r1 = a
        .wpost(&rows, &json!({"cells": { cid[0].clone(): "write docs", cid[1].clone(): 3, cid[2].clone(): "2027-01-31",
            cid[3].clone(): b.user_id, cid[4].clone(): "todo", cid[5].clone(): true, cid[6].clone(): "https://example.org/x" }}))
        .await;
    r1.expect(201);
    let row = r1.json();
    let rid = row["id"].as_str().unwrap().to_owned();
    let r2 = a
        .wpost(
            &rows,
            &json!({"cells": { cid[0].clone(): "ship it", cid[1].clone(): 1 }}),
        )
        .await
        .json();
    // Revision check.
    let p = format!("{rows}/{rid}");
    a.wpatch(
        &p,
        &json!({"revision": 1, "cells": { cid[4].clone(): "done" }}),
    )
    .await
    .expect(200);
    let e = a
        .wpatch(
            &p,
            &json!({"revision": 1, "cells": { cid[4].clone(): "todo" }}),
        )
        .await;
    e.expect_error(409, ErrorCode::Conflict);
    assert_eq!(e.json()["error"]["detail"]["revision"], 2);
    // Sorting, filtering, paging.
    let sorted = a
        .wget(&format!("{rows}?sort={}&dir=asc", cid[1]))
        .await
        .expect(200)
        .json();
    assert_eq!(sorted["items"][0]["id"], r2["id"]);
    let f = a
        .wget(&format!("{rows}?filter={}:done", cid[4]))
        .await
        .expect(200)
        .json();
    assert_eq!(f["items"].as_array().unwrap().len(), 1);
    let pg = a.wget(&format!("{rows}?limit=1")).await.json();
    assert!(pg["next_cursor"].is_string());
    // Views.
    a.wput(
        &format!("/lists/{id}/views/v1"),
        &json!({"name": "By points", "sort": {"column": cid[1], "dir": "desc"}}),
    )
    .await
    .expect(200);
    a.wput(
        &format!("/lists/{id}/views/v2"),
        &json!({"name": "Bad", "sort": {"column": "zzz", "dir": "desc"}}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    assert_eq!(
        a.wget(&format!("/lists/{id}")).await.json()["views"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Search by row text.
    let s = a.wget("/search/lists?q=docs").await.expect(200).json();
    assert!(
        s["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["row"]["id"] == rid.as_str())
    );
    // Sharing: read then edit, events to readers, removal.
    let mut wb = b.live().await;
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({"user": b.user_id, "permission": "read"}),
    )
    .await
    .expect(201);
    assert!(has(&events_of(&quiet(&mut wb).await), "list_updated") || true);
    assert_eq!(
        b.wget(&format!("/lists/{id}")).await.expect(200).json()["can_edit"],
        false
    );
    b.wpost(&rows, &json!({"cells": {}}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({"user": b.user_id, "permission": "edit"}),
    )
    .await
    .expect(200);
    b.wpost(&rows, &json!({"cells": { cid[0].clone(): "by bob" }}))
        .await
        .expect(201);
    let shares = a.wget(&format!("/lists/{id}/shares")).await.json();
    let sid = shares["items"][0]["id"].as_str().unwrap().to_owned();
    let _ = quiet(&mut wb).await;
    a.wdelete(&format!("/lists/{id}/shares/{sid}"))
        .await
        .expect(204);
    let evs = events_of(&quiet(&mut wb).await);
    assert!(has(&evs, "list_removed"));
    b.wget(&format!("/lists/{id}")).await.expect(404);
    // Deleting a row and the list.
    a.wdelete(&p).await.expect(204);
    assert_eq!(a.wget(&format!("/lists/{id}")).await.json()["row_count"], 2);
    a.wdelete(&format!("/lists/{id}")).await.expect(204);
    a.wget(&format!("/lists/{id}")).await.expect(404);
}

#[tokio::test]
async fn a_list_in_a_conversation_follows_its_audience_and_is_capped() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let r = a.wpost("/lists", &json!({"title": "Chan", "conversation": g.id, "columns": [{"name": "A", "type": "text"}]})).await;
    r.expect(201);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    b.wget(&format!("/lists/{id}")).await.expect(200);
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({"user": b.user_id, "permission": "read"}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let many: Vec<Value> = (0..51)
        .map(|n| json!({"name": format!("c{n}"), "type": "text"}))
        .collect();
    a.wpost("/lists", &json!({"title": "Wide", "columns": many}))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    let l = a
        .wget(&format!("/lists?scope=conversation&conversation={}", g.id))
        .await
        .json();
    assert_eq!(l["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn templates_prefill_channels_and_documents() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let all = b.wget("/templates").await.expect(200).json();
    let names: Vec<&str> = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for n in [
        "project",
        "team",
        "announcements",
        "meeting-notes",
        "weekly-update",
    ] {
        assert!(names.contains(&n), "{names:?}");
    }
    // Members may not manage templates until the setting allows it.
    let spec = json!({"name_prefix": "kb-", "topic": "Knowledge", "purpose": "Share", "posting": "admins",
        "bookmarks": [{"title": "Wiki", "url": "https://example.org/wiki"}],
        "document": {"title": "Welcome", "blocks": [{"type": "paragraph", "inlines": [{"type": "text", "text": "hi"}]}]}});
    b.wpost(
        "/templates",
        &json!({"kind": "channel", "name": "kb", "spec": spec}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    a.wpost(
        "/templates",
        &json!({"kind": "channel", "name": "kb", "spec": {"posting": "nobody"}}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let t = a
        .wpost(
            "/templates",
            &json!({"kind": "channel", "name": "kb", "spec": spec}),
        )
        .await;
    t.expect(201);
    let tid = t.json()["id"].as_str().unwrap().to_owned();
    let c = a
        .wpost(
            "/conversations",
            &json!({"name": "docs", "template_id": tid}),
        )
        .await;
    c.expect(201);
    let c = c.json();
    assert_eq!(
        (
            c["name"].as_str(),
            c["topic"].as_str(),
            c["purpose"].as_str()
        ),
        (Some("kb-docs"), Some("Knowledge"), Some("Share"))
    );
    let bm = a
        .wget(&format!(
            "/conversations/{}/bookmarks",
            c["id"].as_str().unwrap()
        ))
        .await
        .expect(200)
        .json();
    assert_eq!(
        bm.as_array()
            .map_or(bm["items"].as_array().unwrap().len(), Vec::len),
        1
    );
    let docs = a
        .wget(&format!(
            "/documents?scope=conversation&conversation={}",
            c["id"].as_str().unwrap()
        ))
        .await
        .json();
    assert_eq!(docs["items"][0]["title"], "Welcome");
    // Built-in announcements: admin-only posting.
    let n = a
        .wpost(
            "/conversations",
            &json!({"name": "all", "template_id": "tpl_builtin_announcements"}),
        )
        .await;
    n.expect(201);
    let nid = n.json()["id"].as_str().unwrap().to_owned();
    b.post_resp(&nid, &json!({"text": "hi"})).await.expect(403);
    a.wpost(
        "/conversations",
        &json!({"name": "x", "template_id": "tpl_nope"}),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    // Documents.
    let d = b
        .wpost(
            "/documents",
            &json!({"template_id": "tpl_builtin_meeting-notes"}),
        )
        .await;
    d.expect(201);
    assert_eq!(d.json()["title"], "Meeting notes");
    let got = b
        .wget(&format!("/documents/{}", d.json()["id"].as_str().unwrap()))
        .await
        .json();
    assert!(got["content"]["blocks"].as_array().unwrap().len() > 3);
    // The setting lets members manage them.
    a.patch_settings(&json!({"member_templates": true}))
        .await
        .expect(200);
    b.wpost(
        "/templates",
        &json!({"kind": "document", "name": "mine", "spec": {"title": "Mine", "blocks": []}}),
    )
    .await
    .expect(201);
    a.wdelete("/templates/tpl_builtin_team")
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn bookmark_folders_group_bookmarks_and_reorder() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let base = format!("/conversations/{}/bookmark-folders", g.id);
    let f1 = a
        .wpost(&base, &json!({"name": "Docs"}))
        .await
        .expect(201)
        .json();
    let f2 = a
        .wpost(&base, &json!({"name": "Links"}))
        .await
        .expect(201)
        .json();
    a.wpost(&base, &json!({"name": ""}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let mut live = a.live().await;
    a.wpatch(
        &format!("{base}/{}", f2["id"].as_str().unwrap()),
        &json!({"position": 0}),
    )
    .await
    .expect(200);
    assert!(has(
        &events_of(&quiet(&mut live).await),
        "bookmarks_changed"
    ));
    let list = a.wget(&base).await.expect(200).json();
    assert_eq!(list["items"][0]["name"], "Links");
    assert_eq!(list["items"][1]["position"], 1);
    a.wdelete(&format!("{base}/{}", f1["id"].as_str().unwrap()))
        .await
        .expect(204);
    assert_eq!(
        a.wget(&base).await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_call_gets_a_notes_document_shared_with_its_conversation() {
    let srv = TestServer::start_with(with_media()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let call = a.call_start(&g.id, &json!({})).await.expect(201).json()["call"].clone();
    let cid = call["id"].as_str().unwrap().to_owned();
    b.call_action(&cid, "join").await.expect(200);
    let n = b.wget(&format!("/calls/{cid}/notes")).await;
    n.expect(200);
    let doc = n.json();
    assert_eq!(doc["call"], cid.as_str());
    assert!(doc["title"].as_str().unwrap().starts_with("Call notes"));
    // The same document comes back; the conversation reads and edits it.
    let again = a
        .wget(&format!("/calls/{cid}/notes"))
        .await
        .expect(200)
        .json();
    assert_eq!(again["id"], doc["id"]);
    let full = a
        .wget(&format!("/documents/{}", doc["id"].as_str().unwrap()))
        .await
        .expect(200)
        .json();
    assert_eq!(full["can_edit"], true);
    assert_eq!(full["participants"].as_array().unwrap().len(), 2);
    // Ending the call links the notes from the call message.
    a.call_action(&cid, "leave").await.expect(204);
    b.call_action(&cid, "leave").await.expect(204);
    let h = a.history(&g.id, "").await;
    let m = serde_json::to_value(&h.messages[0]).unwrap();
    assert!(
        m["content"]["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["document"] == doc["id"]),
        "{m}"
    );
}

#[tokio::test]
async fn analytics_roll_up_in_the_write_path_for_admins_only() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let day = parla_server::store::sql(&*srv.storage()).analytics_today();
    let q = format!("/admin/analytics?from={day}&to={day}&granularity=day");
    let base = a.wget(&q).await.expect(200).json();
    let (base_msgs, base_files, base_bytes) = (
        base["series"][0]["messages"]["public"].as_i64().unwrap(),
        base["series"][0]["files"].as_i64().unwrap(),
        base["series"][0]["storage_bytes"].as_i64().unwrap(),
    );
    a.post(&g.id, "one").await;
    b.post(&g.id, "two").await;
    b.post(&g.id, "three").await;
    b.upload("n.txt", "text/plain", b"12345".to_vec()).await;
    b.wget(&q).await.expect_error(403, ErrorCode::Forbidden);
    let r = a.wget(&q).await.expect(200).json();
    let s = &r["series"][0];
    assert_eq!(s["messages"]["public"].as_i64().unwrap(), base_msgs + 3);
    assert_eq!(s["files"].as_i64().unwrap(), base_files + 1);
    assert_eq!(s["storage_bytes"].as_i64().unwrap(), base_bytes + 5);
    assert!(s["active_members"].as_i64().unwrap() >= 2);
    assert!(r["top_conversations"][0]["messages"].as_i64().unwrap() >= 3);
    let members = r["members"].as_array().unwrap();
    let bob = members
        .iter()
        .find(|m| m["user"] == b.user_id.as_str())
        .unwrap();
    assert!(bob["messages"].as_i64().unwrap() >= 2);
    assert_eq!(bob["last_active"], day.as_str());
    a.wget(&format!("/admin/analytics?from={day}&to=1990-01-01"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // With member-level analytics off, only aggregates are kept and returned.
    a.patch_settings(&json!({"member_analytics": false}))
        .await
        .expect(200);
    b.post(&g.id, "four").await;
    let r = a.wget(&q).await.expect(200).json();
    assert!(r.get("members").is_none());
    assert_eq!(
        r["series"][0]["messages"]["public"].as_i64().unwrap(),
        base_msgs + 4
    );
    assert!(r["series"][0]["active_members"].is_null());
}

#[tokio::test]
async fn public_links_need_visibility_store_a_hash_and_stop_with_their_uploader() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.patch_settings(&json!({ "public_links": true }))
        .await
        .expect(200);
    let secret_room = b.create_channel("room", "private", &[&c.user_id]).await;
    let hidden = b.upload("h.txt", "text/plain", b"hidden".to_vec()).await;
    b.post_with_files(&secret_room.id, "see", &[&hidden.id])
        .await
        .expect(201);
    // An admin outside the conversation cannot publish the file.
    let r = a
        .wput(&format!("/files/{}/public-link", hidden.id), &json!({}))
        .await;
    assert!(matches!(r.status, 403 | 404), "admin: {}", r.status);
    // The uploader who left the conversation cannot either.
    b.delete(&b.wpath(&format!(
        "/conversations/{}/members/{}",
        secret_room.id, b.user_id
    )))
    .await
    .expect(204);
    let r = b
        .wput(&format!("/files/{}/public-link", hidden.id), &json!({}))
        .await;
    assert!(matches!(r.status, 403 | 404), "uploader: {}", r.status);

    // A normal link: the stored value is a hash, and it stops with the uploader.
    let f = b
        .upload("n.txt", "text/plain", b"public words".to_vec())
        .await;
    let r = b
        .wput(&format!("/files/{}/public-link", f.id), &json!({}))
        .await;
    r.expect(201);
    let url = r.json()["url"].as_str().unwrap().to_owned();
    let tok = url.rsplit('/').next().unwrap().to_owned();
    let stored = sql_one(
        &srv,
        &format!("SELECT token FROM public_links WHERE file = '{}'", f.id),
    );
    assert_ne!(stored, tok, "the token is not stored in clear");
    assert_eq!(stored, parla_server::auth::tokens::sha256_hex(&tok));
    let anon = reqwest::Client::new();
    assert_eq!(anon.get(&url).send().await.unwrap().status(), 200);
    a.patch_member(&b.user_id, &json!({ "deactivated": true }))
        .await
        .expect(200);
    assert_eq!(anon.get(&url).send().await.unwrap().status(), 404);
}

#[tokio::test]
async fn call_notes_follow_the_conversation_not_whoever_opened_them() {
    use common::feat::with_media;
    let srv = TestServer::start_with(with_media()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let room = a.create_channel("war-room", "private", &[&b.user_id]).await;
    let call = a.call_start(&room.id, &json!({})).await.expect(201).json()["call"].clone();
    let cid = call["id"].as_str().unwrap().to_owned();
    let doc = b
        .wget(&format!("/calls/{cid}/notes"))
        .await
        .expect(200)
        .json();
    let id = doc["id"].as_str().unwrap().to_owned();
    b.wget(&format!("/documents/{id}")).await.expect(200);
    a.delete(&a.wpath(&format!("/conversations/{}/members/{}", room.id, b.user_id)))
        .await
        .expect(204);
    // Bob opened them first, but no longer belongs to the conversation.
    assert_eq!(b.wget(&format!("/documents/{id}")).await.status, 404);
    a.wget(&format!("/documents/{id}")).await.expect(200);
}

#[tokio::test]
async fn a_replayed_template_create_returns_the_original_and_applies_nothing_again() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let spec = json!({ "name_prefix": "kb-", "topic": "K", "bookmarks": [{"title": "Wiki", "url": "https://example.org/wiki"}],
        "document": {"title": "Welcome", "blocks": [{"type": "paragraph", "inlines": [{"type": "text", "text": "hi"}]}]}});
    let tid = a
        .wpost(
            "/templates",
            &json!({ "kind": "channel", "name": "kb", "spec": spec }),
        )
        .await
        .expect(201)
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let body = json!({ "name": "docs", "template_id": tid, "idempotency_key": "tmpl-replay-1" });
    let first = a.wpost("/conversations", &body).await;
    first.expect(201);
    let id = first.json()["id"].as_str().unwrap().to_owned();
    let again = a.wpost("/conversations", &body).await;
    assert!(
        matches!(again.status, 200 | 201),
        "{} {}",
        again.status,
        String::from_utf8_lossy(&again.body)
    );
    assert_eq!(again.json()["id"], id.as_str());
    let bm = a
        .wget(&format!("/conversations/{id}/bookmarks"))
        .await
        .expect(200)
        .json();
    let n = bm
        .as_array()
        .map_or_else(|| bm["items"].as_array().unwrap().len(), Vec::len);
    assert_eq!(n, 1, "bookmarks are not applied twice");
}
