//! Scheduled messages (P 9.4, spec 5.6): create, list, edit, delete, send
//! now, delivery through the write path, and failures.

use test_support as common;

use common::convs_people::{SEC, T0, clock, collect_events, events_of, has, quiet, types};
use common::http::TestServer;
use common::kept::{count, texts, wait_newest};
use protocol::ErrorCode;
use serde_json::json;

const DAY: u64 = 86_400 * SEC;

#[tokio::test]
async fn delivered_at_the_time_as_the_author() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let item = a
        .sched_new(&g.id, "good morning", T0 + 60 * SEC)
        .await
        .expect(201)
        .json();
    assert_eq!(item["conversation"], g.id);
    assert_eq!(item["text"], "good morning");
    assert_eq!(item["post_at"], T0 + 60 * SEC);
    assert!(item["failed"].is_null() || item["failed"] == false);
    // Only the author sees it, and only the author is told.
    assert_eq!(a.sched_list().await.len(), 1);
    assert!(b.sched_list().await.is_empty());
    assert_eq!(
        count(&events_of(&quiet(&mut wa).await), "scheduled_changed"),
        1
    );
    assert!(quiet(&mut wb).await.is_empty());
    // Nothing before the time.
    srv.advance(&clk, 59);
    assert!(quiet(&mut wb).await.is_empty());
    assert!(!texts(&b, &g.id).await.contains(&"good morning".to_owned()));
    // At the time: posted by alice through the normal path.
    srv.advance(&clk, 2);
    // Delivery is a background job: wait for its event instead of a quiet
    // window that a loaded machine can outlast.
    let mut evs = collect_events(&mut wb, |evs| has(evs, "message_posted")).await;
    evs.extend(events_of(&quiet(&mut wb).await));
    assert!(has(&evs, "message_posted"), "{:?}", types(&evs));
    assert!(
        !has(&evs, "scheduled_changed"),
        "bob must not hear about alice's list"
    );
    let m = &b.history(&g.id, "").await.messages[0];
    assert_eq!(m.text, "good morning");
    assert_eq!(m.author.as_deref(), Some(a.user_id.as_str()));
    assert!(m.ts >= T0 + 60 * SEC);
    let mut evs = collect_events(&mut wa, |evs| {
        has(evs, "message_posted") && has(evs, "scheduled_changed")
    })
    .await;
    evs.extend(events_of(&quiet(&mut wa).await));
    assert!(
        has(&evs, "message_posted") && has(&evs, "scheduled_changed"),
        "{:?}",
        types(&evs)
    );
    assert!(a.sched_list().await.is_empty());
    // And it is not posted twice.
    srv.advance(&clk, 3600);
    assert_eq!(
        texts(&a, &g.id)
            .await
            .iter()
            .filter(|t| *t == "good morning")
            .count(),
        1
    );
}

#[tokio::test]
async fn time_window_validation_and_idempotency() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    for at in [T0 - 10 * SEC, T0 + SEC, T0 + 4 * SEC, T0 + 121 * DAY] {
        let e = a
            .sched_new(&g.id, "x", at)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
        assert_eq!(e.error.detail["field"], "post_at");
    }
    a.sched_new(&g.id, "edge", T0 + 120 * DAY).await.expect(201);
    a.sched_new(&g.id, "soon", T0 + 6 * SEC).await.expect(201);
    a.post_json(
        &a.wpath("/scheduled"),
        &json!({"conversation": g.id, "post_at": T0 + 60 * SEC}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    a.sched_new("c_nope", "x", T0 + 60 * SEC)
        .await
        .expect_error(404, ErrorCode::NotFound);
    let body = json!({"conversation": g.id, "text": "once", "post_at": T0 + 60 * SEC, "idempotency_key": "s1"});
    let first = a
        .post_json(&a.wpath("/scheduled"), &body)
        .await
        .expect(201)
        .json();
    let again = a.post_json(&a.wpath("/scheduled"), &body).await;
    assert_eq!(again.json()["id"], first["id"]);
    assert_eq!(a.sched_list().await.len(), 3);
    // Not a member of a private channel: not found; not a member of a public one: not_member.
    let b = srv.client("bob").await;
    let sec = a.create_channel("hidden", "private", &[]).await;
    b.sched_new(&sec.id, "x", T0 + 60 * SEC)
        .await
        .expect_error(404, ErrorCode::NotFound);
    let open = a.create_channel("open", "channel", &[]).await;
    b.sched_new(&open.id, "x", T0 + 60 * SEC)
        .await
        .expect_error(403, ErrorCode::NotMember);
}

#[tokio::test]
async fn edit_delete_and_send_now() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let one = a
        .sched_new(&g.id, "first", T0 + 60 * SEC)
        .await
        .expect(201)
        .json();
    let id = one["id"].as_str().unwrap();
    let path = a.wpath(&format!("/scheduled/{id}"));
    // Edit text and time.
    let e = a
        .patch_json(
            &path,
            &json!({"text": "changed", "post_at": T0 + 120 * SEC}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(
        (e["text"].as_str(), e["post_at"].as_u64()),
        (Some("changed"), Some(T0 + 120 * SEC))
    );
    a.patch_json(&path, &json!({"post_at": T0 + 1}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Others cannot see, edit or delete it.
    b.patch_json(&b.wpath(&format!("/scheduled/{id}")), &json!({"text": "x"}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    b.delete(&b.wpath(&format!("/scheduled/{id}")))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // The edited time holds: nothing at the old one.
    srv.advance(&clk, 90);
    assert!(!texts(&a, &g.id).await.contains(&"changed".to_owned()));
    srv.advance(&clk, 40);
    assert!(wait_newest(&a, &g.id, "changed").await);
    // Delete cancels.
    let two = a
        .sched_new(&g.id, "never", T0 + 500 * SEC)
        .await
        .expect(201)
        .json();
    let id2 = two["id"].as_str().unwrap();
    a.delete(&a.wpath(&format!("/scheduled/{id2}")))
        .await
        .expect(204);
    srv.advance(&clk, 1000);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!texts(&a, &g.id).await.contains(&"never".to_owned()));
    // Send now.
    let three = a
        .sched_new(&g.id, "right away", T0 + 5000 * SEC)
        .await
        .expect(201)
        .json();
    let id3 = three["id"].as_str().unwrap();
    let mut wb = b.live().await;
    let m = a
        .post_json(&a.wpath(&format!("/scheduled/{id3}/send")), &json!({}))
        .await
        .expect(201)
        .json();
    assert_eq!(m["text"], "right away");
    assert_eq!(m["author"], a.user_id);
    assert!(has(&events_of(&quiet(&mut wb).await), "message_posted"));
    assert!(a.sched_list().await.is_empty());
    a.post_json(&a.wpath(&format!("/scheduled/{id3}/send")), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    srv.advance(&clk, 10_000);
    assert_eq!(
        texts(&a, &g.id)
            .await
            .iter()
            .filter(|t| *t == "right away")
            .count(),
        1
    );
}

#[tokio::test]
async fn a_thread_reply_can_be_scheduled() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    let r = a
        .post_json(&a.wpath("/scheduled"), &json!({"conversation": g.id, "text": "later reply", "thread_root": root.ts, "post_at": T0 + 30 * SEC}))
        .await
        .expect(201)
        .json();
    assert_eq!(r["thread_root"], root.ts);
    a.post_json(
        &a.wpath("/scheduled"),
        &json!({"conversation": g.id, "text": "x", "thread_root": 99, "post_at": T0 + 30 * SEC}),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    srv.advance(&clk, 31);
    for _ in 0..170 {
        if a.thread(&g.id, root.ts).await.messages.len() > 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    let t = a.thread(&g.id, root.ts).await;
    assert_eq!(t.messages.last().unwrap().text, "later reply");
}

#[tokio::test]
async fn a_failed_delivery_is_marked_and_the_author_is_told() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a
        .create_channel("soon_archived", "channel", &[&b.user_id])
        .await;
    let one = b
        .sched_new(&ch.id, "too late", T0 + 60 * SEC)
        .await
        .expect(201)
        .json();
    let id = one["id"].as_str().unwrap().to_owned();
    // The author leaves another conversation's membership: a private one.
    let p = a.create_channel("tiny", "private", &[&b.user_id]).await;
    let two = b
        .sched_new(&p.id, "gone", T0 + 60 * SEC)
        .await
        .expect(201)
        .json();
    a.patch_conv(&ch.id, &json!({"is_archived": true}))
        .await
        .expect(200);
    a.delete(&a.wpath(&format!("/conversations/{}/members/{}", p.id, b.user_id)))
        .await
        .expect(204);
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    srv.advance(&clk, 61);
    let evs = events_of(&quiet(&mut wb).await);
    assert!(has(&evs, "scheduled_changed"), "{:?}", types(&evs));
    assert!(!has(&evs, "message_posted"));
    assert!(!has(&events_of(&quiet(&mut wa).await), "scheduled_changed"));
    let list = b.sched_list().await;
    assert_eq!(list.len(), 2);
    for it in &list {
        assert_eq!(it["failed"], true, "{it}");
        assert!(it["failure"].as_str().is_some_and(|s| !s.is_empty()));
    }
    assert!(!texts(&a, &ch.id).await.contains(&"too late".to_owned()));
    // It is not retried while nothing changes.
    srv.advance(&clk, 7200);
    assert_eq!(b.sched_list().await.len(), 2);
    // Delete the failed one; editing with a new time rearms it once the cause is gone.
    b.delete(&b.wpath(&format!("/scheduled/{}", two["id"].as_str().unwrap())))
        .await
        .expect(204);
    a.patch_conv(&ch.id, &json!({"is_archived": false}))
        .await
        .expect(200);
    let r = b
        .patch_json(
            &b.wpath(&format!("/scheduled/{id}")),
            &json!({"post_at": T0 + 8000 * SEC}),
        )
        .await
        .expect(200)
        .json();
    assert!(r["failed"].is_null() || r["failed"] == false);
    srv.advance(&clk, 1000);
    assert!(wait_newest(&a, &ch.id, "too late").await);
}
