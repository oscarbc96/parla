//! An open event socket is checked again now and then, so it ends even when
//! the notice that closes it at once never arrives (another process took the
//! revocation, or it raced the handshake). The tests that drop the notice
//! write to the store directly: nothing tells the fan-out.

use test_support as common;

use common::accounts::new_ws;
use common::adm::{pat_client, uid};
use common::auth::*;
use common::convs_people::clock;
use common::http::{Client, Events, Got, TestServer};
use parla_server_ext::{
    AuthDescription, AuthError, BoxFuture, MediaJoinRequest, MediaRights, Principal, TokenValidator,
};
use protocol::{DurableEvent, Event, ServerFrame};
use serde_json::json;
use server_http::config::Config;
use server_http::media::RelayConfig;
use server_http::store::sql;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

use crate::integrations::install;

/// The interval of the tests that wait for a check.
const EVERY: Duration = Duration::from_millis(300);
/// Longer than several intervals: a check has run for sure.
const SEVERAL: Duration = Duration::from_millis(1500);
const WAIT: Duration = Duration::from_secs(10);

async fn quick() -> TestServer {
    let srv = start_with(|c| c.events_recheck = EVERY).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    give_password(&srv, "bob", GOOD_PASSWORD);
    srv
}

/// How the socket ended within `within`; `None` when it is still open.
async fn ended(ws: &mut Events, within: Duration) -> Option<Option<u16>> {
    let until = Instant::now() + within;
    loop {
        match ws
            .next(until.saturating_duration_since(Instant::now()))
            .await
        {
            Got::Close(c) => return Some(c),
            Got::Eof => return Some(None),
            Got::Timeout => return None,
            Got::Frame(_) | Got::Ping => {}
        }
    }
}

// ------------------------------------------------------- the notice is lost

#[tokio::test]
async fn a_revoked_session_loses_its_socket_when_the_notice_is_lost() {
    let srv = quick().await;
    let one = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let two = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut w1 = one.client(&srv).await.live().await;
    let mut w2 = two.client(&srv).await.live().await;
    sql(&*srv.storage()).revoke_device(&two.device_id).unwrap();
    assert_eq!(ended(&mut w2, WAIT).await, Some(Some(4003)));
    // The other session of the same person stays.
    assert_eq!(ended(&mut w1, SEVERAL).await, None);
}

#[tokio::test]
async fn signing_out_every_device_ends_the_sockets_when_the_notice_is_lost() {
    let srv = quick().await;
    let one = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let two = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut w1 = one.client(&srv).await.live().await;
    let mut w2 = two.client(&srv).await.live().await;
    sql(&*srv.storage())
        .revoke_devices_of(&one.user_id, None)
        .unwrap();
    assert_eq!(ended(&mut w1, WAIT).await, Some(Some(4003)));
    assert_eq!(ended(&mut w2, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_deactivated_person_loses_the_socket_when_the_notice_is_lost() {
    let srv = quick().await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let c = bob.client(&srv).await;
    let mut session = c.live().await;
    // A development token is not in the store: the account is what ends it.
    let mut dev = srv.client("bob").await.live().await;
    sql(&*srv.storage())
        .set_deactivated(&c.ws, &uid(&srv, "alice"), &bob.user_id, true)
        .unwrap();
    assert_eq!(ended(&mut session, WAIT).await, Some(Some(4003)));
    assert_eq!(ended(&mut dev, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_deactivated_person_loses_a_personal_token_socket_when_the_notice_is_lost() {
    let srv = quick().await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let (pat, _) = pat_client(
        &srv,
        &bob.client(&srv).await,
        &common::sc::of(&[common::sc::READS]),
    )
    .await;
    let mut ws = pat.live().await;
    sql(&*srv.storage())
        .set_deactivated(&bob.ws, &uid(&srv, "alice"), &bob.user_id, true)
        .unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_removed_person_loses_a_personal_token_socket_when_the_notice_is_lost() {
    let srv = quick().await;
    let alice = srv.client("alice").await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let (pat, _) = pat_client(
        &srv,
        &bob.client(&srv).await,
        &common::sc::of(&[common::sc::READS]),
    )
    .await;
    let mut ws = pat.live().await;
    // Still a member of another workspace, so the token itself still stands:
    // the check of the socket is what notices the membership ended.
    let labs = new_ws(&alice, "Labs").await;
    srv.storage()
        .add_workspace_member(&labs.ws, &bob.user_id, "member")
        .unwrap();
    sql(&*srv.storage())
        .remove_from_workspace(&pat.ws, &uid(&srv, "alice"), &bob.user_id)
        .unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

/// An installed app's token, as its bot user holds it.
async fn app_token(srv: &TestServer) -> Client {
    let (_, _, app) = install(
        srv,
        &common::sc::of(&[common::sc::READS]),
        common::sc::READ_SCOPE,
    )
    .await;
    app
}

#[tokio::test]
async fn a_deactivated_person_loses_an_app_token_socket_when_the_notice_is_lost() {
    let srv = quick().await;
    let app = app_token(&srv).await;
    let mut ws = app.live().await;
    sql(&*srv.storage())
        .set_deactivated(&app.ws, &uid(&srv, "alice"), &app.user_id, true)
        .unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_removed_person_loses_an_app_token_socket_when_the_notice_is_lost() {
    let srv = quick().await;
    let alice = srv.client("alice").await;
    let app = app_token(&srv).await;
    let mut ws = app.live().await;
    // The app is in another workspace too: its token still stands, and only
    // the check of the socket notices the membership ended.
    let labs = new_ws(&alice, "Labs").await;
    srv.storage()
        .add_workspace_member(&labs.ws, &app.user_id, "member")
        .unwrap();
    sql(&*srv.storage())
        .remove_from_workspace(&app.ws, &uid(&srv, "alice"), &app.user_id)
        .unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_revoked_personal_token_loses_its_socket_when_the_notice_is_lost() {
    let srv = quick().await;
    let owner = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let (bot, made) = pat_client(
        &srv,
        &owner.client(&srv).await,
        &common::sc::of(&[common::sc::READS]),
    )
    .await;
    let mut ws = bot.live().await;
    sql(&*srv.storage())
        .revoke_pat(&owner.user_id, made["id"].as_str().unwrap(), None)
        .unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_person_removed_from_the_workspace_loses_the_socket_when_the_notice_is_lost() {
    let srv = quick().await;
    let bob = srv.client("bob").await;
    let mut ws = bob.live().await;
    sql(&*srv.storage())
        .remove_from_workspace(&bob.ws, &uid(&srv, "alice"), &uid(&srv, "bob"))
        .unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_second_factor_newly_required_ends_the_socket_when_the_notice_is_lost() {
    let srv = quick().await;
    let s = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let mut ws = s.client(&srv).await.live().await;
    assert_eq!(ended(&mut ws, SEVERAL).await, None);
    sql(&*srv.storage())
        .write(|t| {
            t.conn.execute(
                "UPDATE org SET settings_json = '{\"require_two_factor\":true}'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_socket_that_is_never_idle_is_checked_too() {
    let srv = quick().await;
    let two = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut ws = two.client(&srv).await.live().await;
    sql(&*srv.storage()).revoke_device(&two.device_id).unwrap();
    // The client writes and is answered more often than the interval, and less
    // often than the limit on its frames.
    let until = Instant::now() + WAIT;
    let mut code = None;
    while Instant::now() < until {
        match ws.next(Duration::from_millis(20)).await {
            Got::Close(c) => {
                code = c;
                break;
            }
            Got::Eof => break,
            _ => {
                use futures_util::SinkExt;
                // The server may close between the read and this write.
                let ping = r#"{"type":"ping"}"#.into();
                let _ =
                    ws.s.send(tokio_tungstenite::tungstenite::Message::Text(ping))
                        .await;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
    assert_eq!(code, Some(4003));
}

#[tokio::test]
async fn the_check_that_ends_a_socket_ends_the_call_media_of_its_device() {
    let srv = start_with(|c| {
        c.events_recheck = EVERY;
        c.relay = Some(RelayConfig::default());
    })
    .await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut ws = s.client(&srv).await.live().await;
    let relay = srv.state.features.relay().expect("the relay is on");
    let org = srv.state.resolver.resolve(None, "/").expect("org").org_id;
    let media = |device: &str| {
        let (ticket, _) = relay
            .issue(&MediaJoinRequest {
                org: &org,
                room: "call_1",
                user: &s.user_id,
                device,
                base: &srv.base,
                rights: MediaRights {
                    publish: true,
                    screen: true,
                    audience: false,
                },
            })
            .expect("a ticket");
        let ticket = relay.redeem(&ticket).expect("a good ticket");
        relay.open_session(&ticket).expect("a media session")
    };
    let (mine, other) = (media(&s.device_id), media("dev_other"));
    sql(&*srv.storage()).revoke_device(&s.device_id).unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
    assert_eq!(*mine.close.borrow(), Some(4003));
    assert_eq!(*other.close.borrow(), None);
}

// ------------------------------------------------------- nothing else closes

#[tokio::test]
async fn a_refreshed_session_keeps_the_socket_it_opened_with_the_old_token() {
    let srv = quick().await;
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut ws = s.client(&srv).await.live().await;
    let next = Signed::from(&refresh(&srv, &s.refresh).await);
    assert_eq!(next.device_id, s.device_id);
    assert_eq!(
        ended(&mut ws, SEVERAL).await,
        None,
        "signed out by a refresh"
    );
    // The session behind it still counts.
    sql(&*srv.storage()).revoke_device(&s.device_id).unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_check_is_not_a_use_of_the_session() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |c| c.events_recheck = EVERY).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut ws = s.client(&srv).await.live().await;
    let seen = || {
        sql(&*srv.storage())
            .get_device(&s.device_id)
            .unwrap()
            .unwrap()
            .last_seen
    };
    let before = seen();
    // Past the grain at which a request records the use of its session.
    srv.advance(&clk, 1200);
    assert_eq!(ended(&mut ws, SEVERAL).await, None);
    assert_eq!(seen(), before);
}

#[test]
fn a_lost_notice_is_made_up_for_within_a_minute_by_default() {
    let every = Config::new("http://x", ".").events_recheck;
    assert!(every >= Duration::from_secs(30), "{every:?}");
    assert!(every <= Duration::from_secs(55), "{every:?}");
}

// ------------------------------------------------- the validator is asked

/// What the validator answers for the one token it knows.
#[derive(Clone, Copy, PartialEq)]
enum Say {
    Yes,
    No(AuthError),
    /// Refuses once, then answers yes again (a storage hiccup).
    Hiccup,
    /// Gives no answer until it is told another.
    Hang,
}

struct Gate {
    who: Mutex<Option<Principal>>,
    say: Mutex<Say>,
    told: tokio::sync::Notify,
    asked: AtomicUsize,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            who: Mutex::new(None),
            say: Mutex::new(Say::Yes),
            told: tokio::sync::Notify::new(),
            asked: AtomicUsize::new(0),
        })
    }

    fn say(&self, s: Say) {
        *self.say.lock().unwrap() = s;
        self.told.notify_waiters();
    }
}

impl TokenValidator for Gate {
    fn validate<'a>(
        &'a self,
        _org: &'a str,
        bearer: &'a str,
    ) -> BoxFuture<'a, Result<Principal, AuthError>> {
        Box::pin(async move {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if bearer != "open-sesame" {
                return Err(AuthError::Invalid);
            }
            loop {
                let told = self.told.notified();
                if *self.say.lock().unwrap() != Say::Hang {
                    break;
                }
                told.await;
            }
            let mut say = self.say.lock().unwrap();
            match *say {
                Say::Hang => Err(AuthError::Invalid),
                Say::Yes => self.who.lock().unwrap().clone().ok_or(AuthError::Invalid),
                Say::No(e) => Err(e),
                Say::Hiccup => {
                    *say = Say::Yes;
                    Err(AuthError::Invalid)
                }
            }
        })
    }
    fn describe(&self) -> AuthDescription {
        AuthDescription {
            methods: vec!["gate".into()],
            dev_tokens: false,
        }
    }
}

/// Sockets due together are answered together: each still gets its own answer.
#[tokio::test]
async fn one_revoked_session_among_many_ends_alone() {
    let srv = quick().await;
    let mut kept = vec![];
    let mut gone = vec![];
    for i in 0..12 {
        let who = if i % 2 == 0 { "alice" } else { "bob" };
        let s = sign_in(&srv, who, GOOD_PASSWORD).await;
        let ws = s.client(&srv).await.live().await;
        if i % 5 == 0 {
            sql(&*srv.storage()).revoke_device(&s.device_id).unwrap();
            gone.push(ws);
        } else {
            kept.push(ws);
        }
    }
    for ws in &mut gone {
        assert_eq!(ended(ws, WAIT).await, Some(Some(4003)));
    }
    for ws in &mut kept {
        assert_eq!(ended(ws, EVERY * 2).await, None);
    }
}

/// Without the organisation's row the shared read fails, and a socket's own
/// check does not: nobody is kept or signed out because of the others.
#[tokio::test]
async fn when_the_shared_read_fails_every_socket_is_still_checked() {
    let srv = quick().await;
    let one = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let two = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let mut w1 = one.client(&srv).await.live().await;
    let mut w2 = two.client(&srv).await.live().await;
    let storage = srv.storage();
    sql(&*storage)
        .write(|t| {
            t.conn.execute("DELETE FROM org", [])?;
            Ok(())
        })
        .unwrap();
    assert!(sql(&*storage).sessions_open(&[]).is_err());
    sql(&*storage).revoke_device(&two.device_id).unwrap();
    assert_eq!(ended(&mut w2, WAIT).await, Some(Some(4003)));
    assert_eq!(ended(&mut w1, SEVERAL).await, None);
}

/// The store's own answer is only for tokens the server's validator looks at.
#[tokio::test]
async fn a_custom_validator_is_asked_even_for_a_session_the_store_calls_open() {
    struct Refusing(Mutex<Option<Principal>>);
    impl TokenValidator for Refusing {
        fn validate<'a>(
            &'a self,
            _: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, Result<Principal, AuthError>> {
            let p = self.0.lock().unwrap().clone();
            Box::pin(async move { p.ok_or(AuthError::Revoked) })
        }
        fn describe(&self) -> AuthDescription {
            AuthDescription::default()
        }
    }
    let v = Arc::new(Refusing(Mutex::new(None)));
    let g = v.clone();
    let srv = TestServer::start_built(|c| c.events_recheck = EVERY, |b| b.token_validator(g)).await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let s = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    *v.0.lock().unwrap() = Some(Principal {
        user_id: uid(&srv, "bob"),
        device_id: s.device_id.clone(),
        scope: "chat".into(),
        expires_us: None,
    });
    let mut ws = s.client(&srv).await.live().await;
    *v.0.lock().unwrap() = None;
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

async fn gated(gate: &Arc<Gate>) -> (TestServer, Client) {
    let g = gate.clone();
    let srv = TestServer::start_built(|c| c.events_recheck = EVERY, |b| b.token_validator(g)).await;
    *gate.who.lock().unwrap() = Some(Principal {
        user_id: uid(&srv, "bob"),
        device_id: "dev_gate".into(),
        scope: "chat".into(),
        expires_us: None,
    });
    let c = Client::new(&srv.base, "open-sesame").await;
    (srv, c)
}

#[tokio::test]
async fn a_validator_that_revokes_a_token_ends_the_open_socket() {
    let gate = Gate::new();
    let (_srv, c) = gated(&gate).await;
    let mut ws = c.live().await;
    let asked = gate.asked.load(Ordering::SeqCst);
    assert_eq!(ended(&mut ws, SEVERAL).await, None);
    assert!(
        gate.asked.load(Ordering::SeqCst) > asked,
        "the validator was never asked again"
    );
    gate.say(Say::No(AuthError::Revoked));
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_validator_that_forgets_a_token_ends_the_open_socket() {
    let gate = Gate::new();
    let (_srv, c) = gated(&gate).await;
    let mut ws = c.live().await;
    gate.say(Say::No(AuthError::Invalid));
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_validator_that_calls_a_token_expired_asks_for_a_new_one() {
    let gate = Gate::new();
    let (_srv, c) = gated(&gate).await;
    let mut ws = c.live().await;
    gate.say(Say::No(AuthError::Expired));
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4001)));
}

#[tokio::test]
async fn one_refusal_that_does_not_repeat_leaves_the_socket_open() {
    let gate = Gate::new();
    let (_srv, c) = gated(&gate).await;
    let mut ws = c.live().await;
    gate.say(Say::Hiccup);
    assert_eq!(ended(&mut ws, SEVERAL).await, None);
    assert!(
        *gate.say.lock().unwrap() == Say::Yes,
        "the validator was never asked again"
    );
}

#[tokio::test]
async fn a_token_that_now_stands_for_someone_else_ends_the_open_socket() {
    let gate = Gate::new();
    let (srv, c) = gated(&gate).await;
    let mut ws = c.live().await;
    gate.who.lock().unwrap().as_mut().unwrap().user_id = uid(&srv, "carol");
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

// --------------------------------------------------- the server cannot answer

/// The most checks of one organisation that ask on their own at once.
const AT_ONCE: usize = 32;

#[tokio::test]
async fn a_validator_that_hangs_is_asked_a_fixed_number_of_times_and_then_again() {
    const SOCKETS: usize = 60;
    let gate = Gate::new();
    let (srv, c) = gated(&gate).await;
    let mut open = vec![];
    for _ in 0..SOCKETS {
        open.push(c.live().await);
    }
    gate.say(Say::Hang);
    // The checks that were being answered are done by now.
    tokio::time::sleep(EVERY / 6).await;
    let before = gate.asked.load(Ordering::SeqCst);
    // Longer than the limit of one check, so that each is tried again.
    tokio::time::sleep(Duration::from_secs(12)).await;
    let started = gate.asked.load(Ordering::SeqCst) - before;
    assert!(started > 0, "nobody asked");
    assert!(started <= AT_ONCE, "{started} calls wait for an answer");
    // No answer signs nobody out.
    assert_eq!(srv.state.fanout.socket_count(), SOCKETS);
    // It answers again: every socket is checked.
    gate.say(Say::No(AuthError::Revoked));
    for ws in &mut open {
        assert_eq!(ended(ws, WAIT).await, Some(Some(4003)));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_store_that_hangs_signs_nobody_out_and_the_checks_recover() {
    let srv = quick().await;
    let kept = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let gone = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let mut w1 = kept.client(&srv).await.live().await;
    let mut w2 = gone.client(&srv).await.live().await;
    // More reads than the store does at once, each until told otherwise.
    let hang = Arc::new(AtomicBool::new(true));
    let busy: Vec<_> = (0..64)
        .map(|_| {
            let (storage, hang) = (srv.storage(), hang.clone());
            std::thread::spawn(move || {
                sql(&*storage)
                    .read(|_| {
                        while hang.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Ok(())
                    })
                    .unwrap();
            })
        })
        .collect();
    assert_eq!(ended(&mut w1, Duration::from_secs(8)).await, None);
    assert_eq!(srv.state.fanout.socket_count(), 2);
    hang.store(false, Ordering::SeqCst);
    for t in busy {
        t.join().unwrap();
    }
    sql(&*srv.storage()).revoke_device(&gone.device_id).unwrap();
    assert_eq!(ended(&mut w2, WAIT).await, Some(Some(4003)));
    assert_eq!(ended(&mut w1, SEVERAL).await, None);
}

pub(crate) async fn rename(srv: &TestServer, from: &str, to: &str) {
    let (storage, change) = (srv.storage(), format!("ALTER TABLE {from} RENAME TO {to}"));
    tokio::task::spawn_blocking(move || {
        sql(&*storage)
            .write(|t| {
                t.conn.execute(&change, [])?;
                Ok(())
            })
            .unwrap();
    })
    .await
    .unwrap();
}

/// The store knows the token and cannot say whose it is: that is no answer,
/// although the validator says "invalid" each time.
#[tokio::test]
async fn a_store_that_fails_signs_out_no_session() {
    let srv = quick().await;
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut ws = s.client(&srv).await.live().await;
    rename(&srv, "users", "users_away").await;
    assert_eq!(ended(&mut ws, SEVERAL).await, None, "signed out");
    rename(&srv, "users_away", "users").await;
    assert_eq!(ended(&mut ws, SEVERAL).await, None, "signed out");
    sql(&*srv.storage()).revoke_device(&s.device_id).unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

#[tokio::test]
async fn a_store_that_fails_signs_out_no_personal_token() {
    let srv = quick().await;
    let owner = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let (bot, made) = pat_client(
        &srv,
        &owner.client(&srv).await,
        &common::sc::of(&[common::sc::READS]),
    )
    .await;
    let mut ws = bot.live().await;
    rename(&srv, "pats", "pats_away").await;
    assert_eq!(ended(&mut ws, SEVERAL).await, None, "signed out");
    rename(&srv, "pats_away", "pats").await;
    sql(&*srv.storage())
        .revoke_pat(&owner.user_id, made["id"].as_str().unwrap(), None)
        .unwrap();
    assert_eq!(ended(&mut ws, WAIT).await, Some(Some(4003)));
}

// ------------------------------------------------------------ a slow reader

/// Longer than the limit of one check.
const PAUSE: Duration = Duration::from_secs(6);
/// The frames of a backlog, and the size of each: far more than the buffers
/// of a connection hold.
const BACKLOG: usize = 24;
const LARGE: usize = 1_500_000;

async fn quick_large() -> TestServer {
    let srv = start_with(|c| {
        c.events_recheck = EVERY;
        c.limits.message_bytes = 2_000_000;
    })
    .await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    srv
}

/// Posts the backlog as someone else, in a conversation alice hears.
async fn backlog(srv: &TestServer) -> Vec<u64> {
    let bob = srv.client("bob").await;
    let g = bob.conversation("general").await;
    let text = "y".repeat(LARGE);
    let mut ts = vec![];
    for _ in 0..BACKLOG {
        ts.push(bob.post(&g.id, &text).await.ts);
    }
    ts
}

/// How long the server keeps the only socket, while its reader takes one
/// frame per [`PAUSE`].
async fn let_go(srv: &TestServer, ws: &mut Events, rounds: usize) -> Option<Duration> {
    let from = Instant::now();
    for _ in 0..rounds {
        let next = Instant::now() + PAUSE;
        while Instant::now() < next {
            if srv.state.fanout.socket_count() == 0 {
                return Some(from.elapsed());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let _ = ws.next(Duration::from_millis(500)).await;
    }
    None
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_session_that_reads_in_bursts_loses_its_socket() {
    let srv = quick_large().await;
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut ws = s.client(&srv).await.live().await;
    backlog(&srv).await;
    assert_eq!(srv.state.fanout.socket_count(), 1);
    sql(&*srv.storage()).revoke_device(&s.device_id).unwrap();
    let gone = let_go(&srv, &mut ws, 4).await;
    assert!(
        gone.is_some_and(|g| g < PAUSE),
        "the server kept the socket: {gone:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_session_that_stops_reading_a_replay_loses_its_socket() {
    let srv = quick_large().await;
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let c = s.client(&srv).await;
    let head = c.bootstrap().await.seq;
    backlog(&srv).await;
    let mut ws = c.events(Some(head), None).await;
    ws.hello().await;
    // The replay fills the connection.
    tokio::time::sleep(EVERY).await;
    assert_eq!(srv.state.fanout.socket_count(), 1);
    sql(&*srv.storage()).revoke_device(&s.device_id).unwrap();
    let gone = let_go(&srv, &mut ws, 1).await;
    assert!(gone.is_some(), "the server kept the socket");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_valid_session_that_reads_in_bursts_keeps_its_socket_and_loses_nothing() {
    let srv = quick_large().await;
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut ws = s.client(&srv).await.live().await;
    let sent = backlog(&srv).await;
    let mut got = vec![];
    while got.len() < BACKLOG {
        if got.len() < 2 {
            tokio::time::sleep(PAUSE).await;
        }
        match ws.next(WAIT).await {
            Got::Frame(f) => got.extend(posted(&f)),
            Got::Ping => {}
            other => panic!("the socket ended after {} frames: {other:?}", got.len()),
        }
    }
    assert_eq!(got, sent);
}

/// The timestamp of a posted message.
fn posted(f: &ServerFrame) -> Option<u64> {
    match f {
        ServerFrame::Event(DurableEvent {
            event: Event::MessagePosted { message },
            ..
        }) => Some(message.ts),
        _ => None,
    }
}

// ------------------------------------------------------- the notice arrives

#[tokio::test]
async fn a_revocation_closes_the_open_sockets_within_a_second() {
    // The default interval: only the notice can be this quick.
    let srv = start().await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    let alice = srv.client("alice").await;
    let second = Duration::from_secs(1);

    let (one, two) = (
        sign_in(&srv, "bob", GOOD_PASSWORD).await,
        sign_in(&srv, "bob", GOOD_PASSWORD).await,
    );
    let mut w1 = one.client(&srv).await.live().await;
    let mut w2 = two.client(&srv).await.live().await;
    one.raw(&srv)
        .delete(&format!("/v1/me/sessions/{}", two.device_id))
        .await
        .expect(204);
    assert_eq!(ended(&mut w2, second).await, Some(Some(4003)));

    one.raw(&srv).delete("/v1/me/sessions").await.expect(204);
    assert_eq!(ended(&mut w1, second).await, Some(Some(4003)));

    let mut w3 = sign_in(&srv, "bob", GOOD_PASSWORD)
        .await
        .client(&srv)
        .await
        .live()
        .await;
    alice
        .patch_member(&uid(&srv, "bob"), &json!({ "deactivated": true }))
        .await
        .expect(200);
    assert_eq!(ended(&mut w3, second).await, Some(Some(4003)));
}
