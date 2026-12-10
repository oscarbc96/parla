//! Presence: derived from live sockets and the user's setting,
//! pushed only to subscribers, with a 30 s debounce before away; going away
//! after inactivity and `@here`.

use test_support as common;

use common::auth::*;
use common::convs_people::{SEC, T0, clock, frames, presence, quiet};
use common::db::jobs;
use common::http::{Client, Events, TestServer};
use common::waits::active;
use parla_server::store::sql;
use protocol::ErrorCode;
use serde_json::{Value, json};
use std::time::Duration;

async fn subscribe(e: &mut Events, users: &[&str]) {
    e.send_text(&json!({"type": "presence_subscribe", "users": users}).to_string())
        .await;
}

async fn set_presence(c: &Client, setting: &str) {
    c.put_json("/v1/me/presence", &json!({"setting": setting}))
        .await
        .expect(204);
}

#[tokio::test]
async fn subscribing_answers_with_a_snapshot_and_then_pushes_changes() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let _wb = b.live().await;
    let mut wa = a.live().await;
    subscribe(&mut wa, &[&b.user_id, &c.user_id]).await;
    let mut snap = presence(&quiet(&mut wa).await);
    snap.sort();
    let mut want = vec![(b.user_id.clone(), true), (c.user_id.clone(), false)];
    want.sort();
    assert_eq!(snap, want);

    let wc = c.live().await;
    assert_eq!(presence(&quiet(&mut wa).await), [(c.user_id.clone(), true)]);
    drop(wc);
    assert!(
        presence(&quiet(&mut wa).await).is_empty(),
        "away is reported only after the debounce"
    );
    srv.advance(&clk, 29);
    assert!(presence(&quiet(&mut wa).await).is_empty());
    srv.advance(&clk, 2);
    let got = frames(&mut wa, Duration::from_secs(2)).await;
    assert_eq!(presence(&got), [(c.user_id.clone(), false)]);
}

#[tokio::test]
async fn a_reconnect_inside_the_debounce_reports_nothing() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let mut wa = a.live().await;
    let wc = c.live().await;
    subscribe(&mut wa, &[&c.user_id]).await;
    let _ = quiet(&mut wa).await;
    drop(wc);
    let _ = quiet(&mut wa).await;
    srv.advance(&clk, 10);
    let wc2 = c.live().await;
    srv.advance(&clk, 60);
    assert!(presence(&quiet(&mut wa).await).is_empty());
    // Two sockets: closing one keeps the user active.
    let wc3 = c.live().await;
    drop(wc2);
    srv.advance(&clk, 60);
    assert!(presence(&quiet(&mut wa).await).is_empty());
    drop(wc3);
    let _ = quiet(&mut wa).await;
    srv.advance(&clk, 31);
    assert_eq!(
        presence(&frames(&mut wa, Duration::from_secs(2)).await),
        [(c.user_id.clone(), false)]
    );
}

#[tokio::test]
async fn the_away_setting_overrides_live_sockets() {
    let srv = TestServer::start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let mut wa = a.live().await;
    let _wc = c.live().await;
    subscribe(&mut wa, &[&c.user_id]).await;
    assert_eq!(presence(&quiet(&mut wa).await), [(c.user_id.clone(), true)]);
    set_presence(&c, "away").await;
    assert_eq!(
        presence(&quiet(&mut wa).await),
        [(c.user_id.clone(), false)]
    );
    set_presence(&c, "away").await;
    assert!(
        presence(&quiet(&mut wa).await).is_empty(),
        "no change, no frame"
    );
    set_presence(&c, "auto").await;
    assert_eq!(presence(&quiet(&mut wa).await), [(c.user_id.clone(), true)]);
    c.put_json("/v1/me/presence", &json!({"setting": "busy"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn only_subscribers_hear_and_a_new_subscription_replaces_the_old_one() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    subscribe(&mut wa, &[&c.user_id]).await;
    let _ = quiet(&mut wa).await;
    let _ = quiet(&mut wb).await;
    let wc = c.live().await;
    assert_eq!(presence(&quiet(&mut wa).await).len(), 1);
    assert!(presence(&quiet(&mut wb).await).is_empty(), "not subscribed");
    drop(wc);
    subscribe(&mut wa, &[&b.user_id]).await;
    let snap = presence(&quiet(&mut wa).await);
    assert_eq!(snap, [(b.user_id.clone(), true)]);
    let _wc = c.live().await;
    assert!(
        presence(&quiet(&mut wa).await).is_empty(),
        "carol is no longer in the set"
    );
}

#[tokio::test]
async fn more_than_500_users_are_refused_and_the_set_stays() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let mut wa = a.live().await;
    subscribe(&mut wa, &[&b.user_id]).await;
    let _ = quiet(&mut wa).await;
    let many: Vec<String> = (0..501).map(|i| format!("u_{i}")).collect();
    let refs: Vec<&str> = many.iter().map(String::as_str).collect();
    subscribe(&mut wa, &refs).await;
    assert!(presence(&quiet(&mut wa).await).is_empty());
    let _wb = b.live().await;
    assert_eq!(presence(&quiet(&mut wa).await), [(b.user_id.clone(), true)]);
}

#[tokio::test]
async fn people_outside_the_workspace_are_not_revealed() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let mut wa = a.live().await;
    subscribe(&mut wa, &["u_stranger"]).await;
    assert!(presence(&quiet(&mut wa).await).is_empty());
}

#[tokio::test]
async fn deactivated_people_leave_presence() {
    let srv = TestServer::start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let mut wa = a.live().await;
    let _wc = c.live().await;
    subscribe(&mut wa, &[&c.user_id]).await;
    let _ = quiet(&mut wa).await;
    a.patch_json(
        &a.wpath(&format!("/admin/members/{}", c.user_id)),
        &json!({"deactivated": true}),
    )
    .await
    .expect(200);
    assert_eq!(
        presence(&quiet(&mut wa).await),
        [(c.user_id.clone(), false)]
    );
}

const MIN: u64 = 60;

fn bcast(scope: &str) -> Value {
    json!({"type": "broadcast", "scope": scope})
}

async fn mentions_in(c: &Client, conv: &str) -> u32 {
    c.conversation_by_id(conv).await.mentions
}

#[tokio::test]
async fn a_person_goes_away_ten_minutes_after_their_last_active_frame() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    subscribe(&mut wa, &[&b.user_id]).await;
    assert_eq!(presence(&quiet(&mut wa).await), [(b.user_id.clone(), true)]);
    active(&mut wb).await;
    srv.advance(&clk, 10 * MIN - 1);
    assert!(presence(&quiet(&mut wa).await).is_empty());
    srv.advance(&clk, 2);
    let got = frames(&mut wa, Duration::from_secs(2)).await;
    assert_eq!(presence(&got), [(b.user_id.clone(), false)]);
    // The next `active` frame brings them back at once.
    active(&mut wb).await;
    let got = frames(&mut wa, Duration::from_secs(2)).await;
    assert_eq!(presence(&got), [(b.user_id.clone(), true)]);
}

#[tokio::test]
async fn a_socket_that_never_reports_activity_goes_away_too() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (mut wa, _wb) = (a.live().await, b.live().await);
    subscribe(&mut wa, &[&b.user_id]).await;
    let _ = quiet(&mut wa).await;
    srv.advance(&clk, 10 * MIN + 1);
    let got = frames(&mut wa, Duration::from_secs(2)).await;
    assert_eq!(presence(&got), [(b.user_id.clone(), false)]);
}

#[tokio::test]
async fn each_active_frame_moves_the_one_job_of_the_person() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let mut wb = b.live().await;
    let _wb2 = b.live().await;
    let mut wa = a.live().await;
    assert_eq!(
        jobs(&srv, "idle_away"),
        2,
        "one job per person (bob, alice), not per socket"
    );
    subscribe(&mut wa, &[&b.user_id]).await;
    let _ = quiet(&mut wa).await;
    active(&mut wb).await;
    srv.advance(&clk, 9 * MIN);
    active(&mut wb).await;
    assert_eq!(jobs(&srv, "idle_away"), 2);
    assert_eq!(
        sql(&*srv.storage())
            .job_due_of(&format!("idle_away:{}", b.user_id))
            .unwrap(),
        Some(T0 + (9 * MIN + 10 * MIN) * SEC),
        "moved by the second frame"
    );
    // Ten minutes after the first frame, but not after the second.
    srv.advance(&clk, 70);
    assert!(presence(&quiet(&mut wa).await).is_empty());
    srv.advance(&clk, 8 * MIN + 51);
    let got = frames(&mut wa, Duration::from_secs(2)).await;
    assert_eq!(presence(&got), [(b.user_id.clone(), false)]);
}

#[tokio::test]
async fn activity_from_any_device_of_the_person_keeps_them_active() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let signed = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let desk = signed.client(&srv).await;
    let (mut wa, mut wb, mut wd) = (a.live().await, b.live().await, desk.live().await);
    subscribe(&mut wa, &[&b.user_id]).await;
    let _ = quiet(&mut wa).await;
    active(&mut wb).await;
    srv.advance(&clk, 8 * MIN);
    active(&mut wd).await;
    srv.advance(&clk, 3 * MIN);
    assert!(
        presence(&quiet(&mut wa).await).is_empty(),
        "the desktop reported"
    );
    srv.advance(&clk, 8 * MIN + 1);
    let got = frames(&mut wa, Duration::from_secs(2)).await;
    assert_eq!(presence(&got), [(b.user_id.clone(), false)]);
}

#[tokio::test]
async fn here_notifies_only_people_who_are_active() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let (_wa, mut wb, mut wc) = (a.live().await, b.live().await, c.live().await);
    active(&mut wb).await;
    active(&mut wc).await;
    srv.advance(&clk, 5 * MIN);
    active(&mut wb).await;
    srv.advance(&clk, 5 * MIN + 1);
    // Carol has been silent for ten minutes, bob for five.
    tokio::time::sleep(Duration::from_millis(300)).await;
    a.post_inlines(
        &g.id,
        json!([bcast("here"), json!({"type":"text","text":" hi"})]),
    )
    .await;
    assert_eq!(mentions_in(&b, &g.id).await, 1, "bob is active");
    assert_eq!(mentions_in(&c, &g.id).await, 0, "carol is idle");
    // Setting away by hand also leaves bob out.
    b.put_json("/v1/me/presence", &json!({"setting": "away"}))
        .await
        .expect(204);
    a.post_inlines(&g.id, json!([bcast("here")])).await;
    assert_eq!(mentions_in(&b, &g.id).await, 1, "bob is away by hand");
    // Carol comes back and is counted again.
    active(&mut wc).await;
    a.post_inlines(&g.id, json!([bcast("here")])).await;
    assert_eq!(mentions_in(&c, &g.id).await, 1);
}

#[tokio::test]
async fn channel_still_reaches_an_idle_person() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let g = a.conversation("general").await;
    let mut wc = c.live().await;
    active(&mut wc).await;
    srv.advance(&clk, 11 * MIN);
    tokio::time::sleep(Duration::from_millis(300)).await;
    a.post_inlines(&g.id, json!([bcast("channel")])).await;
    assert_eq!(mentions_in(&c, &g.id).await, 1);
}

#[allow(clippy::module_inception)]
mod presence {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::Duration;

    use parla_server::realtime::{SocketObserver, WsKey};
    use parla_server::services::people::PresenceObserver;
    use parla_server_ext::{BoxFuture, PresenceSink, PresenceSource};
    use test_support as common;

    /// Records the transitions; on the first connect it starts a thread that
    /// closes the socket again and waits (briefly) for that to finish, as a
    /// fast disconnect would while the connect is still being reported.
    #[derive(Default)]
    struct Source {
        seen: Mutex<Vec<bool>>,
        observer: OnceLock<Arc<PresenceObserver>>,
        key: OnceLock<WsKey>,
        closer: Mutex<Option<std::thread::JoinHandle<()>>>,
    }

    impl PresenceSource for Source {
        fn attach(&self, _sink: Arc<dyn PresenceSink>) {}
        fn local_transition(&self, _org: &str, user: &str, connected: bool, _away: bool) {
            if connected && self.closer.lock().unwrap().is_none() {
                let (obs, key, user) = (
                    self.observer.get().unwrap().clone(),
                    self.key.get().unwrap().clone(),
                    user.to_owned(),
                );
                let (tx, rx) = mpsc::channel();
                *self.closer.lock().unwrap() = Some(std::thread::spawn(move || {
                    obs.disconnected(&key, &user);
                    let _ = tx.send(());
                }));
                // With the transition reported under the same lock as the
                // count, the disconnect waits for this call; without it, it
                // finishes first and its report lands before ours.
                let _ = rx.recv_timeout(Duration::from_millis(150));
            }
            self.seen.lock().unwrap().push(connected);
        }
        fn away_changed(&self, _org: &str, _user: &str, _away: bool) {}
        fn user_removed(&self, _org: &str, _user: &str) {}
        fn is_active(&self, _org: &str, _user: &str) -> bool {
            false
        }
        fn run(self: Arc<Self>) -> BoxFuture<'static, ()> {
            Box::pin(std::future::pending())
        }
    }

    #[test]
    fn a_fast_connect_then_disconnect_ends_inactive() {
        let f = common::fx();
        let src = Arc::new(Source::default());
        let obs = PresenceObserver::new(src.clone());
        let key = WsKey {
            org: "o".into(),
            ws: f.ws.clone(),
        };
        src.observer.set(obs.clone()).ok();
        src.key.set(key.clone()).ok();
        obs.connected(&key, &f.alice, &*f.s);
        let closer = src.closer.lock().unwrap().take();
        closer.expect("a disconnect ran").join().unwrap();
        assert_eq!(
            *src.seen.lock().unwrap(),
            vec![true, false],
            "transitions arrive in the order the sockets came and went"
        );
    }
}

#[tokio::test]
async fn presence_calls_are_limited_per_user_before_anything_else_is_computed() {
    let srv = start().await;
    let b = srv.client("bob").await;
    let mut limited = 0;
    for i in 0..40 {
        let r = b
            .wput(
                &format!("/documents/doc_missing{i}/presence"),
                &json!({ "state": "viewing" }),
            )
            .await;
        if r.status == 429 {
            limited += 1;
        }
    }
    assert!(
        limited > 0,
        "40 presence calls in a burst were never limited"
    );
}
