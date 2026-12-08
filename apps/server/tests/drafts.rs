//! Drafts synced across devices (P 9.6).

use crate::common;

use common::convs_people::{events_of, has, quiet};
use common::feat::{event_names, of_json};
use common::http::TestServer;
use parla_protocol::ErrorCode;
use serde_json::json;

#[tokio::test]
async fn put_get_delete_list_with_events_only_for_the_author() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (mut wa, mut wa2, mut wb) = (a.live().await, a.live().await, b.live().await);
    assert!(a.bootstrap().await.capabilities.contains(&"drafts".into()));
    let path = format!("/conversations/{}/draft", g.id);

    a.wget(&path).await.expect_error(404, ErrorCode::NotFound);
    let r = a.wput(&path, &json!({"text": "first idea"})).await;
    r.expect(200);
    let d = r.json();
    assert_eq!(
        (d["revision"].as_u64(), d["text"].as_str()),
        (Some(1), Some("first idea"))
    );
    assert_eq!(d["conversation"], g.id.as_str());
    assert!(d["thread_root"].is_null());
    let id = d["id"].as_str().unwrap().to_owned();
    // Both of Alice's sockets hear it, nobody else does.
    for w in [&mut wa, &mut wa2] {
        let evs = events_of(&quiet(w).await);
        let ch = of_json(&evs, "draft_changed");
        assert_eq!(ch.len(), 1, "{:?}", event_names(&evs));
        assert_eq!(ch[0]["draft"]["revision"], 1);
        assert_eq!(ch[0]["draft"]["id"], id.as_str());
    }
    assert!(
        events_of(&quiet(&mut wb).await).is_empty(),
        "bob hears nothing"
    );

    // Next revision, same id.
    let d = a
        .wput(&path, &json!({"text": "second", "revision": 1}))
        .await
        .expect(200)
        .json();
    assert_eq!(
        (d["revision"].as_u64(), d["id"].as_str()),
        (Some(2), Some(id.as_str()))
    );
    let _ = quiet(&mut wa).await;
    // Stale revision: 409 with the current draft in the detail.
    let e = a
        .wput(&path, &json!({"text": "stale", "revision": 1}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(e.error.detail["draft"]["text"], "second");
    assert_eq!(e.error.detail["draft"]["revision"], 2);
    assert!(
        events_of(&quiet(&mut wa).await).is_empty(),
        "a conflict changes nothing"
    );
    // A client that thinks there is none, while there is one, conflicts too.
    a.wput(&path, &json!({"text": "blind"}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // Bob has his own, separate draft in the same conversation.
    assert!(
        b.wget(&format!("/conversations/{}/draft", g.id))
            .await
            .status
            == 404
    );
    b.wput(&path, &json!({"text": "bob's"})).await.expect(200);
    assert_eq!(a.wget(&path).await.expect(200).json()["text"], "second");

    // Thread drafts are separate.
    let root = a.post(&g.id, "root").await;
    let tr = a
        .wput(
            &path,
            &json!({"text": "reply idea", "thread_root": root.ts}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(tr["thread_root"], root.ts);
    assert_ne!(tr["id"], id.as_str());
    a.wget(&format!("{path}?thread_root={}", root.ts))
        .await
        .expect(200);

    let list = a.wget("/drafts").await.expect(200).json();
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert_eq!(list["items"][0]["text"], "reply idea", "newest first");
    let page = a.wget("/drafts?limit=1").await.expect(200).json();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    let next = page["next_cursor"].as_str().unwrap();
    let page2 = a
        .wget(&format!("/drafts?limit=1&cursor={next}"))
        .await
        .expect(200)
        .json();
    assert_eq!(page2["items"][0]["text"], "second");

    // Delete, idempotently, with an event carrying null.
    let _ = quiet(&mut wa).await;
    a.wdelete(&path).await.expect(204);
    let evs = events_of(&quiet(&mut wa).await);
    assert!(of_json(&evs, "draft_changed")[0]["draft"].is_null());
    a.wdelete(&path).await.expect(204);
    assert!(
        events_of(&quiet(&mut wa).await).is_empty(),
        "nothing deleted, nothing said"
    );
    a.wget(&path).await.expect_error(404, ErrorCode::NotFound);
    // After deletion a new draft starts at revision 1 again.
    let d = a
        .wput(&path, &json!({"text": "again"}))
        .await
        .expect(200)
        .json();
    assert_eq!(d["revision"], 1);
}

#[tokio::test]
async fn posting_with_the_draft_id_clears_it_and_only_that_one() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let path = format!("/conversations/{}/draft", g.id);
    let d = a
        .wput(&path, &json!({"text": "ship it"}))
        .await
        .expect(200)
        .json();
    let id = d["id"].as_str().unwrap().to_owned();
    let mut wa = a.live().await;
    let mut wb = b.live().await;
    // Bob naming Alice's draft changes nothing of hers.
    b.post_resp(&g.id, &json!({"text": "x", "draft_id": id}))
        .await
        .expect(201);
    a.wget(&path).await.expect(200);
    let _ = quiet(&mut wa).await;
    // A draft for another target is left alone.
    let other = a.conversation("random").await;
    a.post_resp(&other.id, &json!({"text": "elsewhere", "draft_id": id}))
        .await
        .expect(201);
    a.wget(&path).await.expect(200);
    let _ = quiet(&mut wa).await;
    // The right target clears it, in the same commit, with the event.
    let m = a
        .post_resp(&g.id, &json!({"text": "ship it", "draft_id": id}))
        .await
        .expect(201)
        .typed::<parla_protocol::Message>();
    assert_eq!(m.text, "ship it");
    a.wget(&path).await.expect_error(404, ErrorCode::NotFound);
    let evs = events_of(&quiet(&mut wa).await);
    assert!(has(&evs, "message_posted"));
    let ch = of_json(&evs, "draft_changed");
    assert_eq!(ch.len(), 1);
    assert!(ch[0]["draft"].is_null());
    assert!(!has(&events_of(&quiet(&mut wb).await), "draft_changed"));
    // An unknown id is ignored.
    a.post_resp(&g.id, &json!({"text": "y", "draft_id": "dr_nope"}))
        .await
        .expect(201);
}

#[tokio::test]
async fn limits_membership_and_cleanup() {
    let srv = TestServer::start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let leads = a.conversation("leads").await;
    // Not a member of a private conversation.
    c.wput(
        &format!("/conversations/{}/draft", leads.id),
        &json!({"text": "x"}),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    let g = a.conversation("general").await;
    let path = format!("/conversations/{}/draft", g.id);
    let big = "x".repeat(70_000);
    a.wput(&path, &json!({"text": big}))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    a.wput(&path, &json!({"text": "t", "files": ["f_1","f_2","f_3","f_4","f_5","f_6","f_7","f_8","f_9","f_10","f_11"]}))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    a.wput(&path, &json!({"text": "t", "files": ["f_nope"]}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // The cap on drafts per user.
    let mut made = 0;
    let mut hit = false;
    for i in 0..205 {
        let r = a
            .wput(&path, &json!({"text": "t", "thread_root": 1_000_000 + i}))
            .await;
        if r.status == 413 {
            hit = true;
            break;
        }
        made += 1;
    }
    assert!(hit && made <= 200, "made {made}");
    // Leaving removes the draft, with an event for the user.
    let ch = a.create_channel("temp", "channel", &[]).await;
    let (b, _) = (srv.client("bob").await, 0);
    b.wpost(&format!("/conversations/{}/join", ch.id), &json!({}))
        .await
        .expect(200);
    let p = format!("/conversations/{}/draft", ch.id);
    b.wput(&p, &json!({"text": "will go"})).await.expect(200);
    let mut wb = b.live().await;
    b.wpost(&format!("/conversations/{}/leave", ch.id), &json!({}))
        .await
        .expect(204);
    let evs = events_of(&quiet(&mut wb).await);
    assert!(
        of_json(&evs, "draft_changed")
            .iter()
            .any(|e| e["draft"].is_null())
    );
    b.wget(&p).await.expect_error(404, ErrorCode::NotFound);
    assert!(
        b.wget("/drafts").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
