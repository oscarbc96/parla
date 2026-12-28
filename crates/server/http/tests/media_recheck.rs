//! Call media is checked again now and then like an event socket, so someone
//! whose access ended does not go on hearing a call when the notice is lost
//! and their device has no event socket. Each test runs over WebSocket and
//! over WebTransport; the ones that drop the notice write to the store
//! directly.

use test_support as common;

use common::adm::uid;
use common::auth::*;
use common::convs_people::clock;
use common::http::{Client, TestServer};
use parla_server_ext::{AuthDescription, AuthError, BoxFuture, Principal, TokenValidator};
use protocol::StartCallResponse;
use serde_json::json;
use server_http::config::Config;
use server_http::media::{RelayConfig, WtConfig};
use server_http::store::sql;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

use crate::calls_media::{Certs, Link, audio, certs, pick};
use crate::socket_recheck::rename;

const EVERY: Duration = Duration::from_millis(300);
/// Longer than several intervals: a check has run for sure.
const SEVERAL: Duration = Duration::from_millis(1500);
const WAIT: Duration = Duration::from_secs(10);
const KINDS: [&str; 2] = ["websocket", "webtransport"];
const REVOKED: Option<Option<u16>> = Some(Some(4003));

/// A server, and a call alice started.
struct World {
    srv: TestServer,
    certs: Certs,
    call: String,
}

impl World {
    async fn new() -> Self {
        let certs = certs();
        let (cert_file, key_file) = (certs.cert_file.clone(), certs.key_file.clone());
        let srv = start_with(move |c| relay_at(c, cert_file, key_file)).await;
        Self::with(srv, certs).await
    }

    async fn with(srv: TestServer, certs: Certs) -> Self {
        give_password(&srv, "bob", GOOD_PASSWORD);
        let alice = srv.client("alice").await;
        let g = alice.conversation("general").await;
        let r = alice.call_start(&g.id, &json!({})).await;
        r.expect(201);
        let started: StartCallResponse = r.typed();
        Self {
            srv,
            certs,
            call: started.call.id,
        }
    }

    /// Joins the call as `c` and opens its media; no event socket.
    async fn media(&self, c: &Client, kind: &str) -> Link {
        join(c, &self.call, kind, &self.certs).await
    }
}

fn relay_at(c: &mut Config, cert_file: std::path::PathBuf, key_file: std::path::PathBuf) {
    c.events_recheck = EVERY;
    c.relay = Some(RelayConfig {
        webtransport: Some(WtConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            cert_file,
            key_file,
            url: String::new(),
        }),
        ..RelayConfig::default()
    });
}

async fn join(c: &Client, call: &str, kind: &str, certs: &Certs) -> Link {
    let r = c.call_action(call, "join").await;
    r.expect(200);
    let joined: StartCallResponse = r.typed();
    Link::open(pick(&joined, kind), Some(certs)).await
}

// ------------------------------------------------------- the notice is lost

#[tokio::test]
async fn a_revoked_session_loses_its_call_media_when_the_notice_is_lost() {
    let w = World::new().await;
    for kind in KINDS {
        let kept = sign_in(&w.srv, "bob", GOOD_PASSWORD).await;
        let gone = sign_in(&w.srv, "bob", GOOD_PASSWORD).await;
        let mut m1 = w.media(&kept.client(&w.srv).await, kind).await;
        let mut m2 = w.media(&gone.client(&w.srv).await, kind).await;
        assert_eq!(m2.ended(SEVERAL).await, None, "{kind}: cut for nothing");
        sql(&*w.srv.storage())
            .revoke_device(&gone.device_id)
            .unwrap();
        assert_eq!(m2.ended(WAIT).await, REVOKED, "{kind}");
        // The other session of the same person stays in the call.
        assert_eq!(m1.ended(SEVERAL).await, None, "{kind}: the other session");
    }
}

#[tokio::test]
async fn a_deactivated_person_loses_the_call_media_when_the_notice_is_lost() {
    let w = World::new().await;
    let alice = uid(&w.srv, "alice");
    for kind in KINDS {
        let bob = sign_in(&w.srv, "bob", GOOD_PASSWORD).await;
        let c = bob.client(&w.srv).await;
        let mut session = w.media(&c, kind).await;
        // A development token is not in the store: the account ends it.
        let mut dev = w.media(&w.srv.client("bob").await, kind).await;
        let deactivated = |yes| {
            sql(&*w.srv.storage())
                .set_deactivated(&c.ws, &alice, &bob.user_id, yes)
                .unwrap();
        };
        deactivated(true);
        assert_eq!(session.ended(WAIT).await, REVOKED, "{kind}");
        assert_eq!(dev.ended(WAIT).await, REVOKED, "{kind}");
        deactivated(false);
    }
}

#[tokio::test]
async fn a_person_removed_from_the_workspace_loses_the_call_media_when_the_notice_is_lost() {
    let w = World::new().await;
    let bob = w.srv.client("bob").await;
    let mut media = w.media(&bob, "websocket").await;
    sql(&*w.srv.storage())
        .remove_from_workspace(&bob.ws, &uid(&w.srv, "alice"), &bob.user_id)
        .unwrap();
    assert_eq!(media.ended(WAIT).await, REVOKED);
}

// -------------------------------------------------------- nobody else is cut

#[tokio::test]
async fn a_store_that_fails_cuts_no_call_and_the_checks_recover() {
    let w = World::new().await;
    for kind in KINDS {
        let bob = sign_in(&w.srv, "bob", GOOD_PASSWORD).await;
        let mut media = w.media(&bob.client(&w.srv).await, kind).await;
        rename(&w.srv, "users", "users_away").await;
        assert_eq!(media.ended(SEVERAL).await, None, "{kind}: cut");
        rename(&w.srv, "users_away", "users").await;
        assert_eq!(media.ended(SEVERAL).await, None, "{kind}: cut");
        sql(&*w.srv.storage())
            .revoke_device(&bob.device_id)
            .unwrap();
        assert_eq!(media.ended(WAIT).await, REVOKED, "{kind}");
    }
}

#[tokio::test]
async fn a_refreshed_session_keeps_its_call_media() {
    let w = World::new().await;
    let bob = sign_in(&w.srv, "bob", GOOD_PASSWORD).await;
    let mut media = w.media(&bob.client(&w.srv).await, "websocket").await;
    let next = Signed::from(&refresh(&w.srv, &bob.refresh).await);
    assert_eq!(next.device_id, bob.device_id);
    assert_eq!(media.ended(SEVERAL).await, None, "cut by a refresh");
    sql(&*w.srv.storage())
        .revoke_device(&bob.device_id)
        .unwrap();
    assert_eq!(media.ended(WAIT).await, REVOKED);
}

/// A call can outlast the access token it was joined with, and nothing makes
/// a client in a call ask for another: the session is what counts.
#[tokio::test]
async fn a_call_longer_than_the_access_token_goes_on_until_the_session_ends() {
    let clk = clock();
    let certs = certs();
    let (cert_file, key_file) = (certs.cert_file.clone(), certs.key_file.clone());
    let srv = start_clocked(clk.clone(), move |c| relay_at(c, cert_file, key_file)).await;
    let w = World::with(srv, certs).await;
    // One never refreshed; the other's next access token expired as well.
    let one = sign_in(&w.srv, "bob", GOOD_PASSWORD).await;
    let two = sign_in(&w.srv, "bob", GOOD_PASSWORD).await;
    let mut m1 = w.media(&one.client(&w.srv).await, "websocket").await;
    let mut m2 = w.media(&two.client(&w.srv).await, "websocket").await;
    refresh(&w.srv, &two.refresh).await.expect(200);
    w.srv.advance(&clk, 3 * 3600);
    assert_eq!(m1.ended(SEVERAL).await, None, "cut when its token expired");
    assert_eq!(m2.ended(SEVERAL).await, None, "cut when its token expired");
    for (s, m) in [(&one, &mut m1), (&two, &mut m2)] {
        sql(&*w.srv.storage()).revoke_device(&s.device_id).unwrap();
        assert_eq!(m.ended(WAIT).await, REVOKED);
    }
}

// ------------------------------------------------- the validator is asked

/// A validator of the operator's own: whose each token is, and what it says.
struct Doors {
    who: Mutex<HashMap<&'static str, Principal>>,
    /// What it refuses a token with, and how many times.
    refuse: Mutex<HashMap<&'static str, (AuthError, usize)>>,
    asked: Mutex<HashMap<String, usize>>,
    /// Gives no answer while true.
    hang: watch::Sender<bool>,
}

impl Doors {
    fn refuse(&self, bearer: &'static str, e: AuthError, times: usize) {
        self.refuse.lock().unwrap().insert(bearer, (e, times));
    }

    fn asked(&self, bearer: &str) -> usize {
        self.asked.lock().unwrap().get(bearer).copied().unwrap_or(0)
    }
}

impl TokenValidator for Doors {
    fn validate<'a>(
        &'a self,
        _org: &'a str,
        bearer: &'a str,
    ) -> BoxFuture<'a, Result<Principal, AuthError>> {
        Box::pin(async move {
            *self
                .asked
                .lock()
                .unwrap()
                .entry(bearer.to_owned())
                .or_default() += 1;
            let _ = self.hang.subscribe().wait_for(|hang| !*hang).await;
            if let Some((e, times)) = self.refuse.lock().unwrap().get_mut(bearer)
                && *times > 0
            {
                *times -= 1;
                return Err(*e);
            }
            let who = self.who.lock().unwrap();
            who.get(bearer).cloned().ok_or(AuthError::Invalid)
        })
    }

    fn describe(&self) -> AuthDescription {
        AuthDescription::default()
    }
}

struct Gated {
    doors: Arc<Doors>,
    srv: TestServer,
    certs: Certs,
    bob: Client,
    carol: Client,
    call: String,
}

/// Bob and carol, let in by a validator of the operator's own, and a call.
async fn gated(every: Duration) -> Gated {
    let doors = Arc::new(Doors {
        who: Mutex::default(),
        refuse: Mutex::default(),
        asked: Mutex::default(),
        hang: watch::Sender::new(false),
    });
    let certs = certs();
    let (cert_file, key_file) = (certs.cert_file.clone(), certs.key_file.clone());
    let d = doors.clone();
    let srv = TestServer::start_built(
        move |c| {
            relay_at(c, cert_file, key_file);
            c.events_recheck = every;
        },
        |b| b.token_validator(d),
    )
    .await;
    for name in ["bob", "carol"] {
        let principal = Principal {
            user_id: uid(&srv, name),
            device_id: format!("dev_{name}"),
            scope: "chat".into(),
            expires_us: None,
        };
        doors.who.lock().unwrap().insert(name, principal);
    }
    let bob = Client::new(&srv.base, "bob").await;
    let carol = Client::new(&srv.base, "carol").await;
    let g = bob.conversation("general").await;
    let r = bob.call_start(&g.id, &json!({})).await;
    r.expect(201);
    let started: StartCallResponse = r.typed();
    Gated {
        doors,
        srv,
        certs,
        bob,
        carol,
        call: started.call.id,
    }
}

#[tokio::test]
async fn a_validator_that_revokes_a_token_ends_its_call_media() {
    let g = gated(EVERY).await;
    for kind in KINDS {
        let mut media = join(&g.bob, &g.call, kind, &g.certs).await;
        // One refusal that does not repeat is no reason.
        g.doors.refuse("bob", AuthError::Invalid, 1);
        assert_eq!(media.ended(SEVERAL).await, None, "{kind}: cut");
        g.doors.refuse("bob", AuthError::Revoked, usize::MAX);
        assert_eq!(media.ended(WAIT).await, REVOKED, "{kind}");
        g.doors.refuse("bob", AuthError::Revoked, 0);
    }
}

#[tokio::test]
async fn a_token_that_only_expired_keeps_the_call_and_the_account_still_counts() {
    let g = gated(EVERY).await;
    let mut media = join(&g.bob, &g.call, "websocket", &g.certs).await;
    g.doors.refuse("bob", AuthError::Expired, usize::MAX);
    assert_eq!(
        media.ended(SEVERAL).await,
        None,
        "cut when its token expired"
    );
    let (alice, bob) = (uid(&g.srv, "alice"), uid(&g.srv, "bob"));
    sql(&*g.srv.storage())
        .set_deactivated(&g.bob.ws, &alice, &bob, true)
        .unwrap();
    assert_eq!(media.ended(WAIT).await, REVOKED);
}

/// Media goes on as before while a check has no answer.
#[tokio::test]
async fn a_validator_that_hangs_neither_cuts_nor_delays_a_call_and_the_checks_recover() {
    let g = gated(EVERY).await;
    for kind in KINDS {
        let mut hears = join(&g.bob, &g.call, kind, &g.certs).await;
        let mut speaks = join(&g.carol, &g.call, kind, &g.certs).await;
        let before = g.doors.asked("bob");
        g.doors.hang.send_replace(true);
        tokio::time::sleep(SEVERAL).await;
        assert!(g.doors.asked("bob") > before, "{kind}: nobody asked");
        // For longer than the limit of one check.
        for i in 0..80u32 {
            let said = i.to_be_bytes();
            speaks.send(&audio(&said)).await;
            let heard = tokio::time::timeout(Duration::from_secs(1), hears.media()).await;
            let heard = heard.unwrap_or_else(|_| panic!("{kind}: packet {i} was held up"));
            assert_eq!(heard.1.data, said, "{kind}");
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        g.doors.hang.send_replace(false);
        assert_eq!(hears.ended(SEVERAL).await, None, "{kind}: cut");
        g.doors.refuse("bob", AuthError::Revoked, usize::MAX);
        assert_eq!(hears.ended(WAIT).await, REVOKED, "{kind}");
        g.doors.refuse("bob", AuthError::Revoked, 0);
    }
}

#[tokio::test]
async fn a_device_with_an_event_socket_and_call_media_is_checked_once() {
    const LONG: Duration = Duration::from_secs(2);
    let g = gated(LONG).await;
    let socket = g.bob.live().await;
    let mut media = join(&g.bob, &g.call, "websocket", &g.certs).await;
    let before = g.doors.asked("bob");
    // Four intervals of the socket at most, each at least 1.7 seconds: twice
    // as many questions if the media asked as well.
    assert_eq!(media.ended(Duration::from_millis(6500)).await, None);
    let asked = g.doors.asked("bob") - before;
    assert!((2..=4).contains(&asked), "asked {asked} times");
    // Without the socket the media asks for itself again.
    drop(socket);
    let before = g.doors.asked("bob");
    assert_eq!(media.ended(LONG * 2).await, None);
    assert!(g.doors.asked("bob") > before, "nobody asked");
    g.doors.refuse("bob", AuthError::Revoked, usize::MAX);
    assert_eq!(media.ended(WAIT).await, REVOKED);
}
