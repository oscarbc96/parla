//! Outgoing event subscriptions (protocol 9.9.3): event types, their scopes,
//! deliveries, secrets, and the events of conversations, members, links and
//! uninstalls.

use test_support as common;

use common::apps::{CB, Flow, add_member, channel, count, got};
use common::auth::*;
use common::auto::*;
use common::blocks::para;
use common::db::sql_one;
use common::files_search::png;
use common::http::{Client, Resp, TestServer};
use common::waits::sleep_ms;
use common::wf::{run_watched, wf_make, wf_publish};
use parla_server_ext::ActionRecord;
use protocol::ErrorCode;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use crate::admin_records::Log;

async fn subscribe(bot: &Client, url: &str, events: &[&str]) -> Resp {
    bot.wpost("/subscriptions", &json!({ "url": url, "events": events }))
        .await
}

fn now_s(clk: &server_http::store::ManualClock) -> u64 {
    clk.now_us() / 1_000_000
}

async fn setup(
    rx: &Receiver,
) -> (
    common::http::TestServer,
    Arc<server_http::store::ManualClock>,
) {
    let clk = clock();
    let srv = start_clocked(clk.clone(), allow_receiver(rx)).await;
    (srv, clk)
}

#[test]
fn signatures_verify_only_untampered_fresh_requests() {
    use server_http::automation::{sign_signature, verify_signature};
    let body = br#"{"id":"d_1"}"#;
    let sig = sign_signature("whsec_secret", 1_000, body);
    assert!(sig.starts_with("v1="));
    assert!(verify_signature("whsec_secret", "1000", body, &sig, 1_000));
    assert!(verify_signature("whsec_secret", "1000", body, &sig, 1_299));
    assert!(
        !verify_signature("whsec_secret", "1000", body, &sig, 1_301),
        "replay window"
    );
    assert!(
        !verify_signature("whsec_secret", "1000", body, &sig, 600),
        "future timestamp"
    );
    assert!(
        !verify_signature("whsec_secret", "1000", br#"{"id":"d_2"}"#, &sig, 1_000),
        "tampered body"
    );
    assert!(
        !verify_signature("whsec_other", "1000", body, &sig, 1_000),
        "wrong secret"
    );
    assert!(
        !verify_signature("whsec_secret", "1001", body, &sig, 1_001),
        "timestamp is signed"
    );
    assert!(!verify_signature(
        "whsec_secret",
        "1000",
        body,
        "v1=zz",
        1_000
    ));
    assert!(!verify_signature("whsec_secret", "abc", body, &sig, 1_000));
}

#[tokio::test]
async fn registering_verifies_the_url_with_a_signed_challenge() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let (srv, clk) = setup(&rx).await;
    let a = srv.client("alice").await;
    let (id, bot) = full_bot(&srv, &a, "hooked", None).await;
    let r = subscribe(
        &bot,
        &rx.url("/in"),
        &["message_posted", "reaction_changed"],
    )
    .await;
    r.expect(201);
    let sub = r.json();
    let secret = sub["secret"].as_str().unwrap().to_owned();
    assert!(secret.starts_with("whsec_") && secret.len() >= 40);
    assert_eq!(sub["state"], "active");
    assert_eq!(sub["bot"], json!(id));
    assert_eq!(sub["events"], json!(["message_posted", "reaction_changed"]));

    let hits = rx.hits();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "/in");
    assert_eq!(hits[0].json()["type"], "url_verification");
    assert!(hits[0].json()["challenge"].as_str().unwrap().len() >= 16);
    assert!(
        verify(&secret, &hits[0], now_s(&clk)),
        "the challenge is signed with the new secret"
    );
    // The secret is never shown again.
    let list = bot.wget("/subscriptions").await.expect(200).json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert!(!list.to_string().contains(&secret));
    assert!(list["items"][0].get("secret").is_none());
}

#[tokio::test]
async fn a_receiver_that_fails_the_challenge_is_refused_and_nothing_is_stored() {
    let rx = start_receiver(|_| Answer::ok()).await;
    rx.verify_ok.store(false, Ordering::SeqCst);
    let (srv, _) = setup(&rx).await;
    let a = srv.client("alice").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", None).await;
    let r = subscribe(&bot, &rx.url("/in"), &["message_posted"]).await;
    r.expect(400);
    assert_eq!(r.json()["error"]["detail"]["field"], "url");
    assert!(
        bot.wget("/subscriptions").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn addresses_the_fetcher_rules_forbid_are_refused_at_registration() {
    let srv = start().await; // no allow list: loopback and private ranges stay blocked
    let a = srv.client("alice").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", None).await;
    for url in [
        "http://127.0.0.1:9/hook",
        "http://localhost/hook",
        "http://10.0.0.5/hook",
        "http://192.168.1.2/hook",
        "http://169.254.169.254/latest",
        "http://[::1]/hook",
        "ftp://example.org/hook",
        "http://user:pw@example.org/hook",
        "not a url",
    ] {
        let r = subscribe(&bot, url, &["message_posted"]).await;
        r.expect(400);
        assert_eq!(r.json()["error"]["detail"]["field"], "url", "{url}");
    }
    subscribe(&bot, "http://example.org/hook", &[])
        .await
        .expect(400);
    subscribe(&bot, "http://example.org/hook", &["no_such_event"])
        .await
        .expect(400);
}

#[tokio::test]
async fn an_event_arrives_signed_and_a_tampered_copy_does_not_verify() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let (srv, clk) = setup(&rx).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    let secret = subscribe(&bot, &rx.url("/in"), &["message_posted"])
        .await
        .json()["secret"]
        .as_str()
        .unwrap()
        .to_owned();
    let m = a.post(&g.id, "hello bot").await;

    let hits = rx.wait_deliveries(1).await;
    let hit = &hits[0];
    let body = hit.json();
    assert_eq!(body["type"], "message_posted");
    assert_eq!(body["data"]["type"], "message_posted");
    assert_eq!(body["data"]["message"]["text"], "hello bot");
    assert_eq!(body["data"]["message"]["ts"], m.ts);
    assert!(body["data"]["seq"].is_u64());
    assert_eq!(body["workspace"], json!(a.ws));
    assert_eq!(hit.header("x-parla-event"), Some("message_posted"));
    assert_eq!(hit.header("x-parla-delivery"), body["id"].as_str());
    assert!(verify(&secret, hit, now_s(&clk)));
    // Tampering is caught: changed body, wrong secret, old timestamp.
    let mut tampered = hit.clone();
    tampered.body = serde_json::to_vec(&json!({ "id": "x", "type": "message_posted" })).unwrap();
    assert!(!verify(&secret, &tampered, now_s(&clk)));
    assert!(!verify("whsec_wrong", hit, now_s(&clk)));
    assert!(!verify(&secret, hit, now_s(&clk) + 3_600));
    let _ = bot_id;
}

#[tokio::test]
async fn only_subscribed_types_of_the_bots_own_conversations_and_never_its_own_actions() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let (srv, _) = setup(&rx).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let p = a.create_channel("hidden", "private", &[]).await;
    let (_, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    subscribe(
        &bot,
        &rx.url("/in"),
        &["message_posted", "reaction_changed"],
    )
    .await
    .expect(201);
    let m = a.post(&g.id, "one").await;
    a.post(&p.id, "private, the bot is not in it").await;
    bot.post(&g.id, "my own message").await;
    a.react(&g.id, m.ts, "👍").await.expect(204);
    a.edit_resp(&g.id, m.ts, &json!({ "text": "edited" }))
        .await
        .expect(200); // not subscribed
    let d = rx.wait_deliveries(2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let d2 = rx.deliveries();
    assert_eq!(d2.len(), d.len(), "nothing more arrives");
    let types: Vec<String> = d2
        .iter()
        .map(|h| h.json()["type"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(types, vec!["message_posted", "reaction_changed"]);
}

/// Waits until a delivery job that ran `attempts` times is back in the queue
/// with its retry time set.
async fn wait_retry_scheduled(srv: &common::http::TestServer, attempts: u32) {
    for _ in 0..200 {
        let n = server_http::store::sql(&*srv.storage())
            .jobs_waiting_retry("sub_delivery", attempts)
            .unwrap();
        if n > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the delivery was not rescheduled");
}

#[tokio::test]
async fn failures_retry_with_backoff_under_the_same_delivery_id() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    let rx = start_receiver(move |_| {
        if c2.fetch_add(1, Ordering::SeqCst) < 2 {
            Answer::status(500)
        } else {
            Answer::ok()
        }
    })
    .await;
    let (srv, clk) = setup(&rx).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    subscribe(&bot, &rx.url("/in"), &["message_posted"])
        .await
        .expect(201);
    a.post(&g.id, "retry me").await;
    rx.wait_deliveries(1).await;
    // The retry is due `backoff` after the clock at the moment the failed run
    // is written back, so the clock moves only once the job is rescheduled.
    wait_retry_scheduled(&srv, 1).await;
    assert_eq!(rx.deliveries().len(), 1);
    srv.advance(&clk, 6);
    rx.wait_deliveries(2).await;
    wait_retry_scheduled(&srv, 2).await;
    srv.advance(&clk, 11);
    let all = rx.wait_deliveries(3).await;
    let ids: Vec<&str> = all
        .iter()
        .map(|h| h.header("x-parla-delivery").unwrap())
        .collect();
    assert!(ids.iter().all(|i| *i == ids[0]), "{ids:?}");
    srv.advance(&clk, 3_600);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        rx.deliveries().len(),
        3,
        "a delivered event is not sent again"
    );
}

#[tokio::test]
async fn a_subscription_is_disabled_after_sustained_failure_and_its_owner_told() {
    let rx = start_receiver(|_| Answer::status(500)).await;
    let (srv, clk) = setup(&rx).await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    let sub = subscribe(&bot, &rx.url("/in"), &["message_posted"])
        .await
        .json();
    let sid = sub["id"].as_str().unwrap().to_owned();
    let mut log = Log::open(&srv, &a);
    log.name(&sid, "sub");
    log.name(&bot.user_id, "bot");
    let mut owner = a.live().await;
    let mut other = b.live().await;
    a.post(&g.id, "one").await;
    a.post(&g.id, "two").await;
    for _ in 0..12 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        srv.advance(&clk, 60);
        let s = bot.wget("/subscriptions").await.json();
        if s["items"][0]["state"] == "disabled" {
            break;
        }
    }
    let s = bot.wget("/subscriptions").await.json();
    assert_eq!(s["items"][0]["state"], "disabled", "{s}");
    assert!(s["items"][0]["failures"].as_u64().unwrap() >= 10);
    // The server did it, so the record has no caller and no address.
    let records = log.records();
    let of_sub = |r: &&ActionRecord| r.action.target.kind == "subscription";
    let records: Vec<_> = records.iter().filter(of_sub).collect();
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(
        log.line(records[0]),
        "subscription.changed ok system -> subscription:sub @ws bot=bot"
    );
    assert!(records[0].action.source_ip.is_none());
    let told = quiet_jsons(&mut owner).await;
    let ev = of_kind(&told, "subscription_disabled");
    assert_eq!(ev.len(), 1, "{told:?}");
    assert_eq!(ev[0]["subscription"], json!(sid));
    assert!(ev[0]["reason"].is_string());
    assert!(of_kind(&quiet_jsons(&mut other).await, "subscription_disabled").is_empty());
    // Nothing more is sent while disabled.
    let sent = rx.deliveries().len();
    a.post(&g.id, "three").await;
    srv.advance(&clk, 3_600);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rx.deliveries().len(), sent);
}

#[tokio::test]
async fn re_enabling_resets_the_count_and_delivery_resumes() {
    let healthy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let h2 = healthy.clone();
    let rx = start_receiver(move |_| {
        if h2.load(Ordering::SeqCst) {
            Answer::ok()
        } else {
            Answer::status(503)
        }
    })
    .await;
    let (srv, clk) = setup(&rx).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    let sid = subscribe(&bot, &rx.url("/in"), &["message_posted"])
        .await
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    a.post(&g.id, "one").await;
    a.post(&g.id, "two").await;
    for _ in 0..12 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        srv.advance(&clk, 60);
        if bot.wget("/subscriptions").await.json()["items"][0]["state"] == "disabled" {
            break;
        }
    }
    healthy.store(true, Ordering::SeqCst);
    let r = bot
        .wpatch(
            &format!("/subscriptions/{sid}"),
            &json!({ "enabled": true }),
        )
        .await;
    r.expect(200);
    assert_eq!(r.json()["state"], "active");
    assert_eq!(r.json()["failures"], 0);
    let before = rx.deliveries().len();
    a.post(&g.id, "three").await;
    let d = rx.wait_deliveries(before + 1).await;
    assert_eq!(d.last().unwrap().json()["data"]["message"]["text"], "three");
}

#[tokio::test]
async fn the_queue_of_a_slow_receiver_is_bounded() {
    // A receiver that stalls: connections are accepted, answers come late.
    let slow = start_receiver_slow(Duration::from_millis(500), |_| Answer::ok()).await;
    let clk = clock();
    let srv = start_clocked(clk.clone(), allow_receiver(&slow)).await;
    // Every delivery stays in flight until the posts are in: on a loaded
    // machine the 160 posts take long enough for a 500 ms receiver to drain
    // the queue, so the stall is held rather than timed. Closing the
    // semaphore lets every held and later delivery through.
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let g2 = gate.clone();
    srv.state.jobs.set_probe(Arc::new(move |kind: &str| {
        let hold = kind == "sub_delivery";
        let g2 = g2.clone();
        Box::pin(async move {
            if hold {
                let _ = g2.acquire().await;
            }
        })
    }));
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    subscribe(&bot, &slow.url("/in"), &["message_posted"])
        .await
        .expect(201);
    for i in 0..160 {
        a.post(&g.id, &format!("m{i}")).await;
    }
    let s = bot.wget("/subscriptions").await.json();
    // The queue holds 100; the 60 posts after it was full were dropped.
    assert_eq!(s["items"][0]["dropped"], 60, "{s}");
    assert_eq!(s["items"][0]["pending"], 100, "{s}");
    // Once the receiver answers, the queue drains to it.
    gate.close();
    common::convs_people::poll("a delivery after the stall", || async {
        (!slow.deliveries().is_empty()).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_redirect_is_a_failure_and_is_never_followed() {
    let elsewhere = start_receiver(|_| Answer::ok()).await;
    let target = elsewhere.url("/stolen");
    let rx = start_receiver(move |_| Answer {
        status: 302,
        body: vec![],
        location: Some(target.clone()),
    })
    .await;
    let clk = clock();
    let port2 = elsewhere.port;
    let port = rx.port;
    let srv = start_clocked(clk.clone(), move |c| {
        c.previews.allow_hosts = vec!["127.0.0.1".into()];
        c.previews.allow_ports = vec![port, port2];
        c.deliveries.allow_hosts = vec!["127.0.0.1".into()];
        c.deliveries.allow_ports = vec![port, port2];
        c.deliveries.allow_http = true;
    })
    .await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    subscribe(&bot, &rx.url("/in"), &["message_posted"])
        .await
        .expect(201);
    a.post(&g.id, "go").await;
    rx.wait_deliveries(1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(elsewhere.hits().is_empty(), "the redirect was not followed");
    let s = bot.wget("/subscriptions").await.json();
    assert!(s["items"][0]["failures"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn management_needs_the_scope_and_the_owning_bot() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let (srv, _) = setup(&rx).await;
    let a = srv.client("alice").await;
    let id = make_bot(&a, "noscope").await;
    let plain = bot_client(
        &srv,
        &a,
        &id,
        &test_support::sc::of(&[test_support::sc::READS, test_support::sc::WRITES]),
    )
    .await;
    let r = subscribe(&plain, &rx.url("/x"), &["message_posted"]).await;
    r.expect(403);
    assert_eq!(r.json()["error"]["detail"]["scope"], "subscriptions");
    plain.wget("/subscriptions").await.expect(403);

    let (_, one) = full_bot(&srv, &a, "one", None).await;
    let (_, two) = full_bot(&srv, &a, "two", None).await;
    let sid = subscribe(&one, &rx.url("/one"), &["message_posted"])
        .await
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        two.wget("/subscriptions").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    two.wpatch(
        &format!("/subscriptions/{sid}"),
        &json!({ "events": ["message_updated"] }),
    )
    .await
    .expect(404);
    two.wdelete(&format!("/subscriptions/{sid}"))
        .await
        .expect(404);
    two.wpost(&format!("/subscriptions/{sid}/rotate"), &json!({}))
        .await
        .expect(404);
    // An admin sees all and may remove; a plain member sees none.
    assert_eq!(
        a.wget("/subscriptions").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    srv.client("bob")
        .await
        .wget("/subscriptions")
        .await
        .expect(403);
    one.wpatch(
        &format!("/subscriptions/{sid}"),
        &json!({ "events": ["message_updated", "message_deleted"] }),
    )
    .await
    .expect(200);
    one.wdelete(&format!("/subscriptions/{sid}"))
        .await
        .expect(204);
    assert!(
        one.wget("/subscriptions").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn rotation_invalidates_the_old_secret_and_each_bot_holds_at_most_five() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let (srv, clk) = setup(&rx).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    let created = subscribe(&bot, &rx.url("/in"), &["message_posted"])
        .await
        .json();
    let (sid, old) = (
        created["id"].as_str().unwrap().to_owned(),
        created["secret"].as_str().unwrap().to_owned(),
    );
    let rot = bot
        .wpost(&format!("/subscriptions/{sid}/rotate"), &json!({}))
        .await;
    rot.expect(200);
    let new = rot.json()["secret"].as_str().unwrap().to_owned();
    assert_ne!(old, new);
    a.post(&g.id, "after rotation").await;
    let hit = rx.wait_deliveries(1).await.remove(0);
    assert!(verify(&new, &hit, now_s(&clk)));
    assert!(!verify(&old, &hit, now_s(&clk)));
    for i in 0..4 {
        subscribe(&bot, &rx.url(&format!("/more{i}")), &["message_posted"])
            .await
            .expect(201);
    }
    subscribe(&bot, &rx.url("/sixth"), &["message_posted"])
        .await
        .expect(409);
}

#[tokio::test]
async fn commands_and_clicks_reach_a_bot_that_has_no_socket_through_its_subscription() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let (srv, clk) = setup(&rx).await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    bot.wpost(
        "/commands",
        &json!({ "name": "ping", "description": "pings" }),
    )
    .await
    .expect(201);
    let secret = subscribe(&bot, &rx.url("/in"), &["command_invoked"])
        .await
        .json()["secret"]
        .as_str()
        .unwrap()
        .to_owned();
    b.wpost(
        "/commands/ping/invoke",
        &json!({ "conversation": g.id, "text": "now" }),
    )
    .await
    .expect(202);
    let hit = rx.wait_deliveries(1).await.remove(0);
    assert!(verify(&secret, &hit, now_s(&clk)));
    let data = &hit.json()["data"];
    assert_eq!(hit.json()["type"], "command_invoked");
    assert_eq!(data["command"], "ping");
    assert_eq!(data["user"], json!(b.user_id));
    let handle = data["response"].as_str().unwrap();
    bot.wpost(
        &format!("/responses/{handle}"),
        &json!({ "mode": "in_channel", "text": "pong" }),
    )
    .await
    .expect(200);
    let _: Value = json!(null);
}

#[tokio::test]
async fn an_admin_can_disable_another_bots_subscription_but_not_enable_or_edit_it() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let (srv, _) = setup(&rx).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "watched", Some(&g.id)).await;
    let sid = subscribe(&bot, &rx.url("/in"), &["message_posted"])
        .await
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let bob = b.user_id.clone();
    a.patch_member(&bob, &json!({ "role": "admin" }))
        .await
        .expect(200);
    let path = format!("/subscriptions/{sid}");
    // A plain member manages nothing.
    c.wpatch(&path, &json!({ "enabled": false }))
        .await
        .expect(403);
    // An admin who does not own the bot: edit and enable are refused.
    b.wpatch(&path, &json!({ "events": ["message_updated"] }))
        .await
        .expect(403);
    b.wpatch(&path, &json!({ "enabled": true }))
        .await
        .expect(403);
    b.wpatch(
        &path,
        &json!({ "enabled": false, "events": ["message_updated"] }),
    )
    .await
    .expect(403);
    assert_eq!(
        a.wget("/subscriptions").await.json()["items"][0]["state"],
        "active"
    );
    // Disabling is allowed.
    let r = b.wpatch(&path, &json!({ "enabled": false })).await;
    r.expect(200);
    assert_eq!(r.json()["state"], "disabled");
    assert_eq!(
        a.wget("/subscriptions").await.json()["items"][0]["state"],
        "disabled"
    );
    // Still not theirs to enable.
    b.wpatch(&path, &json!({ "enabled": true }))
        .await
        .expect(403);
    // The owner re-enables it.
    let r = a.wpatch(&path, &json!({ "enabled": true })).await;
    r.expect(200);
    assert_eq!(r.json()["state"], "active");
}

async fn wait_for(rx: &Receiver, ty: &str, n: usize) -> Vec<Value> {
    for _ in 0..200 {
        let d: Vec<Value> = got(rx)
            .into_iter()
            .filter(|(t, _)| t == ty)
            .map(|(_, d)| d)
            .collect();
        if d.len() >= n {
            return d;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("expected {n} {ty}, got {:?}", got(rx));
}

fn of_type(rx: &Receiver, ty: &str) -> Vec<Value> {
    got(rx)
        .into_iter()
        .filter(|(t, _)| t == ty)
        .map(|(_, d)| d)
        .collect()
}

#[tokio::test]
async fn app_events_cover_workspace_removal_and_edits_that_add_files_or_links() {
    let rx = start_receiver(|_| common::auto::Answer::ok()).await;
    let srv = common::auth::start_with(allow_receiver(&rx)).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let room = b.create_channel("watched", "channel", &[&c.user_id]).await;
    let secret = b
        .create_channel("unwatched", "private", &[&c.user_id])
        .await;
    let bot_id = make_bot(&a, "watcher").await;
    let bot = bot_client(
        &srv,
        &a,
        &bot_id,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            test_support::sc::FILES,
            &["subscriptions"],
        ]),
    )
    .await;
    b.post_json(
        &b.wpath(&format!("/conversations/{}/members", room.id)),
        &json!({ "user_ids": [bot_id] }),
    )
    .await
    .expect(200);
    bot.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/in"),
                 "events": ["member_left", "file_shared", "link_shared"] }),
    )
    .await
    .expect(201);
    a.wput(
        &format!("/bots/{bot_id}/link-domains"),
        &json!({ "domains": ["docs.example.com"] }),
    )
    .await
    .expect(200);

    // An edit that adds a link, then one that adds a file (an image block).
    let m = b.post(&room.id, "plain words").await;
    b.edit_resp(
        &room.id,
        m.ts,
        &json!({ "text": "now see https://docs.example.com/doc/1 here" }),
    )
    .await
    .expect(200);
    let links = wait_for(&rx, "link_shared", 1).await;
    assert_eq!(links[0]["message_ts"], json!(m.ts));
    assert_eq!(links[0]["links"][0]["domain"], "docs.example.com");
    // Saving the same text again adds nothing.
    b.edit_resp(
        &room.id,
        m.ts,
        &json!({ "text": "now see https://docs.example.com/doc/1 here, again" }),
    )
    .await
    .expect(200);
    let f = b
        .upload("pic.png", "image/png", common::files_search::png(2, 2))
        .await;
    b.edit_resp(
        &room.id,
        m.ts,
        &json!({ "content": { "blocks": [
            para("now see https://docs.example.com/doc/1 here, again"),
            { "type": "image", "file": f.id }
        ] } }),
    )
    .await
    .expect(200);
    let files = wait_for(&rx, "file_shared", 1).await;
    assert_eq!(files[0]["files"], json!([f.id]));
    assert_eq!(files[0]["conversation"], json!(room.id));
    // An edit in a conversation the app is not in tells it nothing.
    let hidden = b.post(&secret.id, "secret words").await;
    b.edit_resp(
        &secret.id,
        hidden.ts,
        &json!({ "text": "see https://docs.example.com/doc/9" }),
    )
    .await
    .expect(200);

    // Removing a person from the workspace is a `member_left` for each of
    // their conversations the app can see, and for no other.
    a.delete(&a.wpath(&format!("/admin/members/{}", c.user_id)))
        .await
        .expect(204);
    let left = wait_for(&rx, "member_left", 1).await;
    assert_eq!(left[0]["user"], json!(c.user_id));
    assert_eq!(left[0]["conversation"], json!(room.id));
    assert_eq!(of_type(&rx, "member_left").len(), 1, "{:?}", got(&rx));
    assert_eq!(of_type(&rx, "link_shared").len(), 1, "{:?}", got(&rx));
    assert_eq!(of_type(&rx, "file_shared").len(), 1, "{:?}", got(&rx));
}

async fn server_for(rx: &Receiver) -> TestServer {
    start_with(allow_receiver(rx)).await
}

async fn join(c: &Client, conv: &str) {
    c.post_json(&c.wpath(&format!("/conversations/{conv}/join")), &json!({}))
        .await
        .expect(200);
}

async fn subscribe_to(bot: &Client, rx: &Receiver, events: &[&str]) {
    bot.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/in"), "events": events }),
    )
    .await
    .expect(201);
}

/// Waits until `n` deliveries of `ty` arrived.
async fn until_delivered(rx: &Receiver, ty: &str, n: usize) {
    for _ in 0..100 {
        if count(rx, ty) >= n {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("expected {n} {ty}, got {:?}", got(rx));
}

#[tokio::test]
async fn conversation_member_pin_profile_and_emoji_events_reach_a_subscription() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = server_for(&rx).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "watcher", Some(&g.id)).await;
    subscribe_to(
        &bot,
        &rx,
        &[
            "member_joined",
            "member_left",
            "conversation_created",
            "conversation_renamed",
            "conversation_archived",
            "conversation_unarchived",
            "pin_added",
            "pin_removed",
            "emoji_changed",
            "user_profile_changed",
        ],
    )
    .await;

    // A new public channel is a fact every member sees, so the app hears it.
    let ops = channel(&a, "ops", "channel", &[]).await;
    until_delivered(&rx, "conversation_created", 1).await;
    let created = got(&rx).remove(0).1;
    assert_eq!(created["conversation"], json!(ops));
    assert_eq!(created["name"], "ops");
    // What happens inside a channel it is not in stays unseen.
    join(&b, &ops).await;
    a.post_json(&a.wpath(&format!("/conversations/{ops}/leave")), &json!({}))
        .await
        .expect(204);
    add_member(&b, &ops, &bot_id).await;
    until_delivered(&rx, "member_joined", 1).await;
    let joined = got(&rx)
        .into_iter()
        .find(|(t, _)| t == "member_joined")
        .unwrap()
        .1;
    assert_eq!(joined["user"], json!(bot_id));
    assert_eq!(joined["conversation"], json!(ops));

    b.post_json(&b.wpath(&format!("/conversations/{ops}/leave")), &json!({}))
        .await
        .expect(204);
    until_delivered(&rx, "member_left", 1).await;
    let left = got(&rx)
        .into_iter()
        .find(|(t, _)| t == "member_left")
        .unwrap()
        .1;
    assert_eq!(left["user"], json!(b.user_id));

    a.patch_json(
        &a.wpath(&format!("/conversations/{ops}")),
        &json!({ "name": "ops-team" }),
    )
    .await
    .expect(200);
    a.patch_json(
        &a.wpath(&format!("/conversations/{ops}")),
        &json!({ "is_archived": true }),
    )
    .await
    .expect(200);
    a.patch_json(
        &a.wpath(&format!("/conversations/{ops}")),
        &json!({ "is_archived": false }),
    )
    .await
    .expect(200);
    until_delivered(&rx, "conversation_renamed", 1).await;
    until_delivered(&rx, "conversation_archived", 1).await;
    until_delivered(&rx, "conversation_unarchived", 1).await;
    let renamed = got(&rx)
        .into_iter()
        .find(|(t, _)| t == "conversation_renamed")
        .unwrap()
        .1;
    assert_eq!(renamed["name"], "ops-team");
    assert_eq!(renamed["previous_name"], "ops");

    let m = bot.post(&g.id, "pin me").await;
    a.pin(&g.id, m.ts).await.expect(204);
    a.unpin(&g.id, m.ts).await.expect(204);
    until_delivered(&rx, "pin_added", 1).await;
    until_delivered(&rx, "pin_removed", 1).await;
    let pin = got(&rx)
        .into_iter()
        .find(|(t, _)| t == "pin_added")
        .unwrap()
        .1;
    assert_eq!(pin["ts"], json!(m.ts));

    b.patch_json("/v1/me/profile", &json!({ "title": "Engineer" }))
        .await
        .expect(200);
    until_delivered(&rx, "user_profile_changed", 1).await;

    let f = a.upload("parrot.png", "image/png", png(32, 32)).await;
    a.emoji_new(&json!({ "name": "parrot", "file": f.id }))
        .await
        .expect(201);
    until_delivered(&rx, "emoji_changed", 1).await;
}

#[tokio::test]
async fn an_app_outside_a_private_conversation_hears_nothing_of_it() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = server_for(&rx).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "nosy", Some(&g.id)).await;
    let wide = bot_client(
        &srv,
        &a,
        &bot_id,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            test_support::sc::FILES,
            &["subscriptions"],
        ]),
    )
    .await;
    subscribe_to(
        &wide,
        &rx,
        &[
            "member_joined",
            "member_left",
            "conversation_created",
            "conversation_renamed",
            "conversation_archived",
            "conversation_unarchived",
            "pin_added",
            "pin_removed",
            "app_mentioned",
            "file_shared",
        ],
    )
    .await;
    // Private channel without the app, with a member added, a pin, a rename,
    // an archive, a mention of the app and a file.
    let secret = channel(&a, "secret", "private", &[]).await;
    add_member(&a, &secret, &b.user_id).await;
    let m = a.post(&secret, "classified").await;
    a.pin(&secret, m.ts).await.expect(204);
    a.unpin(&secret, m.ts).await.expect(204);
    a.patch_json(
        &a.wpath(&format!("/conversations/{secret}")),
        &json!({ "name": "secret2" }),
    )
    .await
    .expect(200);
    a.post_inlines(
        &secret,
        json!([
            common::http::text_inline("hi "),
            common::http::user_inline(&bot_id)
        ]),
    )
    .await;
    let f = a.upload("x.png", "image/png", png(8, 8)).await;
    a.post_resp(&secret, &json!({ "text": "a file", "files": [f.id] }))
        .await
        .expect(201);
    a.patch_json(
        &a.wpath(&format!("/conversations/{secret}")),
        &json!({ "is_archived": true }),
    )
    .await
    .expect(200);
    // A public pin is the sentinel: once it arrives the rest had its turn.
    let p = bot.post(&g.id, "public").await;
    a.pin(&g.id, p.ts).await.expect(204);
    until_delivered(&rx, "pin_added", 1).await;
    for (ty, data) in got(&rx) {
        assert_ne!(
            data["conversation"],
            json!(secret),
            "{ty} leaked a private conversation: {data}"
        );
    }
    assert_eq!(count(&rx, "pin_added"), 1);
    assert_eq!(count(&rx, "conversation_created"), 0, "{:?}", got(&rx));
    assert_eq!(count(&rx, "app_mentioned"), 0);
    assert_eq!(count(&rx, "file_shared"), 0);
}

#[tokio::test]
async fn mentions_and_files_in_a_conversation_the_app_is_in_are_delivered() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = server_for(&rx).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "helper", Some(&g.id)).await;
    // The token needs the files scope for file_shared.
    let wide = bot_client(
        &srv,
        &a,
        &bot_id,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            test_support::sc::FILES,
            &["subscriptions"],
        ]),
    )
    .await;
    subscribe_to(&wide, &rx, &["app_mentioned", "file_shared"]).await;
    // Plain text is never parsed into a mention.
    b.post(&g.id, &format!("hello @helper {bot_id}")).await;
    let m = b
        .post_inlines(
            &g.id,
            json!([
                common::http::text_inline("ping "),
                common::http::user_inline(&bot_id)
            ]),
        )
        .await;
    until_delivered(&rx, "app_mentioned", 1).await;
    let d = got(&rx).remove(0).1;
    assert_eq!(d["ts"], json!(m.ts));
    assert_eq!(d["user"], json!(b.user_id));
    assert_eq!(d["conversation"], json!(g.id));
    let f = b.upload("x.png", "image/png", png(8, 8)).await;
    b.post_resp(&g.id, &json!({ "text": "see", "files": [f.id] }))
        .await
        .expect(201);
    until_delivered(&rx, "file_shared", 1).await;
    let d = got(&rx)
        .into_iter()
        .find(|(t, _)| t == "file_shared")
        .unwrap()
        .1;
    assert_eq!(d["files"], json!([f.id]));
    assert_eq!(count(&rx, "app_mentioned"), 1);
    let _ = bot;
}

#[tokio::test]
async fn event_types_need_the_scope_of_what_they_show() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = server_for(&rx).await;
    let a = srv.client("alice").await;
    let id = make_bot(&a, "scoped").await;
    let narrow = bot_client(
        &srv,
        &a,
        &id,
        &test_support::sc::of(&[test_support::sc::READS, &["subscriptions"]]),
    )
    .await;
    let body = |e: &str| json!({ "url": rx.url("/in"), "events": [e] });
    narrow
        .wpost("/subscriptions", &body("member_left"))
        .await
        .expect(201);
    narrow
        .wpost("/subscriptions", &body("file_shared"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    narrow
        .wpost("/subscriptions", &body("link_shared"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    narrow
        .wpost("/subscriptions", &body("no_such_event"))
        .await
        .expect(400);
    let wide = bot_client(
        &srv,
        &a,
        &id,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            test_support::sc::FILES,
            &["subscriptions"],
        ]),
    )
    .await;
    wide.wpost("/subscriptions", &body("file_shared"))
        .await
        .expect(201);
    wide.wpost("/subscriptions", &body("link_shared"))
        .await
        .expect(201);
}

#[tokio::test]
async fn revoking_a_token_and_opening_the_home_view_are_delivered() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = server_for(&rx).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (bot_id, bot) = full_bot(&srv, &a, "homey", None).await;
    subscribe_to(&bot, &rx, &["tokens_revoked", "home_opened"]).await;
    bot.wput(
        &format!("/bots/{bot_id}/home"),
        &json!({ "content": { "blocks": [
            { "type": "paragraph", "inlines": [{ "type": "text", "text": "hi" }] } ] } }),
    )
    .await
    .expect(204);
    b.wget(&format!("/bots/{bot_id}/home")).await;
    until_delivered(&rx, "home_opened", 1).await;
    assert_eq!(
        got(&rx)
            .into_iter()
            .find(|(t, _)| t == "home_opened")
            .unwrap()
            .1["user"],
        json!(b.user_id)
    );
    let extra = a
        .wpost(
            &format!("/bots/{bot_id}/tokens"),
            &json!({ "name": "spare", "scopes": test_support::sc::of(&[test_support::sc::READS]) }),
        )
        .await
        .expect(201)
        .json();
    let tid = extra["id"].as_str().unwrap().to_owned();
    a.wdelete(&format!("/bots/{bot_id}/tokens/{tid}"))
        .await
        .expect(204);
    until_delivered(&rx, "tokens_revoked", 1).await;
    assert_eq!(
        got(&rx)
            .into_iter()
            .find(|(t, _)| t == "tokens_revoked")
            .unwrap()
            .1["tokens"],
        json!([tid])
    );
}

async fn install_app(srv: &TestServer, scopes: &[&str]) -> Client {
    give_password(srv, "alice", GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let c = a
        .wpost(
            "/integrations/clients",
            &json!({ "name": "Ticketer", "description": "files tickets",
                     "redirect_uris": [CB], "scopes": scopes }),
        )
        .await
        .expect(201)
        .json();
    let f = Flow {
        pkce: pkce(),
        state: server_http::auth::tokens::random_token(12),
    };
    let id = c["id"].as_str().unwrap().to_owned();
    let q = serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", id.as_str()),
        ("redirect_uri", CB),
        ("state", f.state.as_str()),
        ("code_challenge", f.pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("scope", &scopes.join(" ")),
    ])
    .unwrap();
    let mut b = Browser::new(srv);
    let p = b.get(&format!("/oauth/authorize?{q}")).await;
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    let page = b.follow(&p.location()).await;
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &page.csrf()), ("action", "allow")],
        )
        .await;
    let code = query_of(&p.location())["code"].clone();
    let r = form_post(
        srv,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &id),
            ("client_secret", c["client_secret"].as_str().unwrap()),
            ("code", &code),
            ("code_verifier", f.pkce.verifier.as_str()),
            ("redirect_uri", CB),
        ],
    )
    .await;
    r.expect(200);
    Client::new(&srv.base, r.json()["access_token"].as_str().unwrap()).await
}

#[tokio::test]
async fn uninstalling_an_app_tells_its_subscription_before_it_is_removed() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let a = srv.client("alice").await;
    let app = install_app(
        &srv,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            &["subscriptions"],
        ]),
    )
    .await;
    subscribe_to(&app, &rx, &["app_uninstalled", "tokens_revoked"]).await;
    let list = a.wget("/integrations").await.expect(200).json();
    let inst = list["items"][0]["id"].as_str().unwrap().to_owned();
    a.wdelete(&format!("/integrations/{inst}"))
        .await
        .expect(204);
    until_delivered(&rx, "app_uninstalled", 1).await;
    // Once told, the subscription is gone with the app.
    for _ in 0..100 {
        let subs = a.wget("/subscriptions").await.expect(200).json();
        if subs["items"].as_array().unwrap().is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the subscription stayed");
}

async fn app_receiver() -> (common::auto::Receiver, TestServer) {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    (rx, srv)
}

fn deliveries_of(rx: &common::auto::Receiver, ty: &str) -> Vec<Value> {
    got(rx)
        .into_iter()
        .filter(|(t, _)| t == ty)
        .map(|x| x.1)
        .collect()
}

const NEW_EVENTS: [&str; 4] = [
    "user_group_changed",
    "conversation_topic_changed",
    "user_status_changed",
    "conversation_deleted",
];

#[tokio::test]
async fn groups_topics_statuses_and_deleted_conversations_reach_a_subscription() {
    let (rx, srv) = app_receiver().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "watcher", Some(&g.id)).await;
    subscribe_to(&bot, &rx, &NEW_EVENTS).await;

    // User groups: created, changed, deleted.
    let grp = a
        .wpost(
            "/user-groups",
            &json!({"handle": "writers", "name": "Writers", "member_ids": []}),
        )
        .await
        .expect(201)
        .json();
    let gid = grp["id"].as_str().unwrap().to_owned();
    a.wpatch(&format!("/user-groups/{gid}"), &json!({"name": "Authors"}))
        .await
        .expect(200);
    a.wdelete(&format!("/user-groups/{gid}")).await.expect(204);
    until_delivered(&rx, "user_group_changed", 3).await;
    // The protocol does not order deliveries, so compare as sets.
    let mut changes: Vec<(String, String)> = deliveries_of(&rx, "user_group_changed")
        .iter()
        .map(|d| {
            (
                d["group"].as_str().unwrap().to_owned(),
                d["change"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    changes.sort();
    assert_eq!(
        changes,
        vec![
            (gid.clone(), "created".into()),
            (gid.clone(), "deleted".into()),
            (gid.clone(), "updated".into())
        ]
    );

    // A public channel the app is not in: topic, purpose, then deletion.
    let ops = a.create_channel("ops", "channel", &[]).await.id;
    a.patch_json(
        &a.wpath(&format!("/conversations/{ops}")),
        &json!({"topic": "ship it", "purpose": "release"}),
    )
    .await
    .expect(200);
    until_delivered(&rx, "conversation_topic_changed", 2).await;
    let t = deliveries_of(&rx, "conversation_topic_changed");
    assert_eq!(t[0]["conversation"], json!(ops));
    assert_eq!(t[0]["by"], json!(a.user_id));
    let mut fields: Vec<&str> = t.iter().map(|d| d["field"].as_str().unwrap()).collect();
    fields.sort_unstable();
    assert_eq!(fields, ["purpose", "topic"]);
    // An unchanged value says nothing.
    a.patch_json(
        &a.wpath(&format!("/conversations/{ops}")),
        &json!({"topic": "ship it"}),
    )
    .await
    .expect(200);

    // A status.
    a.put_json(
        "/v1/me/status",
        &json!({"emoji": ":tada:", "text": "party"}),
    )
    .await
    .expect(204);
    until_delivered(&rx, "user_status_changed", 1).await;
    assert_eq!(
        deliveries_of(&rx, "user_status_changed")[0]["user"],
        json!(a.user_id)
    );

    a.wdelete(&format!("/conversations/{ops}"))
        .await
        .expect(204);
    until_delivered(&rx, "conversation_deleted", 1).await;
    let d = deliveries_of(&rx, "conversation_deleted");
    assert_eq!(d[0]["conversation"], json!(ops));
    assert_eq!(d[0]["by"], json!(a.user_id));
    assert_eq!(deliveries_of(&rx, "conversation_topic_changed").len(), 2);
}

#[tokio::test]
async fn a_private_conversation_the_app_is_not_in_stays_unseen() {
    let (rx, srv) = app_receiver().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "watcher", Some(&g.id)).await;
    subscribe_to(&bot, &rx, &NEW_EVENTS).await;
    let secret = a
        .create_channel("secret", "private", &[&b.user_id])
        .await
        .id;
    a.patch_json(
        &a.wpath(&format!("/conversations/{secret}")),
        &json!({"topic": "hidden"}),
    )
    .await
    .expect(200);
    a.wdelete(&format!("/conversations/{secret}"))
        .await
        .expect(204);
    // A later event the app does see proves the earlier ones were passed over.
    a.wpost(
        "/user-groups",
        &json!({"handle": "late", "name": "Late", "member_ids": []}),
    )
    .await
    .expect(201);
    until_delivered(&rx, "user_group_changed", 1).await;
    assert!(deliveries_of(&rx, "conversation_topic_changed").is_empty());
    assert!(deliveries_of(&rx, "conversation_deleted").is_empty());
}

#[tokio::test]
async fn the_new_event_names_can_be_subscribed_to_and_others_are_refused() {
    let (rx, srv) = app_receiver().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "watcher", Some(&g.id)).await;
    subscribe_to(&bot, &rx, &NEW_EVENTS).await;
    bot.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/in"), "events": ["user_group_changed", "nonsense"] }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn bot_authored_messages_reach_subscriptions_only_when_they_opt_in() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, listener) = full_bot(&srv, &a, "listener", Some(&g.id)).await;
    let (_, talker) = full_bot(&srv, &a, "talker", Some(&g.id)).await;
    listener
        .wpost(
            "/subscriptions",
            &json!({ "url": rx.url("/in"), "events": ["message_posted"] }),
        )
        .await
        .expect(201);
    talker.post(&g.id, "from a bot").await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(rx.deliveries().is_empty(), "bot message not delivered");
    a.post(&g.id, "from a person").await;
    rx.wait_deliveries(1).await;

    let old = listener.wget("/subscriptions").await.json()["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    listener
        .wdelete(&format!("/subscriptions/{old}"))
        .await
        .expect(204);
    let s2: Value = listener
        .wpost(
            "/subscriptions",
            &json!({ "url": rx.url("/in"), "events": ["message_posted"], "include_bots": true }),
        )
        .await
        .json();
    assert!(s2["id"].is_string(), "{s2}");
    talker.post(&g.id, "second bot message").await;
    rx.wait_deliveries(2).await;
    listener.post(&g.id, "my own message").await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(rx.deliveries().len(), 2, "never a bot's own");
}

#[tokio::test]
async fn deliveries_do_not_inherit_the_link_preview_allow_list() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let port = rx.port;
    let srv = start_with(move |c| {
        c.previews.allow_hosts = vec!["127.0.0.1".into()];
        c.previews.allow_ports = vec![port];
    })
    .await;
    let a = srv.client("alice").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", None).await;
    let r = bot
        .wpost(
            "/subscriptions",
            &json!({ "url": rx.url("/in"), "events": ["message_posted"] }),
        )
        .await;
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
    let msg = r.json()["error"]["detail"].to_string() + &r.json()["error"]["message"].to_string();
    for leak in ["blocked", "status_", "unreachable", "timeout", "redirect"] {
        assert!(!msg.contains(leak), "the error reveals `{leak}`: {msg}");
    }
}

#[tokio::test]
async fn deliveries_are_https_only_unless_the_test_seam_allows_http() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let port = rx.port;
    let srv = start_with(move |c| {
        c.deliveries.allow_hosts = vec!["127.0.0.1".into()];
        c.deliveries.allow_ports = vec![port];
    })
    .await;
    let a = srv.client("alice").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", None).await;
    let r = bot
        .wpost(
            "/subscriptions",
            &json!({ "url": rx.url("/in"), "events": ["message_posted"] }),
        )
        .await;
    assert_eq!(r.status, 400);
    assert!(rx.hits().is_empty(), "plain http was contacted");
}

#[tokio::test]
async fn subscription_secrets_are_sealed_at_rest_and_plaintext_rows_are_upgraded() {
    if common::pg::sqlite_only("it reads the SQLite file or its key table") {
        return;
    }
    let rx = start_receiver(|_| Answer::ok()).await;
    let key = server_http::crypt::SecretKey::generate();
    let srv = start_with({
        let allow = allow_receiver(&rx);
        move |c| {
            allow(c);
            c.encryption.master_key = Some(server_http::crypt::SecretKey::parse(&key).unwrap());
        }
    })
    .await;
    srv.state.start_background();
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    let r = bot
        .wpost(
            "/subscriptions",
            &json!({ "url": rx.url("/in"), "events": ["message_posted"] }),
        )
        .await;
    r.expect(201);
    let secret = r.json()["secret"].as_str().unwrap().to_owned();
    let stored = sql_one(&srv, "SELECT secret FROM subscriptions");
    assert_ne!(stored, secret, "the signing secret is stored in clear");
    assert!(server_http::crypt::Sealer::is_sealed(&stored), "{stored}");
    // Deliveries still verify with the secret the owner holds.
    a.post(&g.id, "hello").await;
    let hits = rx.wait_deliveries(1).await;
    assert!(hits[0].header("x-parla-signature").is_some());
    // An old plaintext row is sealed when it is next used.
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute("UPDATE subscriptions SET secret = ?1", [&secret])
        .unwrap();
    drop(db);
    a.post(&g.id, "again").await;
    rx.wait_deliveries(2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let stored = sql_one(&srv, "SELECT secret FROM subscriptions");
    assert!(
        server_http::crypt::Sealer::is_sealed(&stored),
        "not upgraded: {stored}"
    );
}

async fn run_with(c: &Client, id: &str, conv: &str, vars: Value) -> Value {
    run_watched(c, c, id, conv, vars).await
}

#[tokio::test]
async fn with_delivery_left_out_no_outbound_job_runs() {
    use common::auto::*;
    use server_http::{Part, Parts};
    let rx = start_receiver(|_| Answer::ok()).await;
    let allow = allow_receiver(&rx);
    let srv = TestServer::start_built(
        move |c| {
            allow(c);
            fast(c);
        },
        |b| b.parts(Parts::all().without(Part::Delivery)),
    )
    .await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    // A subscription: nothing is delivered.
    let (_, bot) = full_bot(&srv, &a, "hooked", Some(&g.id)).await;
    bot.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/in"), "events": ["message_posted"] }),
    )
    .await
    .expect(201);
    a.post(&g.id, "hello hook").await;
    // A workflow's webhook step fails instead of calling out.
    let id = wf_make(
        &a,
        json!({ "kind": "manual" }),
        json!([{ "type": "webhook", "url": rx.url("/hook"), "body": "{}" }]),
    )
    .await;
    wf_publish(&a, &id).await.expect(200);
    let j = run_with(&a, &id, &g.id, json!({})).await;
    assert_eq!(j["status"], "failed", "{j}");
    sleep_ms(1200).await;
    // (Creating a subscription verifies its address at once; that is not a job.)
    let paths: Vec<_> = rx
        .hits()
        .iter()
        .map(|h| (h.path.clone(), h.json()["type"].clone()))
        .filter(|(_, t)| t != "url_verification")
        .collect();
    assert!(paths.is_empty(), "{paths:?}");
}

#[tokio::test]
async fn an_uninstalled_app_gets_only_the_uninstall_notice() {
    use common::auto::*;
    let down = Arc::new(AtomicBool::new(true));
    let answered: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let (d2, a2) = (down.clone(), answered.clone());
    let rx = start_receiver(move |h| {
        if d2.load(Ordering::SeqCst) {
            return Answer::status(500);
        }
        a2.lock()
            .unwrap()
            .push(h.json()["type"].as_str().unwrap_or_default().to_owned());
        Answer::ok()
    })
    .await;
    let srv = start_with(allow_receiver(&rx)).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let app = install_app_for_test(
        &srv,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            &["subscriptions"],
        ]),
    )
    .await;
    app.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/in"), "events": ["app_uninstalled", "message_posted"] }),
    )
    .await
    .expect(201);
    app.post_json(
        &app.wpath(&format!("/conversations/{}/join", g.id)),
        &json!({}),
    )
    .await
    .expect(200);
    a.post(&g.id, "one").await;
    a.post(&g.id, "two").await;
    // The join notice and both messages were tried (and refused) first.
    rx.wait_deliveries(3).await;
    let list = a.wget("/integrations").await.expect(200).json();
    let inst = list["items"][0]["id"].as_str().unwrap().to_owned();
    a.wdelete(&format!("/integrations/{inst}"))
        .await
        .expect(204);
    down.store(false, Ordering::SeqCst);
    for _ in 0..200 {
        let subs = a.wget("/subscriptions").await.expect(200).json();
        if subs["items"].as_array().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(*answered.lock().unwrap(), vec!["app_uninstalled"]);
}

async fn install_app_for_test(srv: &TestServer, scopes: &[&str]) -> Client {
    give_password(srv, "alice", GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let c = a
        .wpost(
            "/integrations/clients",
            &json!({ "name": "Ticketer", "description": "files tickets",
                     "redirect_uris": [CB], "scopes": scopes }),
        )
        .await
        .expect(201)
        .json();
    let f = Flow {
        pkce: pkce(),
        state: server_http::auth::tokens::random_token(12),
    };
    let id = c["id"].as_str().unwrap().to_owned();
    let q = serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", id.as_str()),
        ("redirect_uri", CB),
        ("state", f.state.as_str()),
        ("code_challenge", f.pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("scope", &scopes.join(" ")),
    ])
    .unwrap();
    let mut b = Browser::new(srv);
    let p = b.get(&format!("/oauth/authorize?{q}")).await;
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    let page = b.follow(&p.location()).await;
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &page.csrf()), ("action", "allow")],
        )
        .await;
    let code = query_of(&p.location())["code"].clone();
    let r = form_post(
        srv,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &id),
            ("client_secret", c["client_secret"].as_str().unwrap()),
            ("code", &code),
            ("code_verifier", f.pkce.verifier.as_str()),
            ("redirect_uri", CB),
        ],
    )
    .await;
    r.expect(200);
    Client::new(&srv.base, r.json()["access_token"].as_str().unwrap()).await
}

#[tokio::test]
async fn removing_and_re_adding_a_link_does_not_announce_it_again() {
    use common::auto::{bot_client, make_bot};
    let rx = start_receiver(|_| common::auto::Answer::ok()).await;
    let srv = common::auth::start_with(allow_receiver(&rx)).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let room = b.create_channel("watched", "channel", &[]).await;
    let bot_id = make_bot(&a, "watcher").await;
    let bot = bot_client(
        &srv,
        &a,
        &bot_id,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            &["subscriptions"],
        ]),
    )
    .await;
    b.post_json(
        &b.wpath(&format!("/conversations/{}/members", room.id)),
        &json!({ "user_ids": [bot_id] }),
    )
    .await
    .expect(200);
    bot.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/in"), "events": ["link_shared"] }),
    )
    .await
    .expect(201);
    a.wput(
        &format!("/bots/{bot_id}/link-domains"),
        &json!({ "domains": ["docs.example.com"] }),
    )
    .await
    .expect(200);
    let m = b.post(&room.id, "plain words").await;
    let with = "see https://docs.example.com/doc/1 here";
    let edit = |t: &'static str| {
        let (b, room) = (b.clone(), room.id.clone());
        async move {
            b.edit_resp(&room, m.ts, &json!({ "text": t }))
                .await
                .expect(200);
        }
    };
    edit(with).await;
    wait_for(&rx, "link_shared", 1).await;
    for _ in 0..3 {
        edit("the link is gone").await;
        edit(with).await;
    }
    // A genuinely new link is the barrier: everything before it was handled.
    edit("see https://docs.example.com/doc/2 and https://docs.example.com/doc/1").await;
    wait_for(&rx, "link_shared", 2).await;
    let n = got(&rx).iter().filter(|(t, _)| t == "link_shared").count();
    assert_eq!(n, 2, "{:?}", got(&rx));
}
