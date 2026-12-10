//! Saved for later (P 9.4): per-user items, states, due times, paging, and
//! events that reach only the owner's sockets.

use test_support as common;

use common::convs_people::{events_of, has, quiet, types};
use common::http::TestServer;
use common::kept::count;
use protocol::ErrorCode;
use serde_json::json;

#[tokio::test]
async fn save_flag_state_due_and_events_only_for_the_owner() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "keep for later").await;
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let item = b.save(&g.id, m.ts, &json!({})).await.expect(200).json();
    assert_eq!(item["state"], "open");
    assert!(item["saved_at"].as_u64().unwrap() > 0);
    assert_eq!(item["message"]["saved"], true);
    assert_eq!(count(&events_of(&quiet(&mut wb).await), "saved_changed"), 1);
    let evs = events_of(&quiet(&mut wa).await);
    assert!(!has(&evs, "saved_changed"), "alice saw {:?}", types(&evs));
    // The flag is per viewer.
    assert!(b.message(&g.id, m.ts).await.saved);
    assert!(!a.message(&g.id, m.ts).await.saved);
    assert!(b.history(&g.id, "").await.messages.iter().any(|x| x.saved));
    assert!(a.history(&g.id, "").await.messages.iter().all(|x| !x.saved));
    // State and due: absent leaves a field, null clears due.
    let due = common::convs_people::T0 + 3_600_000_000;
    let item = b
        .save(&g.id, m.ts, &json!({"due": due, "state": "done"}))
        .await
        .expect(200)
        .json();
    assert_eq!(
        (item["state"].as_str(), item["due"].as_u64()),
        (Some("done"), Some(due))
    );
    let item = b
        .save(&g.id, m.ts, &json!({"state": "archived"}))
        .await
        .expect(200)
        .json();
    assert_eq!(
        (item["state"].as_str(), item["due"].as_u64()),
        (Some("archived"), Some(due))
    );
    let item = b
        .save(&g.id, m.ts, &json!({"due": null}))
        .await
        .expect(200)
        .json();
    assert!(item["due"].is_null());
    assert_eq!(item["state"], "archived");
    b.save(&g.id, m.ts, &json!({"state": "later"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Alice has her own, separate list.
    assert!(
        a.saved("").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // Unsave, idempotently.
    let _ = quiet(&mut wb).await;
    b.unsave(&g.id, m.ts).await.expect(204);
    assert_eq!(count(&events_of(&quiet(&mut wb).await), "saved_changed"), 1);
    b.unsave(&g.id, m.ts).await.expect(204);
    assert!(quiet(&mut wb).await.is_empty());
    assert!(!b.message(&g.id, m.ts).await.saved);
}

#[tokio::test]
async fn list_pages_filters_by_state_and_hides_what_is_gone() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let secret = a.create_channel("hush", "private", &[&b.user_id]).await;
    let mut ts = vec![];
    for n in 0..5 {
        let m = a.post(&g.id, &format!("m{n}")).await;
        b.save(&g.id, m.ts, &json!({})).await.expect(200);
        ts.push(m.ts);
    }
    b.save(&g.id, ts[0], &json!({"state": "done"}))
        .await
        .expect(200);
    let p = b.saved("limit=2").await.expect(200).json();
    let items = p["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    // Newest saved first.
    assert_eq!(items[0]["message"]["ts"], ts[4]);
    let cur = p["next_cursor"].as_str().unwrap();
    let p2 = b
        .saved(&format!("limit=10&cursor={cur}"))
        .await
        .expect(200)
        .json();
    assert_eq!(p2["items"].as_array().unwrap().len(), 3);
    assert!(p2["next_cursor"].is_null());
    let done = b.saved("state=done").await.expect(200).json();
    assert_eq!(done["items"].as_array().unwrap().len(), 1);
    assert_eq!(done["items"][0]["message"]["ts"], ts[0]);
    b.saved("state=bogus")
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // A deleted message leaves the list.
    a.delete_message(&g.id, ts[1]).await.expect(204);
    assert_eq!(
        b.saved("limit=50").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    // Items of a conversation the user left are not shown, nor saveable.
    let sm = a.post(&secret.id, "secret").await;
    b.save(&secret.id, sm.ts, &json!({})).await.expect(200);
    assert_eq!(
        b.saved("limit=50").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    b.post_json(
        &b.wpath(&format!("/conversations/{}/leave", secret.id)),
        &json!({}),
    )
    .await
    .expect(204);
    assert_eq!(
        b.saved("limit=50").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    b.save(&secret.id, sm.ts, &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    b.save(&g.id, 424242, &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn search_filters_has_pin_and_is_saved() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let one = a.post(&g.id, "budget one").await;
    let two = a.post(&g.id, "budget two").await;
    let _three = a.post(&g.id, "budget three").await;
    a.pin(&g.id, one.ts).await.expect(204);
    b.save(&g.id, two.ts, &json!({})).await.expect(200);
    assert_eq!(a.hit_texts("q=budget&has=pin").await, ["budget one"]);
    assert_eq!(b.hit_texts("q=budget&is=saved").await, ["budget two"]);
    // Saved is per user.
    assert!(a.hit_texts("q=budget&is=saved").await.is_empty());
    assert!(b.hit_texts("is=saved&has=pin").await.is_empty());
    a.unpin(&g.id, one.ts).await.expect(204);
    assert!(a.hit_texts("q=budget&has=pin").await.is_empty());
    b.unsave(&g.id, two.ts).await.expect(204);
    assert!(b.hit_texts("q=budget&is=saved").await.is_empty());
}
