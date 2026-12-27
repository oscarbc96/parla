//! An open event socket is checked again now and then, so it ends even when
//! the notice that closes it at once never arrives (another process took the
//! revocation, or it raced the handshake). The tests that drop the notice
//! write to the store directly: nothing tells the fan-out.

use test_support as common;

use common::adm::{pat_client, uid};
use common::auth::*;
use common::convs_people::clock;
use common::http::{Client, Events, Got, TestServer};
use parla_server_ext::{
    AuthDescription, AuthError, BoxFuture, MediaJoinRequest, MediaRights, Principal, TokenValidator,
};
use serde_json::json;
use server_http::config::Config;
use server_http::media::RelayConfig;
use server_http::store::sql;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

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
}

struct Gate {
    who: Mutex<Option<Principal>>,
    say: Mutex<Say>,
    asked: AtomicUsize,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            who: Mutex::new(None),
            say: Mutex::new(Say::Yes),
            asked: AtomicUsize::new(0),
        })
    }

    fn say(&self, s: Say) {
        *self.say.lock().unwrap() = s;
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
            let mut say = self.say.lock().unwrap();
            match *say {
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
