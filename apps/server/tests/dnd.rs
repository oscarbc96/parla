//! Do not disturb: snooze, schedule in the user's time zone, the
//! `dnd_changed` event, and lookups of other people; VIPs and notify-anyway,
//! which break through it.

use test_support as common;

use common::apps::relay_key;
use common::auth::*;
use common::convs_people::{SEC, T0, clock, clock as b34_clock, events_of, of, quiet};
use common::http::{Client, TestServer};
use protocol::{Dnd, ErrorCode, Event};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn us(rfc3339: &str) -> u64 {
    jiff::Timestamp::from_str_checked(rfc3339).as_microsecond() as u64
}

trait Parse {
    fn from_str_checked(s: &str) -> jiff::Timestamp;
}
impl Parse for jiff::Timestamp {
    fn from_str_checked(s: &str) -> jiff::Timestamp {
        s.parse().unwrap()
    }
}

#[tokio::test]
async fn the_default_state_is_off() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let d: Dnd = a.get("/v1/me/dnd").await.expect(200).typed();
    assert_eq!(d.enabled, Some(false));
    assert!(d.snooze_until.is_none() && d.next_start.is_none() && d.schedule.is_none());
    let b = a.bootstrap().await;
    assert_eq!(b.prefs.dnd.unwrap().enabled, Some(false));
}

#[tokio::test]
async fn snooze_starts_ends_and_is_announced() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let until = T0 + 3600 * SEC;
    let d: Dnd = a
        .put_json("/v1/me/dnd", &json!({"snooze_until": until}))
        .await
        .expect(200)
        .typed();
    assert_eq!(d.enabled, Some(true));
    assert_eq!(d.snooze_until, Some(until));
    assert_eq!(d.next_end, Some(until));
    let eb = events_of(&quiet(&mut wb).await);
    match of(&eb, "dnd_changed")[..] {
        [Event::DndChanged { user, dnd }] => {
            assert_eq!(user, &a.user_id);
            assert_eq!(dnd.enabled, Some(true));
            assert!(dnd.schedule.is_none(), "others never see the schedule");
        }
        ref other => panic!("{other:?}"),
    }
    assert_eq!(
        of(&events_of(&quiet(&mut wa).await), "dnd_changed").len(),
        1
    );
    srv.advance(&clk, 3601);
    let d: Dnd = a.get("/v1/me/dnd").await.expect(200).typed();
    assert_eq!(d.enabled, Some(false), "enabled follows the clock");
    a.put_json("/v1/me/dnd", &json!({"snooze_until": T0}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let d: Dnd = a
        .put_json(
            "/v1/me/dnd",
            &json!({"snooze_until": clk_now(&clk) + 60 * SEC}),
        )
        .await
        .expect(200)
        .typed();
    assert_eq!(d.enabled, Some(true));
    let d: Dnd = a
        .put_json("/v1/me/dnd", &json!({"snooze_until": null}))
        .await
        .expect(200)
        .typed();
    assert_eq!(d.enabled, Some(false));
    assert!(d.snooze_until.is_none());
}

fn clk_now(c: &parla_server::store::ManualClock) -> u64 {
    c.now_us()
}

#[tokio::test]
async fn a_schedule_uses_the_users_time_zone() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.patch_json("/v1/me/profile", &json!({"tz": "Europe/Madrid"}))
        .await
        .expect(200);
    let all = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    let mut wb = b.live().await;
    let d: Dnd = a
        .put_json(
            "/v1/me/dnd",
            &json!({"schedule": {"start": "22:00", "end": "08:00", "days": all}}),
        )
        .await
        .expect(200)
        .typed();
    // 12:00 UTC is 13:00 in Madrid in November (UTC+1).
    assert_eq!(d.enabled, Some(false));
    assert_eq!(d.next_start, Some(us("2026-11-20T21:00:00Z")));
    assert_eq!(d.next_end, Some(us("2026-11-21T07:00:00Z")));
    assert_eq!(d.schedule.as_ref().unwrap()["start"], "22:00");
    let eb = events_of(&quiet(&mut wb).await);
    assert_eq!(of(&eb, "dnd_changed").len(), 1);
    srv.advance(&clk, 10 * 3600);
    let d: Dnd = a.get("/v1/me/dnd").await.expect(200).typed();
    assert_eq!(d.enabled, Some(true));
    assert_eq!(d.next_end, Some(us("2026-11-21T07:00:00Z")));
    assert_eq!(d.next_start, Some(us("2026-11-21T21:00:00Z")));
    let d: Dnd = a
        .put_json("/v1/me/dnd", &json!({"schedule": null}))
        .await
        .expect(200)
        .typed();
    assert_eq!(d.enabled, Some(false));
    assert!(d.schedule.is_none() && d.next_start.is_none());
}

#[tokio::test]
async fn a_schedule_is_correct_across_a_clock_change() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    a.patch_json("/v1/me/profile", &json!({"tz": "Europe/Madrid"}))
        .await
        .expect(200);
    clk.set(us("2027-03-27T12:00:00Z"));
    let d: Dnd = a
        .put_json(
            "/v1/me/dnd",
            &json!({"schedule": {"start": "01:00", "end": "07:00", "days": ["sat", "sun"]}}),
        )
        .await
        .expect(200)
        .typed();
    assert_eq!(d.next_start, Some(us("2027-03-28T00:00:00Z")));
    assert_eq!(
        d.next_end,
        Some(us("2027-03-28T05:00:00Z")),
        "07:00 is summer time"
    );
}

#[tokio::test]
async fn schedules_are_validated_and_weekdays_are_respected() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    for bad in [
        json!({"start": "9:00", "end": "17:00", "days": ["mon"]}),
        json!({"start": "09:00", "end": "25:00", "days": ["mon"]}),
        json!({"start": "09:00", "end": "09:00", "days": ["mon"]}),
        json!({"start": "09:00", "end": "10:00", "days": []}),
        json!({"start": "09:00", "end": "10:00", "days": ["someday"]}),
    ] {
        a.put_json("/v1/me/dnd", &json!({"schedule": bad}))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    let d: Dnd = a
        .put_json(
            "/v1/me/dnd",
            &json!({"schedule": {"start": "22:00", "end": "08:00", "days": ["mon", "tue", "wed", "thu", "fri"]}}),
        )
        .await
        .expect(200)
        .typed();
    // Friday noon UTC (no zone set, so UTC): the next window starts tonight.
    assert_eq!(d.next_start, Some(us("2026-11-20T22:00:00Z")));
    clk.set(us("2026-11-21T12:00:00Z"));
    let d: Dnd = a.get("/v1/me/dnd").await.expect(200).typed();
    assert_eq!(d.enabled, Some(false));
    assert_eq!(
        d.next_start,
        Some(us("2026-11-23T22:00:00Z")),
        "the weekend is skipped"
    );
}

#[tokio::test]
async fn other_peoples_state_is_a_map_without_schedules() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.put_json("/v1/me/dnd", &json!({"snooze_until": T0 + 600 * SEC}))
        .await
        .expect(200);
    b.put_json(
        "/v1/me/dnd",
        &json!({"schedule": {"start": "22:00", "end": "08:00", "days": ["mon"]}}),
    )
    .await
    .expect(200);
    let m: BTreeMap<String, Dnd> = a
        .get(&a.wpath(&format!("/dnd?users={},{}", a.user_id, b.user_id)))
        .await
        .expect(200)
        .typed();
    assert_eq!(m.len(), 2);
    assert_eq!(m[&a.user_id].enabled, Some(true));
    assert!(m[&b.user_id].schedule.is_none());
    assert_eq!(m[&b.user_id].enabled, Some(false));
    let many: Vec<String> = (0..101).map(|i| format!("u_{i}")).collect();
    a.get(&a.wpath(&format!("/dnd?users={}", many.join(","))))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.get(&a.wpath("/dnd"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

fn anyway(conv: &str, ts: u64) -> String {
    format!("/conversations/{conv}/messages/{ts}/notify-anyway")
}

/// A message sent before the recipient's do-not-disturb began cannot be
/// pushed through it, however recent; one sent inside the window can be,
/// however long the window has run.
#[tokio::test]
async fn notify_anyway_uses_the_real_start_of_a_snooze() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let dm = a.dm_with(&b).await;
    let early = a.post(&dm, "before the snooze").await;
    srv.advance(&clk, 600);
    b.put_json("/v1/me/dnd", &json!({ "snooze_until": T0 + 36_000 * SEC }))
        .await
        .expect(200);
    srv.advance(&clk, 600);
    // Twenty minutes old, but sent before the window began: refused.
    a.wpost(&anyway(&dm, early.ts), &json!({}))
        .await
        .expect(409);
    let inside = a.post(&dm, "inside the snooze").await;
    srv.advance(&clk, 2 * 3600);
    // Two hours old, but sent inside the window: allowed.
    a.wpost(&anyway(&dm, inside.ts), &json!({}))
        .await
        .expect(204);
}

#[tokio::test]
async fn notify_anyway_uses_the_real_start_of_a_scheduled_window() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let dm = a.dm_with(&b).await;
    b.put_json(
        "/v1/me/dnd",
        &json!({ "schedule": { "start": "13:00", "end": "17:00",
                  "days": ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] } }),
    )
    .await
    .expect(200);
    // 12:00 UTC now: a message at 12:30 is before the 13:00 window.
    srv.advance(&clk, 1800);
    let early = a.post(&dm, "before the window").await;
    srv.advance(&clk, 3600);
    a.wpost(&anyway(&dm, early.ts), &json!({}))
        .await
        .expect(409);
    let inside = a.post(&dm, "inside the window").await;
    srv.advance(&clk, 5000);
    a.wpost(&anyway(&dm, inside.ts), &json!({}))
        .await
        .expect(204);
}

async fn put_vips(c: &Client, ids: Value) -> common::http::Resp {
    c.put_json("/v1/me/dnd", &json!({ "vips": ids })).await
}

async fn push_server(
    rx: &common::auto::Receiver,
    clk: std::sync::Arc<parla_server::store::ManualClock>,
) -> common::http::TestServer {
    let allow = common::auto::allow_receiver(rx);
    let url = rx.url("/push");
    common::http::TestServer::start_with_clock(
        clk,
        common::http::Opts {
            tweak: Box::new(move |c| {
                allow(c);
                c.push = Some(parla_server::push::PushConfig {
                    relay_url: url,
                    relay_key: relay_key(),
                });
            }),
            ..common::http::Opts::default()
        },
    )
    .await
}

#[tokio::test]
async fn vips_and_notify_anyway_break_through_do_not_disturb() {
    use common::convs_people::{SEC, T0, clock};
    let rx = common::auto::start_receiver(|_| common::auto::Answer::ok()).await;
    let clk = clock();
    let srv = push_server(&rx, clk.clone()).await;
    srv.state.start_background();
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    b.post_json(
        "/v1/me/push-devices",
        &json!({"platform": "ios", "token": "bob-token", "app_id": "org.example.app",
                "locale": "en", "device_class": "mobile"}),
    )
    .await
    .expect(201);
    b.put_json("/v1/me/dnd", &json!({ "snooze_until": T0 + 3600 * SEC }))
        .await
        .expect(200);
    // The VIP list is bounded, validated and private.
    put_vips(&b, json!(["u_nobody"]))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    put_vips(&b, json!([b.user_id]))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let many: Vec<String> = (0..51).map(|n| format!("u_{n}")).collect();
    put_vips(&b, json!(many))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let d = b
        .put_json("/v1/me/dnd", &json!({ "vips": [a.user_id, a.user_id] }))
        .await
        .expect(200)
        .json();
    assert_eq!(d["vips"], json!([a.user_id]));
    assert_eq!(
        b.get("/v1/me/dnd").await.expect(200).json()["vips"],
        json!([a.user_id])
    );
    let seen = a
        .wget(&format!("/dnd?users={}", b.user_id))
        .await
        .expect(200)
        .json();
    assert!(seen[&b.user_id].get("vips").is_none());
    assert_eq!(seen[&b.user_id]["allow_notify_anyway"], true);
    // In do-not-disturb: carol's direct message is held back, a VIP's is not,
    // and neither is a VIP's mention.
    let cdm = c.dm_with(&b).await;
    c.post(&cdm, "from carol").await;
    let adm = a.dm_with(&b).await;
    let m1 = a.post(&adm, "from alice").await;
    srv.advance(&clk, 10);
    let hits = rx.wait_deliveries(1).await;
    assert_eq!(hits[0].json()["payload"]["ts"], m1.ts);
    c.post_inlines(&g.id, json!([common::http::user_inline(&b.user_id)]))
        .await;
    let m2 = a
        .post_inlines(&g.id, json!([common::http::user_inline(&b.user_id)]))
        .await;
    srv.advance(&clk, 10);
    let hits = rx.wait_deliveries(2).await;
    assert_eq!(hits[1].json()["payload"]["ts"], m2.ts);
    // Notify anyway: the sender, once per message, in a direct conversation,
    // while the person is in do-not-disturb and allows it.
    let m3 = c.post(&cdm, "urgent").await;
    let path = |conv: &str, ts: u64| format!("/conversations/{conv}/messages/{ts}/notify-anyway");
    b.wpost(&path(&cdm, m3.ts), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.wpost(&path(&g.id, m2.ts), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.wpost(&path(&cdm, m3.ts), &json!({})).await.expect(204);
    srv.advance(&clk, 10);
    let hits = rx.wait_deliveries(3).await;
    assert_eq!(hits[2].json()["payload"]["ts"], m3.ts);
    c.wpost(&path(&cdm, m3.ts), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // The recipient may disallow it.
    let m4 = c.post(&cdm, "again").await;
    b.put_json("/v1/me/dnd", &json!({ "allow_notify_anyway": false }))
        .await
        .expect(200);
    c.wpost(&path(&cdm, m4.ts), &json!({}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.put_json("/v1/me/dnd", &json!({ "allow_notify_anyway": true }))
        .await
        .expect(200);
    // Without do-not-disturb there is nothing to break through.
    b.put_json("/v1/me/dnd", &json!({ "snooze_until": null }))
        .await
        .expect(200);
    c.wpost(&path(&cdm, m4.ts), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(rx.deliveries().len(), 3);
}

#[tokio::test]
async fn notify_anyway_is_once_per_sender_and_window_and_not_for_old_messages() {
    let clk = b34_clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let adm = a.dm_with(&b).await;
    let cdm = c.dm_with(&b).await;
    let path = |conv: &str, ts: u64| format!("/conversations/{conv}/messages/{ts}/notify-anyway");
    let old = a.post(&adm, "long ago").await;
    srv.advance(&clk, 2 * 3600);
    let snooze = T0 + (2 * 3600 + 1800) * 1_000_000;
    b.put_json("/v1/me/dnd", &json!({ "snooze_until": snooze }))
        .await
        .expect(200);
    a.wpost(&path(&adm, old.ts), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    let m1 = c.post(&cdm, "one").await;
    c.wpost(&path(&cdm, m1.ts), &json!({})).await.expect(204);
    let m2 = c.post(&cdm, "two").await;
    c.wpost(&path(&cdm, m2.ts), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // A new window allows one more.
    srv.advance(&clk, 3600);
    let snooze = T0 + (4 * 3600 + 1800) * 1_000_000;
    b.put_json("/v1/me/dnd", &json!({ "snooze_until": snooze }))
        .await
        .expect(200);
    let m3 = c.post(&cdm, "three").await;
    c.wpost(&path(&cdm, m3.ts), &json!({})).await.expect(204);
}
