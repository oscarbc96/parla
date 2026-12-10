//! Pins (P 9.4): pin and unpin, the cap, policy, events and system message.

use test_support as common;

use common::convs_people::{events_of, has, quiet, types};
use common::http::TestServer;
use common::kept::count;
use protocol::ErrorCode;
use serde_json::json;

#[tokio::test]
async fn pin_lists_flags_and_announces() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let lead = a.create_channel("plans", "private", &[&b.user_id]).await;
    let m = a.post(&g.id, "remember this").await;
    let (mut wb, mut wc) = (b.live().await, c.live().await);
    a.pin(&g.id, m.ts).await.expect(204);
    let evs = events_of(&quiet(&mut wb).await);
    assert!(has(&evs, "pins_changed"), "{:?}", types(&evs));
    assert!(has(&evs, "message_updated"));
    assert_eq!(count(&evs, "message_posted"), 1, "one system message");
    let sys = b.history(&g.id, "").await.messages;
    assert_eq!(sys[0].kind.as_str(), "system");
    assert!(sys[0].text.contains("pinned"), "{}", sys[0].text);
    // The message carries its pinned state, for every reader.
    assert!(b.message(&g.id, m.ts).await.pinned);
    let page = b.pins(&g.id, "").await.expect(200).json();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["pinned_by"], a.user_id);
    assert_eq!(page["items"][0]["message"]["ts"], m.ts);
    assert_eq!(page["items"][0]["message"]["pinned"], true);
    assert!(page["items"][0]["pinned_at"].as_u64().unwrap() > 0);
    // Carol is in general too; a pin in a private channel goes only to its members.
    let _ = quiet(&mut wc).await;
    let pm = a.post(&lead.id, "private note").await;
    let _ = quiet(&mut wb).await;
    a.pin(&lead.id, pm.ts).await.expect(204);
    assert!(
        quiet(&mut wc).await.is_empty(),
        "carol is not in the channel"
    );
    assert!(has(&events_of(&quiet(&mut wb).await), "pins_changed"));
    // Unpin: pins_changed and message_updated, no system message.
    let _ = quiet(&mut wb).await;
    a.unpin(&g.id, m.ts).await.expect(204);
    let evs = events_of(&quiet(&mut wb).await);
    assert!(has(&evs, "pins_changed") && has(&evs, "message_updated"));
    assert_eq!(count(&evs, "message_posted"), 0);
    assert!(!b.message(&g.id, m.ts).await.pinned);
    assert!(
        b.pins(&g.id, "").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn pinning_twice_and_unpinning_what_is_not_pinned_change_nothing() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "x").await;
    a.pin(&g.id, m.ts).await.expect(204);
    let mut wb = b.live().await;
    a.pin(&g.id, m.ts).await.expect(204);
    a.unpin(&g.id, a.post(&g.id, "y").await.ts)
        .await
        .expect(204);
    let evs = events_of(&quiet(&mut wb).await);
    assert_eq!(count(&evs, "pins_changed"), 0, "{:?}", types(&evs));
    assert_eq!(
        a.history(&g.id, "")
            .await
            .messages
            .iter()
            .filter(|m| m.kind.as_str() == "system")
            .count(),
        1
    );
}

#[tokio::test]
async fn who_may_pin_and_what() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "x").await;
    // A public channel the caller has not joined: not_member; reading pins is fine.
    let open = a.create_channel("open", "channel", &[]).await;
    let om = a.post(&open.id, "hi").await;
    b.pin(&open.id, om.ts)
        .await
        .expect_error(403, ErrorCode::NotMember);
    b.pins(&open.id, "").await.expect(200);
    // A private channel: not found for outsiders.
    let secret = a.create_channel("secret", "private", &[]).await;
    let sm = a.post(&secret.id, "psst").await;
    b.pin(&secret.id, sm.ts)
        .await
        .expect_error(404, ErrorCode::NotFound);
    b.pins(&secret.id, "")
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Unknown message, system message.
    a.pin(&g.id, 12345)
        .await
        .expect_error(404, ErrorCode::NotFound);
    let sys = a.history(&g.id, "").await.messages;
    let sys_ts = sys
        .iter()
        .find(|m| m.kind.as_str() == "system")
        .map(|m| m.ts);
    if let Some(ts) = sys_ts {
        a.pin(&g.id, ts)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    // The pin policy: a guest may not.
    let st = srv.storage();
    st.add_workspace_member(&c.ws, &c.user_id, "guest").unwrap();
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", g.id)),
        &json!({"user_ids": [c.user_id]}),
    )
    .await;
    let e = c
        .pin(&g.id, m.ts)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"].as_str(), Some("pin"));
    b.pin(&g.id, m.ts).await.expect(204);
    assert!(a.bootstrap().await.policies.can("pin"));
}

#[tokio::test]
async fn at_most_one_hundred_pins_per_conversation() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.create_channel("pinboard", "channel", &[]).await;
    let mut ts = vec![];
    for n in 0..101 {
        ts.push(a.post(&g.id, &format!("m{n}")).await.ts);
    }
    for t in &ts[..100] {
        a.pin(&g.id, *t).await.expect(204);
    }
    a.pin(&g.id, ts[100])
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // Pinning what is already pinned still works at the cap.
    a.pin(&g.id, ts[0]).await.expect(204);
    a.unpin(&g.id, ts[0]).await.expect(204);
    a.pin(&g.id, ts[100]).await.expect(204);
    // Paging: newest pin first.
    let p = a.pins(&g.id, "limit=60").await.expect(200).json();
    assert_eq!(p["items"].as_array().unwrap().len(), 60);
    assert_eq!(p["items"][0]["message"]["ts"], ts[100]);
    let cur = p["next_cursor"].as_str().unwrap().to_owned();
    let p2 = a
        .pins(&g.id, &format!("limit=60&cursor={cur}"))
        .await
        .expect(200)
        .json();
    assert_eq!(p2["items"].as_array().unwrap().len(), 40);
    assert!(p2["next_cursor"].is_null());
}

#[tokio::test]
async fn deleting_a_pinned_message_unpins_it_and_archived_channels_refuse() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.create_channel("tidy", "channel", &[&b.user_id]).await;
    let m = a.post(&g.id, "to go").await;
    a.pin(&g.id, m.ts).await.expect(204);
    let mut wb = b.live().await;
    a.delete_message(&g.id, m.ts).await.expect(204);
    let evs = events_of(&quiet(&mut wb).await);
    assert!(
        has(&evs, "message_deleted") && has(&evs, "pins_changed"),
        "{:?}",
        types(&evs)
    );
    assert!(
        a.pins(&g.id, "").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    a.pin(&g.id, m.ts)
        .await
        .expect_error(404, ErrorCode::NotFound);
    let keep = a.post(&g.id, "keep").await;
    a.pin(&g.id, keep.ts).await.expect(204);
    a.patch_conv(&g.id, &json!({"is_archived": true}))
        .await
        .expect(200);
    let more = keep.ts;
    a.unpin(&g.id, more)
        .await
        .expect_error(409, ErrorCode::Conflict);
    a.pin(&g.id, more)
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(
        a.pins(&g.id, "").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
