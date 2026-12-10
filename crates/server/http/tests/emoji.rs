//! Custom emoji (P 9.4): add from an uploaded image, aliases, removal,
//! paging, name rules, the event, reactions and download.

use test_support as common;

use common::convs_people::{events_of, quiet, types};
use common::files_search::png;
use common::http::TestServer;
use common::kept::count;
use protocol::ErrorCode;
use serde_json::json;

#[tokio::test]
async fn add_alias_list_download_and_remove() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let f = a.upload("parrot.png", "image/png", png(32, 32)).await;
    let mut wb = b.live().await;
    let e = a
        .emoji_new(&json!({"name": "parrot", "file": f.id}))
        .await
        .expect(201)
        .json();
    assert_eq!(e["name"], "parrot");
    assert_eq!(e["creator"], a.user_id);
    let url = e["url"].as_str().unwrap().to_owned();
    assert!(
        url.starts_with(&srv.base) && url.ends_with(&format!("/files/{}/content", f.id)),
        "{url}"
    );
    assert!(e["alias_for"].is_null());
    assert_eq!(count(&events_of(&quiet(&mut wb).await), "emoji_changed"), 1);
    // Every member can download it through the file path.
    let got = b.content_resp(&f.id, "", &[]).await;
    got.expect(200);
    assert_eq!(got.body, png(32, 32));
    // Alias.
    let al = b
        .emoji_new(&json!({"name": "pirate_bird", "alias_for": "parrot"}))
        .await
        .expect(201)
        .json();
    assert_eq!(al["alias_for"], "parrot");
    assert_eq!(al["url"], e["url"]);
    // An alias of an alias points at the original image.
    let al2 = b
        .emoji_new(&json!({"name": "arr", "alias_for": "pirate_bird"}))
        .await
        .expect(201)
        .json();
    assert_eq!(al2["alias_for"], "parrot");
    // The list pages by name.
    let p = a.emoji_list("limit=2").await.expect(200).json();
    let names: Vec<&str> = p["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["arr", "parrot"]);
    let cur = p["next_cursor"].as_str().unwrap();
    let p2 = a
        .emoji_list(&format!("limit=2&cursor={cur}"))
        .await
        .expect(200)
        .json();
    assert_eq!(p2["items"].as_array().unwrap().len(), 1);
    assert_eq!(p2["items"][0]["name"], "pirate_bird");
    assert!(p2["next_cursor"].is_null());
    // A reaction takes a custom name.
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "hello").await;
    b.react(&g.id, m.ts, ":parrot:").await.expect(204);
    assert_eq!(a.message(&g.id, m.ts).await.reactions[0].emoji, ":parrot:");
    // Removal: only the creator or an admin; aliases of it go too.
    b.emoji_delete("parrot")
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let _ = quiet(&mut wb).await;
    a.emoji_delete("parrot").await.expect(204);
    let evs = events_of(&quiet(&mut wb).await);
    assert_eq!(count(&evs, "emoji_changed"), 1, "{:?}", types(&evs));
    assert!(
        a.emoji_list("").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    a.emoji_delete("parrot")
        .await
        .expect_error(404, ErrorCode::NotFound);
    // The image is gone with it.
    a.content_resp(&f.id, "", &[])
        .await
        .expect_error(410, ErrorCode::Gone);
}

#[tokio::test]
async fn an_admin_may_remove_anyones_emoji() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let f = b
        .upload("b.gif", "image/gif", common::files_search::png(8, 8))
        .await;
    b.emoji_new(&json!({"name": "bobs", "file": f.id}))
        .await
        .expect(201);
    a.emoji_delete("bobs").await.expect(204);
}

#[tokio::test]
async fn names_files_and_limits() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let f = a.upload("x.png", "image/png", png(16, 16)).await;
    for name in [
        "",
        "Upper",
        "has space",
        "colon:x",
        "x".repeat(65).as_str(),
        "a/b",
    ] {
        a.emoji_new(&json!({"name": name, "file": f.id}))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    a.emoji_new(&json!({"name": "ok_1+-", "file": f.id}))
        .await
        .expect(201);
    // A name is unique; the file serves one emoji at a time.
    let f2 = a.upload("y.png", "image/png", png(16, 16)).await;
    a.emoji_new(&json!({"name": "ok_1+-", "file": f2.id}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // Neither a file nor an alias, or both.
    a.emoji_new(&json!({"name": "none"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.emoji_new(&json!({"name": "both", "file": f2.id, "alias_for": "ok_1+-"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.emoji_new(&json!({"name": "dangling", "alias_for": "missing"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Someone else's file, an unknown one.
    b.emoji_new(&json!({"name": "stolen", "file": f2.id}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.emoji_new(&json!({"name": "ghost", "file": "f_nope"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Only images of the supported kinds.
    let txt = a.upload("t.txt", "text/plain", b"hello".to_vec()).await;
    a.emoji_new(&json!({"name": "text", "file": txt.id}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Dimension limit: 512 by 512.
    let big = a.upload("big.png", "image/png", png(600, 600)).await;
    a.emoji_new(&json!({"name": "big", "file": big.id}))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // Idempotency.
    let f3 = a.upload("z.png", "image/png", png(16, 16)).await;
    let body = json!({"name": "once", "file": f3.id, "idempotency_key": "e1"});
    let first = a.emoji_new(&body).await.expect(201).json();
    assert_eq!(a.emoji_new(&body).await.json()["name"], first["name"]);
    // Guests may not add emoji.
    let st = srv.storage();
    st.add_workspace_member(&c.ws, &c.user_id, "guest").unwrap();
    let f4 = c.upload("g.png", "image/png", png(16, 16)).await;
    c.emoji_new(&json!({"name": "guest", "file": f4.id}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}
