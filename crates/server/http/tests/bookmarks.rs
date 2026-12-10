//! Bookmarks (P 9.4): per-conversation links with order and events.

use test_support as common;

use common::convs_people::{events_of, has, quiet, types};
use common::http::TestServer;
use common::kept::count;
use protocol::ErrorCode;
use serde_json::json;

#[tokio::test]
async fn create_edit_reorder_delete_with_events() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let ch = a.create_channel("links", "private", &[&b.user_id]).await;
    let (mut wb, mut wc) = (b.live().await, c.live().await);
    let one: serde_json::Value = a
        .bookmark_new(
            &ch.id,
            &json!({"title": "Docs", "url": "https://example.org/docs", "emoji": ":book:"}),
        )
        .await
        .expect(201)
        .json();
    assert_eq!(one["title"], "Docs");
    assert_eq!(one["emoji"], ":book:");
    assert_eq!(one["position"], 0);
    let id1 = one["id"].as_str().unwrap().to_owned();
    let two = a
        .bookmark_new(
            &ch.id,
            &json!({"title": "Board", "url": "https://example.org/board"}),
        )
        .await
        .expect(201)
        .json();
    assert_eq!(two["position"], 1);
    let id2 = two["id"].as_str().unwrap().to_owned();
    let three = b
        .bookmark_new(
            &ch.id,
            &json!({"title": "Wiki", "url": "mailto:team@example.org"}),
        )
        .await
        .expect(201)
        .json();
    let id3 = three["id"].as_str().unwrap().to_owned();
    let evs = events_of(&quiet(&mut wb).await);
    assert_eq!(count(&evs, "bookmarks_changed"), 3, "{:?}", types(&evs));
    assert!(
        quiet(&mut wc).await.is_empty(),
        "carol is not in the channel"
    );
    assert_eq!(a.bookmark_titles(&ch.id).await, ["Docs", "Board", "Wiki"]);
    // Edit: title and url; null clears the emoji.
    let p = format!("/conversations/{}/bookmarks/{id1}", ch.id);
    let edited = a
        .patch_json(
            &a.wpath(&p),
            &json!({"title": "Documentation", "emoji": null}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(edited["title"], "Documentation");
    assert!(edited["emoji"].is_null());
    assert_eq!(edited["url"], "https://example.org/docs");
    // Reorder: move the last one to the front; positions stay dense.
    let moved = b
        .patch_json(
            &b.wpath(&format!("/conversations/{}/bookmarks/{id3}", ch.id)),
            &json!({"position": 0}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(moved["position"], 0);
    assert_eq!(
        a.bookmark_titles(&ch.id).await,
        ["Wiki", "Documentation", "Board"]
    );
    let list = a.bookmarks(&ch.id).await.expect(200).json();
    let pos: Vec<i64> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["position"].as_i64().unwrap())
        .collect();
    assert_eq!(pos, [0, 1, 2]);
    // Delete.
    let _ = quiet(&mut wb).await;
    a.delete(&a.wpath(&format!("/conversations/{}/bookmarks/{id2}", ch.id)))
        .await
        .expect(204);
    assert!(has(&events_of(&quiet(&mut wb).await), "bookmarks_changed"));
    assert_eq!(a.bookmark_titles(&ch.id).await, ["Wiki", "Documentation"]);
    a.delete(&a.wpath(&format!("/conversations/{}/bookmarks/{id2}", ch.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn validation_access_and_archive() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let open = a.create_channel("open", "channel", &[]).await;
    for body in [
        json!({"title": "x", "url": "javascript:alert(1)"}),
        json!({"title": "x", "url": "not a url"}),
        json!({"title": "", "url": "https://example.org"}),
        json!({"title": "x", "url": "https://example.org", "emoji": "nope"}),
    ] {
        a.bookmark_new(&g.id, &body)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    let long = "t".repeat(101);
    a.bookmark_new(&g.id, &json!({"title": long, "url": "https://example.org"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Readers of a public channel list; only members change.
    a.bookmark_new(
        &open.id,
        &json!({"title": "A", "url": "https://example.org"}),
    )
    .await
    .expect(201);
    b.bookmarks(&open.id).await.expect(200);
    b.bookmark_new(
        &open.id,
        &json!({"title": "B", "url": "https://example.org"}),
    )
    .await
    .expect_error(403, ErrorCode::NotMember);
    // Idempotency: the same key returns the same bookmark, one event.
    let mut wb = b.live().await;
    let body = json!({"title": "Once", "url": "https://example.org/once", "idempotency_key": "k1"});
    let first = a.bookmark_new(&g.id, &body).await.expect(201).json();
    let again = a.bookmark_new(&g.id, &body).await;
    assert_eq!(again.json()["id"], first["id"]);
    assert_eq!(
        count(&events_of(&quiet(&mut wb).await), "bookmarks_changed"),
        1
    );
    a.bookmark_new(
        &g.id,
        &json!({"title": "Other", "url": "https://example.org/x", "idempotency_key": "k1"}),
    )
    .await
    .expect_error(409, ErrorCode::IdempotencyMismatch);
    // At most 100 per conversation.
    for n in 0..99 {
        a.bookmark_new(
            &open.id,
            &json!({"title": format!("b{n}"), "url": "https://example.org"}),
        )
        .await
        .expect(201);
    }
    a.bookmark_new(
        &open.id,
        &json!({"title": "over", "url": "https://example.org"}),
    )
    .await
    .expect_error(413, ErrorCode::TooLarge);
    // Archived: read-only.
    a.patch_conv(&open.id, &json!({"is_archived": true}))
        .await
        .expect(200);
    a.bookmark_new(
        &open.id,
        &json!({"title": "late", "url": "https://example.org"}),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    a.bookmarks(&open.id).await.expect(200);
}
