//! The one place that decides whether a message notifies a user on a device
//! class (protocol 9.60.2): levels, device classes, schedule with DST.

use test_support as common;

use common::convs_people::{T0, clock};
use common::http::TestServer;
use parla_server::store::sql;
use serde_json::json;

fn us(date: &str) -> u64 {
    jiff::Timestamp::strptime("%Y-%m-%dT%H:%M:%S%z", format!("{date}+0000"))
        .unwrap()
        .as_microsecond() as u64
}

#[tokio::test]
async fn levels_device_classes_and_conversation_overrides() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let dm = a.direct(&[&b.user_id]).await.expect(200).json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let st = srv.storage();
    let s = sql(&*st);
    let ws = &b.ws;
    let would = |conv: &str, class: &str, mention: bool| {
        s.would_notify(ws, &b.user_id, conv, class, mention, false, false)
            .unwrap()
    };
    // Default: mentions only; direct messages count as mentions.
    assert!(!would(&g.id, "desktop", false));
    assert!(would(&g.id, "desktop", true));
    assert!(would(&dm, "mobile", false));
    // Level all, but nothing on mobile.
    b.put_json(
        "/v1/me/notification-settings",
        &json!({"level": "all", "mobile": "none"}),
    )
    .await
    .expect(200);
    assert!(would(&g.id, "desktop", false));
    assert!(!would(&g.id, "mobile", true));
    // A per-conversation level overrides the account.
    b.put_prefs(&g.id, &json!({"notify_level": "none"}))
        .await
        .expect(200);
    assert!(!would(&g.id, "desktop", true));
    b.put_prefs(&g.id, &json!({"notify_level": "default", "is_muted": true}))
        .await
        .expect(200);
    assert!(!would(&g.id, "desktop", true), "muted");
    b.put_prefs(&g.id, &json!({"is_muted": false}))
        .await
        .expect(200);
    // Keywords and thread replies follow their switches.
    b.put_json(
        "/v1/me/notification-settings",
        &json!({"level": "mentions", "mobile": null, "keywords": false, "thread_replies": false}),
    )
    .await
    .expect(200);
    assert!(
        !s.would_notify(ws, &b.user_id, &g.id, "desktop", false, true, false)
            .unwrap()
    );
    assert!(
        !s.would_notify(ws, &b.user_id, &g.id, "desktop", false, false, true)
            .unwrap()
    );
    b.put_json(
        "/v1/me/notification-settings",
        &json!({"keywords": true, "thread_replies": true}),
    )
    .await
    .expect(200);
    assert!(
        s.would_notify(ws, &b.user_id, &g.id, "desktop", false, true, false)
            .unwrap()
    );
    assert!(
        s.would_notify(ws, &b.user_id, &g.id, "desktop", false, false, true)
            .unwrap()
    );
}

#[tokio::test]
async fn the_schedule_is_in_the_users_zone_and_follows_daylight_saving_time() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    b.patch_json("/v1/me/profile", &json!({"tz": "Europe/Madrid"}))
        .await
        .expect(200);
    b.put_json(
        "/v1/me/notification-settings",
        &json!({"schedule": {"start": "09:00", "end": "18:00", "days": ["mon", "tue", "wed", "thu", "fri"]}}),
    )
    .await
    .expect(200);
    let st = srv.storage();
    let s = sql(&*st);
    let on = |t: u64| {
        clk.set(t);
        s.would_notify(&b.ws, &b.user_id, &g.id, "desktop", true, false, false)
            .unwrap()
    };
    assert!(on(T0), "Friday 13:00 in Madrid");
    assert!(!on(us("2026-11-20T18:00:00")), "19:00 in winter");
    assert!(!on(us("2026-11-21T12:00:00")), "Saturday");
    // 16:30 UTC is 17:30 in winter, 18:30 after the clock change.
    assert!(on(us("2027-03-26T16:30:00")));
    assert!(!on(us("2027-03-29T16:30:00")));
    assert!(on(us("2027-03-29T15:30:00")));
}
