//! Starred conversations, sidebar sections and preferences (P 9.7).

use test_support as common;

use common::convs_people::{events_of, quiet};
use common::feat::{event_names, of_json};
use common::http::TestServer;
use protocol::ErrorCode;
use serde_json::{Value, json};

#[tokio::test]
async fn stars_are_per_user_idempotent_and_in_bootstrap() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let r = a.conversation("random").await;
    let caps = a.bootstrap().await.capabilities;
    assert!(caps.contains(&"stars".into()) && caps.contains(&"sections".into()));
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    a.wput(&format!("/conversations/{}/star", g.id), &json!({}))
        .await
        .expect(204);
    let evs = events_of(&quiet(&mut wa).await);
    let ch = of_json(&evs, "stars_changed");
    assert_eq!(ch.len(), 1, "{:?}", event_names(&evs));
    assert_eq!(ch[0]["starred"], json!([g.id]));
    assert!(
        events_of(&quiet(&mut wb).await).is_empty(),
        "bob hears nothing"
    );
    // Idempotent: no second event.
    a.wput(&format!("/conversations/{}/star", g.id), &json!({}))
        .await
        .expect(204);
    assert!(events_of(&quiet(&mut wa).await).is_empty());
    a.wput(&format!("/conversations/{}/star", r.id), &json!({}))
        .await
        .expect(204);
    let boot: Value = serde_json::to_value(a.bootstrap().await).unwrap();
    assert_eq!(boot["prefs"]["starred"], json!([g.id, r.id]));
    let bb: Value = serde_json::to_value(b.bootstrap().await).unwrap();
    assert!(bb["prefs"]["starred"].is_null() || bb["prefs"]["starred"] == json!([]));
    // Only conversations the user is in.
    let leads = a.conversation("leads").await;
    let c = srv.client("carol").await;
    c.wput(&format!("/conversations/{}/star", leads.id), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Unstar, idempotently.
    let _ = quiet(&mut wa).await;
    a.wdelete(&format!("/conversations/{}/star", g.id))
        .await
        .expect(204);
    let evs = events_of(&quiet(&mut wa).await);
    assert_eq!(of_json(&evs, "stars_changed")[0]["starred"], json!([r.id]));
    a.wdelete(&format!("/conversations/{}/star", g.id))
        .await
        .expect(204);
    assert!(events_of(&quiet(&mut wa).await).is_empty());
    // Leaving a channel removes its star.
    let ch = a.create_channel("temp", "channel", &[]).await;
    b.wpost(&format!("/conversations/{}/join", ch.id), &json!({}))
        .await
        .expect(200);
    b.wput(&format!("/conversations/{}/star", ch.id), &json!({}))
        .await
        .expect(204);
    let _ = quiet(&mut wb).await;
    b.wpost(&format!("/conversations/{}/leave", ch.id), &json!({}))
        .await
        .expect(204);
    let evs = events_of(&quiet(&mut wb).await);
    assert!(
        of_json(&evs, "stars_changed")
            .iter()
            .any(|e| e["starred"] == json!([]))
    );
}

#[tokio::test]
async fn sections_crud_reorder_and_membership_rules() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let r = a.conversation("random").await;
    let leads = a.conversation("leads").await;
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let s1 = a
        .wpost(
            "/sections",
            &json!({"name": "Work", "emoji": ":briefcase:", "conversations": [g.id]}),
        )
        .await
        .expect(201)
        .json();
    assert_eq!(
        (
            s1["name"].as_str(),
            s1["emoji"].as_str(),
            s1["collapsed"].as_bool()
        ),
        (Some("Work"), Some(":briefcase:"), Some(false))
    );
    assert_eq!(s1["conversations"], json!([g.id]));
    let s2 = a
        .wpost("/sections", &json!({"name": "Fun"}))
        .await
        .expect(201)
        .json();
    let (id1, id2) = (s1["id"].as_str().unwrap(), s2["id"].as_str().unwrap());
    let evs = events_of(&quiet(&mut wa).await);
    let ch = of_json(&evs, "sections_changed");
    assert_eq!(ch.len(), 2, "{:?}", event_names(&evs));
    assert_eq!(ch[1]["sections"].as_array().unwrap().len(), 2);
    assert!(events_of(&quiet(&mut wb).await).is_empty());

    // A conversation lives in one section: adding it elsewhere moves it.
    let s2 = a
        .wpatch(
            &format!("/sections/{id2}"),
            &json!({"conversations": [g.id, r.id], "collapsed": true}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(s2["conversations"], json!([g.id, r.id]));
    assert_eq!(s2["collapsed"], true);
    let list = a.wget("/sections").await.expect(200).json();
    assert_eq!(
        list["items"][0]["conversations"],
        json!([]),
        "moved out of Work"
    );
    assert_eq!(list["items"][1]["conversations"], json!([g.id, r.id]));
    // Emoji clears with null; name validates.
    let s1b = a
        .wpatch(
            &format!("/sections/{id1}"),
            &json!({"emoji": null, "name": "Job"}),
        )
        .await
        .expect(200)
        .json();
    assert!(s1b["emoji"].is_null());
    assert_eq!(s1b["name"], "Job");
    a.wpatch(&format!("/sections/{id1}"), &json!({"name": ""}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wpost("/sections", &json!({"name": "x".repeat(41)}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Only conversations of the user.
    let c = srv.client("carol").await;
    c.wpost(
        "/sections",
        &json!({"name": "p", "conversations": [leads.id]}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    // Bob cannot touch Alice's sections.
    b.wpatch(&format!("/sections/{id1}"), &json!({"name": "mine"}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    b.wdelete(&format!("/sections/{id1}"))
        .await
        .expect_error(404, ErrorCode::NotFound);

    // Reorder: must be a permutation.
    let _ = quiet(&mut wa).await;
    a.wput("/sections/order", &json!({"ids": [id2, id1]}))
        .await
        .expect(204);
    let evs = events_of(&quiet(&mut wa).await);
    let ch = of_json(&evs, "sections_changed");
    assert_eq!(ch[0]["sections"][0]["id"], id2);
    let ids: Vec<String> = a.wget("/sections").await.json()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(ids, vec![id2.to_owned(), id1.to_owned()]);
    a.wput("/sections/order", &json!({"ids": [id2]}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wput("/sections/order", &json!({"ids": [id2, id1, id1]}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wput("/sections/order", &json!({"ids": [id2, "sec_nope"]}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);

    // Bootstrap carries them in order.
    let boot: Value = serde_json::to_value(a.bootstrap().await).unwrap();
    assert_eq!(boot["prefs"]["sections"][0]["id"], id2);
    assert_eq!(boot["prefs"]["sections"][0]["collapsed"], true);

    // Delete.
    a.wdelete(&format!("/sections/{id2}")).await.expect(204);
    a.wdelete(&format!("/sections/{id2}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    assert_eq!(
        a.wget("/sections").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn leaving_or_removal_takes_the_conversation_out_of_sections() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a
        .create_channel("temp", "private", &[b.user_id.as_str()])
        .await;
    let s = b
        .wpost("/sections", &json!({"name": "S", "conversations": [ch.id]}))
        .await
        .expect(201)
        .json();
    let mut wb = b.live().await;
    a.delete(&a.wpath(&format!("/conversations/{}/members/{}", ch.id, b.user_id)))
        .await
        .expect(204);
    let evs = events_of(&quiet(&mut wb).await);
    let sec = of_json(&evs, "sections_changed");
    assert_eq!(sec.len(), 1, "{:?}", event_names(&evs));
    assert_eq!(sec[0]["sections"][0]["conversations"], json!([]));
    let l = b.wget("/sections").await.json();
    assert_eq!(l["items"][0]["id"], s["id"]);
    assert_eq!(l["items"][0]["conversations"], json!([]));
    // The section itself stays; it just lost the conversation.
}

#[tokio::test]
async fn sidebar_preferences_are_stored_per_user() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let r = a
        .wput(
            "/prefs/sidebar",
            &json!({"sort": "recent", "only_unreads": true}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(
        (r["sort"].as_str(), r["only_unreads"].as_bool()),
        (Some("recent"), Some(true))
    );
    let evs = events_of(&quiet(&mut wa).await);
    assert_eq!(
        of_json(&evs, "sidebar_prefs_changed")[0]["sidebar"]["sort"],
        "recent"
    );
    assert!(events_of(&quiet(&mut wb).await).is_empty());
    let boot: Value = serde_json::to_value(a.bootstrap().await).unwrap();
    assert_eq!(boot["prefs"]["sidebar"]["sort"], "recent");
    assert_eq!(boot["prefs"]["sidebar"]["only_unreads"], true);
    let bb: Value = serde_json::to_value(b.bootstrap().await).unwrap();
    assert!(bb["prefs"]["sidebar"].is_null());
    // Absent fields stay; bad values are refused.
    let r = a
        .wput("/prefs/sidebar", &json!({"only_unreads": false}))
        .await
        .expect(200)
        .json();
    assert_eq!(r["sort"], "recent");
    a.wput("/prefs/sidebar", &json!({"sort": "random"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // The existing prefs (do not disturb) are untouched.
    assert!(boot["prefs"]["dnd"].is_object());
}
