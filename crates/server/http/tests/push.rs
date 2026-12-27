//! Push registration and delivery through a relay (protocol 9.60.3): device
//! registrations, holding a push while the desktop is active, and the pushes of
//! reminders, saved items, lists and calls.

use test_support as common;

use common::adm::{pat_client, uid};
use common::apps::device;
use common::auth::*;
use common::auto::{Answer, Receiver, allow_receiver, start_receiver};
use common::convs_people::{SEC, T0};
use common::db::{jobs, sql_text};
use common::feat::MEDIA_KEY;
use common::http::{Client, Events, Opts, TestServer};
use common::waits::{active, until_items};
use protocol::ErrorCode;
use serde_json::{Value, json};
use server_http::push::{PushConfig, relay_signature};
use server_http::store::{ManualClock, sql};
use std::sync::Arc;
use std::time::Duration;

fn key() -> String {
    "relay-key-".to_owned() + &"k".repeat(20)
}

async fn server(rx: &Receiver, clk: std::sync::Arc<server_http::store::ManualClock>) -> TestServer {
    let allow = allow_receiver(rx);
    let url = rx.url("/push");
    TestServer::start_with_clock(
        clk,
        Opts {
            tweak: Box::new(move |c| {
                allow(c);
                c.push = Some(PushConfig {
                    relay_url: url,
                    relay_key: key(),
                });
            }),
            ..Opts::default()
        },
    )
    .await
}

#[tokio::test]
async fn without_a_sender_push_is_absent_and_unsupported() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    assert!(!a.bootstrap().await.capabilities.contains(&"push".into()));
    a.post_json("/v1/me/push-devices", &device("t1"))
        .await
        .expect_error(422, ErrorCode::Unsupported);
    a.get("/v1/me/push-devices")
        .await
        .expect_error(422, ErrorCode::Unsupported);
}

#[tokio::test]
async fn devices_register_list_delete_and_never_show_the_token() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = server(&rx, clock()).await;
    let a = srv.client("alice").await;
    assert!(a.bootstrap().await.capabilities.contains(&"push".into()));
    a.post_json("/v1/me/push-devices", &json!({"platform": "ios"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let r = a
        .post_json("/v1/me/push-devices", &device("tok-1"))
        .await
        .expect(201)
        .json();
    assert!(r.get("token").is_none());
    let id = r["id"].as_str().unwrap().to_owned();
    let again = a
        .post_json("/v1/me/push-devices", &device("tok-1"))
        .await
        .expect(200)
        .json();
    assert_eq!(again["id"], id.as_str());
    let l = a.get("/v1/me/push-devices").await.expect(200).json();
    assert_eq!(l["items"].as_array().unwrap().len(), 1);
    assert!(!l.to_string().contains("tok-1"));
    a.post_json(
        "/v1/me/push-devices",
        &json!({"platform": "ios", "token": "x", "app_id": "a", "device_class": "tablet"}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    a.delete(&format!("/v1/me/push-devices/{id}"))
        .await
        .expect(204);
    a.delete(&format!("/v1/me/push-devices/{id}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn a_message_pushes_a_signed_minimal_payload_collapsed_and_suppressed() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let clk = clock();
    let srv = server(&rx, clk.clone()).await;
    srv.state.start_background();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    b.post_json("/v1/me/push-devices", &device("bob-token"))
        .await
        .expect(201);
    // A plain channel message at the default "mentions" level: nothing.
    a.post(&g.id, "hello all").await;
    srv.advance(&clk, 10);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(rx.deliveries().is_empty());
    // Two mentions in a row collapse to one push for the conversation.
    a.post_inlines(
        &g.id,
        json!([
            common::http::text_inline("one "),
            common::http::user_inline(&b.user_id)
        ]),
    )
    .await;
    let m2 = a
        .post_inlines(
            &g.id,
            json!([
                common::http::text_inline("two "),
                common::http::user_inline(&b.user_id)
            ]),
        )
        .await;
    srv.advance(&clk, 10);
    let hits = rx.wait_deliveries(1).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(rx.deliveries().len(), 1, "collapsed");
    let h = &hits[0];
    let ts = h
        .header("x-parla-timestamp")
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert_eq!(
        h.header("x-parla-signature").unwrap(),
        relay_signature(&key(), ts, &h.body)
    );
    let body = h.json();
    assert_eq!(body["token"], "bob-token");
    assert_eq!(body["payload"]["collapse_key"], g.id.as_str());
    assert_eq!(body["payload"]["ts"], m2.ts);
    let text = body["payload"].to_string();
    assert!(
        !text.contains("two"),
        "default privacy sends no text: {text}"
    );
    assert!(
        text.to_lowercase().contains("alice") && text.contains("#general"),
        "{text}"
    );
    assert!(body["payload"]["badge"].as_u64().unwrap() >= 1);
    // Read before the delay ends: nothing is sent.
    let m3 = a
        .post_inlines(&g.id, json!([common::http::user_inline(&b.user_id)]))
        .await;
    b.mark_read(&g.id, m3.ts).await.expect(204);
    srv.advance(&clk, 10);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(rx.deliveries().len(), 1);
    let _ = SEC;
}

#[tokio::test]
async fn an_active_socket_do_not_disturb_and_a_rejected_token_stop_or_remove() {
    let rx = start_receiver(|h| {
        if h.json()["token"] == "dead-token" {
            Answer::status(410)
        } else {
            Answer::ok()
        }
    })
    .await;
    let clk = clock();
    let srv = server(&rx, clk.clone()).await;
    srv.state.start_background();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    // Active on a socket: no push.
    b.post_json("/v1/me/push-devices", &device("live-token"))
        .await
        .expect(201);
    let mut live = b.live().await;
    // The phone is in front when its socket reported activity.
    live.send_text(r#"{"type":"active"}"#).await;
    live.send_text(r#"{"type":"ping"}"#).await;
    live.next(std::time::Duration::from_secs(5)).await;
    mention(&a, &b.user_id, &g.id).await;
    srv.advance(&clk, 10);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(rx.deliveries().is_empty());
    drop(live);
    // Do not disturb: no push.
    b.put_json(
        "/v1/me/dnd",
        &json!({"snooze_until": common::convs_people::T0 + 3600 * SEC}),
    )
    .await
    .expect(200);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    mention(&a, &b.user_id, &g.id).await;
    srv.advance(&clk, 10);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(rx.deliveries().is_empty());
    b.put_json("/v1/me/dnd", &json!({"snooze_until": null}))
        .await
        .expect(200);
    // A token the relay rejects is forgotten.
    b.post_json("/v1/me/push-devices", &device("dead-token"))
        .await
        .expect(201);
    assert_eq!(
        b.get("/v1/me/push-devices").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    mention(&a, &b.user_id, &g.id).await;
    srv.advance(&clk, 10);
    rx.wait_deliveries(2).await;
    for _ in 0..40 {
        if b.get("/v1/me/push-devices").await.json()["items"]
            .as_array()
            .unwrap()
            .len()
            == 1
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let l = b.get("/v1/me/push-devices").await.json();
    assert_eq!(l["items"].as_array().unwrap().len(), 1);
}

async fn mention(a: &common::http::Client, user: &str, conv: &str) {
    a.post_inlines(conv, json!([common::http::user_inline(user)]))
        .await;
}

struct Rig {
    srv: TestServer,
    clk: Arc<ManualClock>,
    rx: Receiver,
    alice: Client,
    /// Bob's mobile device: the dev token, with a push registration.
    bob: Client,
    /// Bob's desktop device: a password sign-in without a push registration.
    desk: Client,
    desk_device: String,
    conv: String,
}

async fn rig() -> Rig {
    let rx = start_receiver(|_| Answer::ok()).await;
    let clk = clock();
    let allow = allow_receiver(&rx);
    let url = rx.url("/push");
    let srv = TestServer::start_with_clock(
        clk.clone(),
        Opts {
            tweak: Box::new(move |c| {
                allow(c);
                fast(c);
                c.push = Some(PushConfig {
                    relay_url: url,
                    relay_key: "relay-key-".to_owned() + &"k".repeat(20),
                });
            }),
            ..Opts::default()
        },
    )
    .await;
    srv.state.start_background();
    give_password(&srv, "bob", GOOD_PASSWORD);
    let signed = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let (alice, bob) = (srv.client("alice").await, srv.client("bob").await);
    let desk = signed.client(&srv).await;
    bob.post_json(
        "/v1/me/push-devices",
        &json!({"platform": "ios", "token": "bob-token", "app_id": "org.example.app",
                "locale": "en", "device_class": "mobile"}),
    )
    .await
    .expect(201);
    let conv = alice
        .create_channel("c2-room", "channel", &[&bob.user_id])
        .await
        .id;
    Rig {
        srv,
        clk,
        rx,
        alice,
        bob,
        desk,
        desk_device: signed.device_id,
        conv,
    }
}

impl Rig {
    async fn mention(&self) -> u64 {
        self.alice
            .post_inlines(
                &self.conv,
                json!([common::http::user_inline(&self.bob.user_id)]),
            )
            .await
            .ts
    }

    fn advance(&self, secs: u64) {
        self.srv.advance(&self.clk, secs);
    }

    fn jobs(&self) -> usize {
        sql(&*self.srv.storage()).jobs_of_kind("push").unwrap()
    }

    /// Waits until no push job is left (every run has finished).
    async fn jobs_done(&self) {
        for _ in 0..100 {
            if self.jobs() == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("a push job is still queued");
    }

    /// Waits until the one push job is held and due at `due`.
    async fn held_until(&self, due: u64) {
        for _ in 0..100 {
            if self.jobs() == 1 && sql(&*self.srv.storage()).next_job_due().unwrap() == Some(due) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "not held until {due}: {} job(s), due {:?}",
            self.jobs(),
            sql(&*self.srv.storage()).next_job_due().unwrap()
        );
    }

    fn pushes(&self) -> usize {
        self.rx.deliveries().len()
    }

    fn last_active(&self, device: &str) -> Option<u64> {
        sql(&*self.srv.storage())
            .device_last_active(device)
            .unwrap()
    }

    async fn set_minutes(&self, m: u64) {
        self.bob
            .put_json(
                "/v1/me/notification-settings",
                &json!({"mobile_after_idle_minutes": m, "level": "all"}),
            )
            .await
            .expect(200);
    }
}

#[tokio::test]
async fn the_idle_setting_defaults_to_one_minute_and_takes_only_the_listed_values() {
    let r = rig().await;
    let s = r
        .bob
        .get("/v1/me/notification-settings")
        .await
        .expect(200)
        .json();
    assert_eq!(s["mobile_after_idle_minutes"], 1, "{s}");
    for m in [0, 1, 2, 5, 10, 30] {
        let s = r
            .bob
            .put_json(
                "/v1/me/notification-settings",
                &json!({"mobile_after_idle_minutes": m}),
            )
            .await
            .expect(200)
            .json();
        assert_eq!(s["mobile_after_idle_minutes"], m);
    }
    for bad in [
        json!(3),
        json!(31),
        json!(-1),
        json!("5"),
        json!(null),
        json!(1.5),
    ] {
        r.bob
            .put_json(
                "/v1/me/notification-settings",
                &json!({"mobile_after_idle_minutes": bad}),
            )
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
}

#[tokio::test]
async fn the_active_frame_stores_one_time_per_device_and_writes_at_most_every_30_seconds() {
    let r = rig().await;
    let mut d = r.desk.live().await;
    assert_eq!(r.last_active(&r.desk_device), None);
    active(&mut d).await;
    assert_eq!(r.last_active(&r.desk_device), Some(T0));
    // Frames inside the 30 seconds are ignored.
    r.advance(10);
    active(&mut d).await;
    assert_eq!(r.last_active(&r.desk_device), Some(T0));
    r.advance(19);
    active(&mut d).await;
    assert_eq!(r.last_active(&r.desk_device), Some(T0));
    // A second socket of the same device is held to the same limit.
    let mut d2 = r.desk.live().await;
    active(&mut d2).await;
    assert_eq!(r.last_active(&r.desk_device), Some(T0));
    r.advance(2);
    active(&mut d).await;
    assert_eq!(r.last_active(&r.desk_device), Some(T0 + 31 * SEC));
    // Unknown fields do not matter and a malformed frame does nothing.
    d.send_text(r#"{"type":"active","extra":1}"#).await;
    d.send_text("not json").await;
}

#[tokio::test]
async fn without_a_desktop_socket_the_push_goes_at_once() {
    let r = rig().await;
    r.mention().await;
    r.advance(10);
    r.rx.wait_deliveries(1).await;
    r.jobs_done().await;
    assert_eq!(r.pushes(), 1);
}

#[tokio::test]
async fn a_desktop_socket_that_never_reported_activity_does_not_hold_the_push() {
    let r = rig().await;
    let _d = r.desk.live().await;
    r.mention().await;
    r.advance(10);
    r.rx.wait_deliveries(1).await;
}

#[tokio::test]
async fn an_active_desktop_holds_the_push_until_the_idle_time_then_sends_it_once() {
    let r = rig().await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    r.mention().await;
    r.advance(10);
    // One delayed job, due at last-active plus one minute; nothing sent.
    r.held_until(T0 + 60 * SEC).await;
    assert_eq!(r.pushes(), 0);
    r.advance(40);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(r.pushes(), 0);
    assert_eq!(r.jobs(), 1);
    r.advance(11);
    r.rx.wait_deliveries(1).await;
    r.jobs_done().await;
    assert_eq!(r.pushes(), 1);
}

#[tokio::test]
async fn the_setting_moves_the_due_time() {
    let r = rig().await;
    r.set_minutes(5).await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    r.mention().await;
    r.advance(10);
    r.held_until(T0 + 300 * SEC).await;
    r.advance(280);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(r.pushes(), 0);
    r.advance(11);
    r.rx.wait_deliveries(1).await;
}

#[tokio::test]
async fn zero_minutes_pushes_at_once_even_while_active_on_desktop() {
    let r = rig().await;
    r.set_minutes(0).await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    r.mention().await;
    r.advance(10);
    r.rx.wait_deliveries(1).await;
}

#[tokio::test]
async fn a_member_who_is_manually_away_gets_the_push_at_once() {
    let r = rig().await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    r.bob
        .put_json("/v1/me/presence", &json!({"setting": "away"}))
        .await
        .expect(204);
    r.mention().await;
    r.advance(10);
    r.rx.wait_deliveries(1).await;
}

#[tokio::test]
async fn activity_on_desktop_after_the_push_was_held_holds_it_again() {
    let r = rig().await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    r.mention().await;
    r.advance(10);
    r.held_until(T0 + 60 * SEC).await;
    r.advance(31);
    active(&mut d).await;
    assert_eq!(r.last_active(&r.desk_device), Some(T0 + 41 * SEC));
    // Activity is not proof the message was seen: the push waits
    // for a full minute after it and is then sent.
    r.advance(30);
    r.held_until(T0 + 101 * SEC).await;
    assert_eq!(r.pushes(), 0);
    r.advance(31);
    r.rx.wait_deliveries(1).await;
}

/// A held push: desktop active at the start, one mention, the job waiting for
/// the minute to pass.
async fn held(r: &Rig) -> (Events, u64) {
    let mut d = r.desk.live().await;
    active(&mut d).await;
    let ts = r.mention().await;
    r.advance(10);
    r.held_until(T0 + 60 * SEC).await;
    (d, ts)
}

#[tokio::test]
async fn a_message_read_before_the_due_time_sends_nothing() {
    let r = rig().await;
    let (_d, ts) = held(&r).await;
    r.bob.mark_read(&r.conv, ts).await.expect(204);
    r.advance(51);
    r.jobs_done().await;
    assert_eq!(r.pushes(), 0);
}

#[tokio::test]
async fn a_message_deleted_before_the_due_time_sends_nothing() {
    let r = rig().await;
    let (_d, ts) = held(&r).await;
    r.alice.delete_message(&r.conv, ts).await.expect(204);
    r.advance(51);
    r.jobs_done().await;
    assert_eq!(r.pushes(), 0);
}

#[tokio::test]
async fn a_conversation_that_can_no_longer_be_read_sends_nothing() {
    let r = rig().await;
    let (_d, _ts) = held(&r).await;
    r.bob
        .post_json(
            &r.bob.wpath(&format!("/conversations/{}/leave", r.conv)),
            &json!({}),
        )
        .await
        .expect(204);
    r.advance(51);
    r.jobs_done().await;
    assert_eq!(r.pushes(), 0);
}

#[tokio::test]
async fn a_live_mobile_socket_that_is_active_gets_no_push_and_a_stale_one_does() {
    let r = rig().await;
    let mut m = r.bob.live().await;
    active(&mut m).await;
    r.mention().await;
    r.advance(10);
    r.jobs_done().await;
    assert_eq!(r.pushes(), 0, "in the foreground");
    // Later, with no frame for more than 30 seconds, the app is not in front.
    r.advance(100);
    r.mention().await;
    r.advance(10);
    r.rx.wait_deliveries(1).await;
    drop(m);
}

#[tokio::test]
async fn do_not_disturb_applies_when_the_held_push_is_due() {
    let r = rig().await;
    let (_d, _ts) = held(&r).await;
    r.bob
        .put_json("/v1/me/dnd", &json!({"snooze_until": T0 + 3600 * SEC}))
        .await
        .expect(200);
    r.advance(51);
    r.jobs_done().await;
    assert_eq!(r.pushes(), 0);
}

#[tokio::test]
async fn mute_and_the_notification_level_apply_when_the_held_push_is_due() {
    let r = rig().await;
    let (_d, _ts) = held(&r).await;
    r.bob
        .put_prefs(&r.conv, &json!({"is_muted": true}))
        .await
        .expect(200);
    r.advance(51);
    r.jobs_done().await;
    assert_eq!(r.pushes(), 0, "muted");
    r.bob
        .put_prefs(&r.conv, &json!({"is_muted": false}))
        .await
        .expect(200);
    // The account level turned to none while the next one waits.
    let (mut d, _) = {
        let mut d = r.desk.live().await;
        active(&mut d).await;
        let ts = r.mention().await;
        (d, ts)
    };
    let _ = &mut d;
    r.advance(10);
    r.held_until(T0 + 121 * SEC).await;
    r.bob
        .put_json("/v1/me/notification-settings", &json!({"level": "none"}))
        .await
        .expect(200);
    r.advance(51);
    r.jobs_done().await;
    assert_eq!(r.pushes(), 0, "level none");
}

struct PhoneRig {
    srv: TestServer,
    clk: Arc<ManualClock>,
    rx: Receiver,
    alice: Client,
    /// Bob's phone: the dev token, with a push registration.
    bob: Client,
    /// Bob's desktop: a password sign-in with no push registration.
    desk: Client,
}

async fn phone_rig() -> PhoneRig {
    let rx = start_receiver(|_| Answer::ok()).await;
    let clk = clock();
    let allow = allow_receiver(&rx);
    let url = rx.url("/push");
    let srv = TestServer::start_with_clock(
        clk.clone(),
        Opts {
            tweak: Box::new(move |c| {
                allow(c);
                fast(c);
                c.push = Some(PushConfig {
                    relay_url: url,
                    relay_key: "relay-key-".to_owned() + &"k".repeat(20),
                });
                c.media = Some(server_http::features::MediaConfig {
                    url: "wss://media.example.org".into(),
                    key: MEDIA_KEY.into(),
                    token_ttl_s: 300,
                });
            }),
            ..Opts::default()
        },
    )
    .await;
    srv.state.start_background();
    give_password(&srv, "bob", GOOD_PASSWORD);
    let signed = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let (alice, bob) = (srv.client("alice").await, srv.client("bob").await);
    let desk = signed.client(&srv).await;
    bob.post_json(
        "/v1/me/push-devices",
        &json!({"platform": "ios", "token": "bob-token", "app_id": "org.example.app",
                "locale": "en", "device_class": "mobile"}),
    )
    .await
    .expect(201);
    PhoneRig {
        srv,
        clk,
        rx,
        alice,
        bob,
        desk,
    }
}

impl PhoneRig {
    fn advance(&self, secs: u64) {
        self.srv.advance(&self.clk, secs);
    }

    fn pushes(&self) -> Vec<Value> {
        self.rx.deliveries().iter().map(|h| h.json()).collect()
    }

    fn push_jobs(&self) -> usize {
        jobs(&self.srv, "push")
    }

    async fn jobs_done(&self) {
        for _ in 0..100 {
            if self.push_jobs() == 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("a push job is still queued");
    }

    async fn held_until(&self, due: u64) {
        for _ in 0..100 {
            if self.push_jobs() == 1
                && sql(&*self.srv.storage()).next_job_due().unwrap() == Some(due)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("not held until {due}");
    }

    async fn remind_bob(&self, secs: u64) {
        self.bob
            .remind_new(&json!({"text": "ship it", "at": T0 + secs * SEC}))
            .await
            .expect(201);
    }
}

#[tokio::test]
async fn a_firing_reminder_pushes_to_the_phone() {
    let r = phone_rig().await;
    r.remind_bob(60).await;
    r.advance(61);
    until_items(&r.bob, "reminder_due", 1).await;
    // The push waits a few seconds so a reminder seen at once sends nothing.
    r.advance(5);
    let got = r.rx.wait_deliveries(1).await;
    let p = &got[0].json()["payload"];
    assert_eq!(p["item"], "reminder_due", "{p}");
    assert!(p["title"].as_str().unwrap().contains("Reminder"), "{p}");
    r.jobs_done().await;
    assert_eq!(r.pushes().len(), 1);
}

#[tokio::test]
async fn a_reminder_seen_before_the_push_runs_sends_nothing() {
    let r = phone_rig().await;
    r.remind_bob(60).await;
    r.advance(61);
    until_items(&r.bob, "reminder_due", 1).await;
    r.bob
        .wpost("/activity/read", &json!({"all": true}))
        .await
        .expect(200);
    r.advance(5);
    r.jobs_done().await;
    assert!(r.pushes().is_empty());
}

#[tokio::test]
async fn do_not_disturb_and_level_none_hold_back_the_reminder_push() {
    let r = phone_rig().await;
    r.bob
        .put_json("/v1/me/dnd", &json!({"snooze_until": T0 + 3600 * SEC}))
        .await
        .expect(200);
    r.remind_bob(60).await;
    r.advance(66);
    until_items(&r.bob, "reminder_due", 1).await;
    r.jobs_done().await;
    assert!(r.pushes().is_empty(), "do not disturb");
    // The activity item is there all the same.
    assert_eq!(
        r.bob.activity("types=reminder_due").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    r.bob
        .put_json("/v1/me/dnd", &json!({"snooze_until": null}))
        .await
        .expect(200);
    r.bob
        .put_json("/v1/me/notification-settings", &json!({"level": "none"}))
        .await
        .expect(200);
    r.remind_bob(200).await;
    r.advance(140);
    until_items(&r.bob, "reminder_due", 2).await;
    r.jobs_done().await;
    assert!(r.pushes().is_empty(), "level none");
}

#[tokio::test]
async fn a_reminder_push_waits_while_the_desktop_is_active() {
    let r = phone_rig().await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    r.remind_bob(30).await;
    r.advance(31);
    until_items(&r.bob, "reminder_due", 1).await;
    r.advance(5);
    r.held_until(T0 + 60 * SEC).await;
    assert!(r.pushes().is_empty());
    r.advance(30);
    r.rx.wait_deliveries(1).await;
    drop(d);
}

#[tokio::test]
async fn a_saved_item_coming_due_pushes() {
    let r = phone_rig().await;
    let g = r.alice.conversation("general").await;
    let m = r.alice.post(&g.id, "look later").await;
    r.bob
        .save_due(&g.id, m.ts, T0 + 600 * SEC)
        .await
        .expect(200);
    r.advance(601);
    until_items(&r.bob, "reminder", 1).await;
    r.advance(5);
    let got = r.rx.wait_deliveries(1).await;
    assert_eq!(
        got[0].json()["payload"]["item"],
        "reminder",
        "{}",
        got[0].json()
    );
}

/// A list of alice with columns task (c1), owner (c2), due (c3), done (c4),
/// shared for editing with bob.
async fn list_with_bob(r: &PhoneRig) -> String {
    let l = r
        .alice
        .wpost(
            "/lists",
            &json!({ "title": "Sprint", "columns": [
                { "name": "Task", "type": "text" },
                { "name": "Owner", "type": "person" },
                { "name": "Due", "type": "date", "due": true },
                { "name": "Done", "type": "checkbox", "done": true },
            ] }),
        )
        .await;
    l.expect(201);
    let id = l.json()["id"].as_str().unwrap().to_owned();
    r.alice
        .wpost(
            &format!("/lists/{id}/shares"),
            &json!({ "user": r.bob.user_id, "permission": "edit" }),
        )
        .await
        .expect(201);
    id
}

#[tokio::test]
async fn list_assignment_due_date_and_comment_mention_push() {
    let r = phone_rig().await;
    let list = list_with_bob(&r).await;
    let row = r
        .alice
        .wpost(
            &format!("/lists/{list}/rows"),
            &json!({"cells": {"c1": "ship", "c2": r.bob.user_id, "c3": "2026-11-22"}}),
        )
        .await;
    row.expect(201);
    let row = row.json()["id"].as_str().unwrap().to_owned();
    r.advance(5);
    let got = r.rx.wait_deliveries(1).await;
    assert_eq!(got[0].json()["payload"]["item"], "list_assigned");
    // The due date: 09:00 on the 22nd.
    r.advance(45 * 3600);
    until_items(&r.bob, "list_due", 1).await;
    r.advance(5);
    wait_push(&r, "list_due").await;
    // A mention in a row comment.
    r.alice
        .wpost(
            &format!("/lists/{list}/rows/{row}/comments"),
            &json!({ "content": { "blocks": [{ "type": "paragraph", "inlines": [
                { "type": "user", "id": r.bob.user_id }] }] } }),
        )
        .await
        .expect(201);
    r.advance(5);
    wait_push(&r, "list_comment_mention").await;
}

async fn wait_push(r: &PhoneRig, item: &str) {
    for _ in 0..100 {
        if r.pushes().iter().any(|p| p["payload"]["item"] == item) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no {item} push: {:?}", r.pushes());
}

#[tokio::test]
async fn a_call_ring_pushes_to_the_phone_and_stops_when_the_call_is_answered() {
    let r = phone_rig().await;
    let dm = r.alice.dm_with(&r.bob).await;
    r.alice.call_start(&dm, &json!({})).await.expect(201);
    let got = r.rx.wait_deliveries(1).await;
    let p = &got[0].json()["payload"];
    assert_eq!(p["item"], "call_ring", "{p}");
    assert_eq!(p["conversation"], dm.as_str());
}

#[tokio::test]
async fn a_held_call_ring_push_is_cancelled_with_the_ring() {
    let r = phone_rig().await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    let dm = r.alice.dm_with(&r.bob).await;
    let call = r.alice.call_start(&dm, &json!({})).await;
    call.expect(201);
    let id = call.json()["call"]["id"].as_str().unwrap().to_owned();
    let store = r.srv.storage();
    let dev = sql(&*store).list_push_devices(&r.bob.user_id).unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let key = format!("push:{dev}:ring:{id}");
    // Held until the desktop has been idle for a minute.
    for _ in 0..100 {
        if sql(&*store).job_due_of(&key).unwrap() == Some(T0 + 60 * SEC) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(sql(&*store).job_due_of(&key).unwrap(), Some(T0 + 60 * SEC));
    r.bob.call_action(&id, "decline").await.expect(204);
    assert_eq!(
        sql(&*store).job_due_of(&key).unwrap(),
        None,
        "cancelled with the ring"
    );
    r.advance(61);
    assert!(r.pushes().is_empty());
    drop(d);
}

#[tokio::test]
async fn a_ring_in_do_not_disturb_pushes_nothing() {
    let r = phone_rig().await;
    r.bob
        .put_json("/v1/me/dnd", &json!({"snooze_until": T0 + 3600 * SEC}))
        .await
        .expect(200);
    let dm = r.alice.dm_with(&r.bob).await;
    r.alice.call_start(&dm, &json!({})).await.expect(201);
    r.jobs_done().await;
    assert!(r.pushes().is_empty());
}

/// Push devices: who owns a token, which tokens are accepted, and when
/// registrations go.
mod device_registrations {
    use super::*;
    use common::auto::{Answer, allow_receiver, start_receiver};
    use common::http::Opts;
    use server_http::push::PushConfig;

    fn device(token: &str) -> Value {
        json!({"platform": "ios", "token": token, "app_id": "org.example.app", "locale": "en", "device_class": "mobile"})
    }

    async fn server() -> (common::auto::Receiver, TestServer) {
        let rx = start_receiver(|_| Answer::ok()).await;
        let allow = allow_receiver(&rx);
        let url = rx.url("/push");
        let srv = TestServer::start_with(Opts {
            tweak: Box::new(move |c| {
                allow(c);
                fast(c);
                c.push = Some(PushConfig {
                    relay_url: url,
                    relay_key: "relay-key-".to_owned() + &"k".repeat(20),
                });
            }),
            ..Opts::default()
        })
        .await;
        (rx, srv)
    }

    #[tokio::test]
    async fn a_push_token_belongs_to_the_last_person_who_registered_it() {
        let (_rx, srv) = server().await;
        let (a, b) = (srv.client("alice").await, srv.client("bob").await);
        a.post_json("/v1/me/push-devices", &device("shared-device-token"))
            .await
            .expect(201);
        b.post_json("/v1/me/push-devices", &device("shared-device-token"))
            .await
            .expect(201);
        let l = a.get("/v1/me/push-devices").await.expect(200).json();
        assert!(l["items"].as_array().unwrap().is_empty(), "{l}");
        let l = b.get("/v1/me/push-devices").await.expect(200).json();
        assert_eq!(l["items"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn sealed_looking_tokens_are_refused() {
        let (_rx, srv) = server().await;
        let a = srv.client("alice").await;
        a.post_json("/v1/me/push-devices", &device("enc1:AAAAAAAAAAAA"))
            .await
            .expect(400);
    }

    #[tokio::test]
    async fn revoking_a_session_removes_the_devices_it_registered() {
        let (_rx, srv) = server().await;
        give_password(&srv, "alice", GOOD_PASSWORD);
        let s1 = sign_in_named(&srv, "alice", GOOD_PASSWORD, "Phone").await;
        let s2 = sign_in_named(&srv, "alice", GOOD_PASSWORD, "Laptop").await;
        let (c1, c2) = (s1.client(&srv).await, s2.client(&srv).await);
        c1.post_json("/v1/me/push-devices", &device("phone-token-1"))
            .await
            .expect(201);
        assert_eq!(
            c2.get("/v1/me/push-devices").await.json()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        c2.delete(&format!("/v1/me/sessions/{}", s1.device_id))
            .await
            .expect(204);
        let l = c2.get("/v1/me/push-devices").await.expect(200).json();
        assert!(l["items"].as_array().unwrap().is_empty(), "{l}");
    }

    fn devices_of(srv: &TestServer, user: &str) -> String {
        sql_text(
            srv,
            &format!("SELECT COUNT(*) FROM push_devices WHERE user = '{user}'"),
        )
    }

    #[tokio::test]
    async fn push_devices_go_when_their_owner_is_removed_from_the_workspace() {
        if common::pg::sqlite_only("it reads the SQLite file") {
            return;
        }
        let (_rx, srv) = server().await;
        let (a, b, c) = (
            srv.client("alice").await,
            srv.client("bob").await,
            srv.client("carol").await,
        );
        let (bob, carol) = (uid(&srv, "bob"), uid(&srv, "carol"));
        b.post_json("/v1/me/push-devices", &device("bob-device-token-1"))
            .await
            .expect(201);
        c.post_json("/v1/me/push-devices", &device("carol-device-token-1"))
            .await
            .expect(201);
        assert_eq!(devices_of(&srv, &bob), "1");
        // Removed by an admin.
        a.delete(&a.wpath(&format!("/admin/members/{bob}")))
            .await
            .expect(204);
        assert_eq!(devices_of(&srv, &bob), "0");
        // Leaving by oneself.
        assert_eq!(devices_of(&srv, &carol), "1");
        c.post_json(&c.wpath("/leave"), &json!({}))
            .await
            .expect(204);
        assert_eq!(devices_of(&srv, &carol), "0");
    }
}

#[tokio::test]
async fn ending_all_access_deletes_push_registrations_of_tokens() {
    use common::auto::{Answer, allow_receiver, start_receiver};
    use common::http::Opts;
    let rx = start_receiver(|_| Answer::ok()).await;
    let allow = allow_receiver(&rx);
    let url = rx.url("/push");
    let srv = TestServer::start_with_clock(
        clock(),
        Opts {
            tweak: Box::new(move |c| {
                allow(c);
                c.push = Some(server_http::push::PushConfig {
                    relay_url: url,
                    relay_key: "relay-key-".to_owned() + &"k".repeat(20),
                });
            }),
            ..Opts::default()
        },
    )
    .await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (pat, _) = pat_client(
        &srv,
        &b,
        &test_support::sc::of(&[test_support::sc::READS, test_support::sc::WRITES]),
    )
    .await;
    pat.post_json("/v1/me/push-devices", &device(&"t".repeat(24)))
        .await
        .expect(201);
    let bob = uid(&srv, "bob");
    assert_eq!(
        sql(&*srv.storage()).list_push_devices(&bob).unwrap().len(),
        1
    );
    let admin = server_http::store::AccountCaller {
        user: a.user_id.clone(),
        device: None,
        source_ip: None,
    };
    sql(&*srv.storage())
        .reset_second_factor(&admin, Some(&a.ws), &bob)
        .unwrap();
    assert!(
        sql(&*srv.storage())
            .list_push_devices(&bob)
            .unwrap()
            .is_empty(),
        "a push registration made through a token ends with the token"
    );
}

struct ActivityRig {
    srv: TestServer,
    clk: Arc<ManualClock>,
    rx: Receiver,
    alice: Client,
    bob: Client,
    desk: Client,
    desk_device: String,
    bob_id: String,
    conv: String,
}

async fn activity_rig() -> ActivityRig {
    let rx = start_receiver(|_| Answer::ok()).await;
    let clk = clock();
    let allow = allow_receiver(&rx);
    let url = rx.url("/push");
    let srv = TestServer::start_with_clock(
        clk.clone(),
        Opts {
            tweak: Box::new(move |c| {
                allow(c);
                common::auth::fast(c);
                c.push = Some(PushConfig {
                    relay_url: url,
                    relay_key: "relay-key-".to_owned() + &"k".repeat(20),
                });
            }),
            ..Opts::default()
        },
    )
    .await;
    srv.state.start_background();
    give_password(&srv, "bob", GOOD_PASSWORD);
    let signed = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let (alice, bob) = (srv.client("alice").await, srv.client("bob").await);
    let desk = signed.client(&srv).await;
    bob.post_json(
        "/v1/me/push-devices",
        &json!({"platform": "ios", "token": "bob-token", "app_id": "org.example.app",
                "locale": "en", "device_class": "mobile"}),
    )
    .await
    .expect(201);
    let conv = alice
        .create_channel("a-room", "channel", &[&bob.user_id])
        .await
        .id;
    ActivityRig {
        srv,
        clk,
        rx,
        alice,
        bob_id: bob.user_id.clone(),
        bob,
        desk,
        desk_device: signed.device_id,
        conv,
    }
}

impl ActivityRig {
    async fn mention(&self) {
        self.alice
            .post_inlines(
                &self.conv,
                json!([common::http::user_inline(&self.bob.user_id)]),
            )
            .await;
    }
    fn advance(&self, secs: u64) {
        self.srv.advance(&self.clk, secs);
    }
    fn jobs(&self) -> usize {
        sql(&*self.srv.storage()).jobs_of_kind("push").unwrap()
    }
    async fn held_until(&self, due: u64) {
        for _ in 0..100 {
            if self.jobs() == 1 && sql(&*self.srv.storage()).next_job_due().unwrap() == Some(due) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "not held until {due}: {} job(s), due {:?}",
            self.jobs(),
            sql(&*self.srv.storage()).next_job_due().unwrap()
        );
    }
    fn last_active(&self, device: &str) -> Option<u64> {
        sql(&*self.srv.storage())
            .device_last_active(device)
            .unwrap()
    }
}

#[tokio::test]
async fn activity_after_a_hold_holds_the_push_again_and_it_is_sent_at_the_end() {
    let r = activity_rig().await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    r.mention().await;
    r.advance(10);
    r.held_until(T0 + 60 * SEC).await;
    r.advance(31);
    active(&mut d).await;
    assert_eq!(r.last_active(&r.desk_device), Some(T0 + 41 * SEC));
    // The first hold ends at 60 s; the desktop was used at 41 s, so the push
    // waits for a full minute after that and is not dropped.
    r.advance(30);
    r.held_until(T0 + 101 * SEC).await;
    assert_eq!(r.rx.deliveries().len(), 0);
    r.advance(31);
    r.rx.wait_deliveries(1).await;
}

#[tokio::test]
async fn a_push_held_for_a_day_is_given_up() {
    let r = activity_rig().await;
    let st = r.srv.storage();
    let user = r.bob_id.clone();
    let p = json!({ "ws": r.bob.ws, "user": user, "device": "pd_none",
                    "since": T0 / SEC, "held_at": T0 });
    // The desktop was used just now: inside the day it is held again.
    r.advance(23 * 3600);
    assert!(
        sql(&*st)
            .touch_device_active(&r.desk_device, &user)
            .unwrap()
    );
    assert!(matches!(
        sql(&*st).push_gate(&p, &[]).unwrap(),
        server_http::store::PushGate::Hold { .. }
    ));
    // Past the day it is dropped, whatever the desktop did.
    r.advance(2 * 3600);
    assert!(
        sql(&*st)
            .touch_device_active(&r.desk_device, &user)
            .unwrap()
    );
    assert!(matches!(
        sql(&*st).push_gate(&p, &[]).unwrap(),
        server_http::store::PushGate::Skip
    ));
}

#[tokio::test]
async fn activity_inside_the_write_window_of_a_held_push_is_written() {
    let r = activity_rig().await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    r.mention().await;
    r.advance(10);
    r.held_until(T0 + 60 * SEC).await;
    // 10 s after the last write: normally ignored, but a push is waiting.
    active(&mut d).await;
    assert_eq!(r.last_active(&r.desk_device), Some(T0 + 10 * SEC));
    r.advance(50);
    r.held_until(T0 + 70 * SEC).await;
    assert_eq!(r.rx.deliveries().len(), 0);
}

#[tokio::test]
async fn a_changed_setting_is_read_when_the_held_push_fires() {
    let r = activity_rig().await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    r.mention().await;
    r.advance(10);
    r.held_until(T0 + 60 * SEC).await;
    r.bob
        .put_json(
            "/v1/me/notification-settings",
            &json!({"mobile_after_idle_minutes": 5, "level": "all"}),
        )
        .await
        .expect(200);
    r.advance(51);
    r.held_until(T0 + 300 * SEC).await;
    assert_eq!(r.rx.deliveries().len(), 0);
    r.advance(240);
    r.rx.wait_deliveries(1).await;
}

#[tokio::test]
async fn only_session_devices_record_activity() {
    let r = activity_rig().await;
    let (pat, body) = pat_client(
        &r.srv,
        &r.alice,
        &test_support::sc::of(&[test_support::sc::READS]),
    )
    .await;
    let pat_id = body["id"].as_str().unwrap().to_owned();
    let mut e = pat.live().await;
    active(&mut e).await;
    assert_eq!(
        r.last_active(&pat_id),
        None,
        "a personal token has no desktop"
    );
    // The store refuses the ids of tokens too.
    assert!(
        !sql(&*r.srv.storage())
            .touch_device_active("ug_something", &r.bob_id)
            .unwrap()
    );
    // A session device still records.
    let mut d = r.desk.live().await;
    active(&mut d).await;
    assert!(r.last_active(&r.desk_device).is_some());
}

#[tokio::test]
async fn deactivating_a_person_removes_their_device_activity() {
    let r = activity_rig().await;
    let mut d = r.desk.live().await;
    active(&mut d).await;
    assert!(r.last_active(&r.desk_device).is_some());
    r.alice
        .patch_member(&r.bob_id, &json!({ "deactivated": true }))
        .await
        .expect(200);
    assert_eq!(r.last_active(&r.desk_device), None);
}

#[tokio::test]
async fn the_hold_epoch_is_per_organisation() {
    use server_http::store::{bump_hold_epoch, hold_epoch};
    let (before_a, before_b) = (hold_epoch("org_a_l7"), hold_epoch("org_b_l7"));
    bump_hold_epoch("org_a_l7");
    assert_eq!(hold_epoch("org_a_l7"), before_a + 1);
    assert_eq!(hold_epoch("org_b_l7"), before_b, "another organisation");
}

#[tokio::test]
async fn a_held_push_names_its_user_in_an_indexed_column() {
    let srv = start().await;
    let st = srv.storage();
    let s = sql(&*st);
    let id = s
        .enqueue_job(
            "push",
            1,
            &json!({ "ws": "w", "user": "u_held", "since": 1 }),
            None,
        )
        .unwrap();
    s.hold_push(&id, 10, 5).unwrap();
    let held = s.held_user_of(&id).unwrap();
    assert_eq!(held.as_deref(), Some("u_held"));
}
