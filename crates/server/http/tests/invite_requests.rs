//! Invite requests (protocol 9.60.4).

use test_support as common;

use common::convs_people::{events_of, quiet};
use common::feat::of_json;
use common::http::TestServer;
use protocol::ErrorCode;
use serde_json::json;

#[tokio::test]
async fn members_ask_admins_decide_and_the_requester_hears() {
    let srv = TestServer::start().await;
    let mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    // Members may invite directly by default policy? Close it first.
    a.patch_settings(&json!({"permissions": {"invite_workspace": "admins"}}))
        .await
        .expect(200);
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    b.wpost("/invite-requests", &json!({"email": "nope"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let r = b
        .wpost(
            "/invite-requests",
            &json!({"email": "Friend@Example.org", "reason": "joins the project", "channels": ["general"]}),
        )
        .await
        .expect(201)
        .json();
    assert_eq!(
        (r["state"].as_str(), r["email"].as_str()),
        (Some("pending"), Some("friend@example.org"))
    );
    let id = r["id"].as_str().unwrap().to_owned();
    b.wpost("/invite-requests", &json!({"email": "friend@example.org"}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert!(!of_json(&events_of(&quiet(&mut wa).await), "invite_request_added").is_empty());
    // Lists: the admin sees it, the requester sees own, others nothing.
    assert_eq!(
        a.wget("/invite-requests").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        b.wget("/invite-requests").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    b.wpost(&format!("/invite-requests/{id}/approve"), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let done = a
        .wpost(&format!("/invite-requests/{id}/approve"), &json!({}))
        .await
        .expect(200)
        .json();
    assert_eq!(done["state"], "approved");
    assert!(done["invite_id"].as_str().is_some());
    let sent = mailer.take();
    assert!(
        sent.iter().any(|m| m.to == "friend@example.org"),
        "the invite was mailed"
    );
    let evs = events_of(&quiet(&mut wb).await);
    assert!(!of_json(&evs, "invite_request_decided").is_empty());
    a.wpost(&format!("/invite-requests/{id}/deny"), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // Deny path.
    let r2 = b
        .wpost("/invite-requests", &json!({"email": "other@example.org"}))
        .await
        .expect(201)
        .json();
    let d = a
        .wpost(
            &format!("/invite-requests/{}/deny", r2["id"].as_str().unwrap()),
            &json!({"note": "not now"}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(
        (d["state"].as_str(), d["note"].as_str()),
        (Some("denied"), Some("not now"))
    );
}

#[tokio::test]
async fn direct_inviters_get_409_and_requests_are_rate_limited() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.patch_settings(&json!({"permissions": {"invite_workspace": "members"}}))
        .await
        .expect(200);
    b.wpost("/invite-requests", &json!({"email": "x@example.org"}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    a.patch_settings(&json!({"permissions": {"invite_workspace": "admins"}}))
        .await
        .expect(200);
    for n in 0..10 {
        b.wpost(
            "/invite-requests",
            &json!({"email": format!("p{n}@example.org")}),
        )
        .await
        .expect(201);
    }
    b.wpost("/invite-requests", &json!({"email": "late@example.org"}))
        .await
        .expect(429);
}
