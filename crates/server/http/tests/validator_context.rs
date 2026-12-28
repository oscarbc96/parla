//! What a validator of the operator's own is told about a check: where the
//! client is, and whether someone uses the token or the server looks after an
//! open connection.

use test_support as common;

use common::adm::uid;
use common::http::{Client, Events, Got, TestServer};
use futures_util::SinkExt;
use parla_server_ext::{
    AuthDescription, AuthError, BoxFuture, CheckContext, Principal, TokenValidator,
};
use protocol::StartCallResponse;
use serde_json::json;
use server_http::config::{Cidr, Config};
use server_http::media::RelayConfig;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::calls_media::{Link, pick};

const EVERY: Duration = Duration::from_millis(300);
/// Longer than several intervals: a check has run for sure.
const SEVERAL: Duration = Duration::from_millis(1500);
const WAIT: Duration = Duration::from_secs(10);
const V4: &str = "203.0.113.9";
const V6: &str = "2001:db8:1:2:3:4:5:6";
const ELSEWHERE: &str = "198.51.100.7";

/// Knows whose each token is and keeps what it was told about every check.
#[derive(Default)]
struct Watch {
    who: Mutex<HashMap<String, Principal>>,
    /// `None` when it was asked without a context.
    told: Mutex<Vec<(String, Option<CheckContext>)>>,
    /// The address it lets nobody in from.
    barred: Mutex<Option<IpAddr>>,
}

impl Watch {
    fn answer(&self, bearer: &str, context: Option<CheckContext>) -> Result<Principal, AuthError> {
        self.told.lock().unwrap().push((bearer.into(), context));
        let barred = *self.barred.lock().unwrap();
        if barred.is_some() && context.and_then(|c| c.client_ip) == barred {
            return Err(AuthError::Revoked);
        }
        let who = self.who.lock().unwrap();
        who.get(bearer).cloned().ok_or(AuthError::Invalid)
    }

    fn told(&self, bearer: &str) -> Vec<Option<CheckContext>> {
        let told = self.told.lock().unwrap();
        let of = told.iter().filter(|(b, _)| b == bearer);
        of.map(|(_, c)| *c).collect()
    }

    fn forget(&self) {
        self.told.lock().unwrap().clear();
    }

    /// Waits until a check of `bearer` came with `context`.
    async fn expect(&self, bearer: &str, context: CheckContext) {
        let found = async {
            while !self.told(bearer).contains(&Some(context)) {
                tokio::time::sleep(EVERY / 10).await;
            }
        };
        if tokio::time::timeout(WAIT, found).await.is_err() {
            panic!("no {context:?} in {:?}", self.told(bearer));
        }
    }
}

impl TokenValidator for Watch {
    fn validate<'a>(
        &'a self,
        _org: &'a str,
        bearer: &'a str,
    ) -> BoxFuture<'a, Result<Principal, AuthError>> {
        Box::pin(async move { self.answer(bearer, None) })
    }

    fn validate_with<'a>(
        &'a self,
        _org: &'a str,
        bearer: &'a str,
        context: CheckContext,
    ) -> BoxFuture<'a, Result<Principal, AuthError>> {
        Box::pin(async move { self.answer(bearer, Some(context)) })
    }

    fn describe(&self) -> AuthDescription {
        AuthDescription::default()
    }
}

fn ip(s: &str) -> Option<IpAddr> {
    Some(s.parse().unwrap())
}

fn behind_a_proxy(c: &mut Config) {
    c.trusted_proxies = vec![Cidr::parse("127.0.0.0/8").unwrap()];
    c.events_recheck = EVERY;
    c.relay = Some(RelayConfig::default());
}

/// A server that asks a [`Watch`], which knows bob and carol by their names.
async fn watched(configure: impl FnOnce(&mut Config)) -> (Arc<Watch>, TestServer) {
    let watch = Arc::new(Watch::default());
    let w = watch.clone();
    let srv = TestServer::start_built(configure, |b| b.token_validator(w)).await;
    for name in ["bob", "carol"] {
        let principal = Principal {
            user_id: uid(&srv, name),
            device_id: format!("dev_{name}"),
            scope: "chat".into(),
            expires_us: None,
        };
        watch.who.lock().unwrap().insert(name.into(), principal);
    }
    (watch, srv)
}

/// `name`, whose requests come through the proxy from `from`.
async fn client(srv: &TestServer, name: &str, from: &str) -> Client {
    let mut c = Client::new(&srv.base, name).await;
    c.http = through_proxy(from);
    c
}

fn through_proxy(forwarded_for: &str) -> reqwest::Client {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-forwarded-for", forwarded_for.parse().unwrap());
    let http = reqwest::Client::builder().default_headers(headers);
    http.build().unwrap()
}

/// Opens the event socket of `c` from `from`, with the token in the header or
/// in the first frame.
async fn socket(c: &Client, from: &str, in_header: bool) -> Events {
    let url = format!(
        "{}/v1/workspaces/{}/events",
        c.base.replacen("http", "ws", 1),
        c.ws
    );
    let mut req = url.into_client_request().unwrap();
    let headers = req.headers_mut();
    headers.insert("x-forwarded-for", from.parse().unwrap());
    if in_header {
        let bearer = format!("Bearer {}", c.token);
        headers.insert("authorization", bearer.parse().unwrap());
    }
    let (mut s, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    if !in_header {
        let auth = json!({ "type": "auth", "token": c.token }).to_string();
        s.send(Ws::Text(auth.into())).await.unwrap();
    }
    let mut events = Events { s };
    events.hello().await;
    events
}

/// Serves the socket for `long`, which must stay open.
async fn stays_open(ws: &mut Events, long: Duration) {
    let until = tokio::time::Instant::now() + long;
    loop {
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        match ws.next(left).await {
            Got::Timeout => return,
            Got::Close(c) => panic!("closed with {c:?}"),
            Got::Eof => panic!("closed"),
            Got::Frame(_) | Got::Ping => {}
        }
    }
}

/// Joins `call` as `c` and opens its media.
async fn media(c: &Client, call: &str) -> Link {
    let r = c.call_action(call, "join").await;
    r.expect(200);
    let joined: StartCallResponse = r.typed();
    Link::open(pick(&joined, "websocket"), None).await
}

/// A call `c` started.
async fn call(c: &Client) -> String {
    let g = c.conversation("general").await;
    let r = c.call_start(&g.id, &json!({})).await;
    r.expect(201);
    r.typed::<StartCallResponse>().call.id
}

#[tokio::test]
async fn a_request_tells_the_validator_the_address_behind_the_proxy() {
    let (watch, srv) = watched(behind_a_proxy).await;
    let mut c = client(&srv, "bob", V4).await;
    // The last one is the hop the proxy added; the client wrote the others.
    let spoofed = format!("{ELSEWHERE}, {V4}");
    let mapped = format!("::ffff:{V4}");
    for (header, real) in [(V4, V4), (V6, V6), (&*spoofed, V4), (&*mapped, V4)] {
        c.http = through_proxy(header);
        watch.forget();
        c.get("/v1/session").await.expect(200);
        let context = CheckContext::of_use(ip(real));
        assert_eq!(watch.told("bob"), [Some(context)], "{header}");
    }
}

#[tokio::test]
async fn a_peer_that_is_no_trusted_proxy_cannot_choose_its_address() {
    let (watch, srv) = watched(|_| {}).await;
    let c = client(&srv, "bob", V4).await;
    watch.forget();
    c.get("/v1/session").await.expect(200);
    let context = CheckContext::of_use(ip("127.0.0.1"));
    assert_eq!(watch.told("bob"), [Some(context)]);
}

#[tokio::test]
async fn the_opening_of_a_socket_is_a_use_from_the_address_of_the_client() {
    let (watch, srv) = watched(|c| {
        behind_a_proxy(c);
        c.events_recheck = Duration::from_secs(50);
    })
    .await;
    let c = client(&srv, "bob", ELSEWHERE).await;
    for from in [V4, V6] {
        for in_header in [true, false] {
            watch.forget();
            let _ws = socket(&c, from, in_header).await;
            let context = CheckContext::of_use(ip(from));
            assert_eq!(watch.told("bob"), [Some(context)], "{from} {in_header}");
        }
    }
}

#[tokio::test]
async fn a_recheck_gives_the_address_the_socket_was_opened_from() {
    let (watch, srv) = watched(behind_a_proxy).await;
    let bob = client(&srv, "bob", ELSEWHERE).await;
    let carol = client(&srv, "carol", ELSEWHERE).await;
    let _w1 = socket(&bob, V4, true).await;
    let _w2 = socket(&carol, V6, false).await;
    // The same tokens are used from another address meanwhile.
    bob.get("/v1/session").await.expect(200);
    carol.get("/v1/session").await.expect(200);
    watch.forget();
    for (name, from) in [("bob", V4), ("carol", V6)] {
        let context = CheckContext::of_recheck(ip(from));
        watch.expect(name, context).await;
        let told = watch.told(name);
        assert!(told.iter().all(|c| *c == Some(context)), "{told:?}");
    }
}

#[tokio::test]
async fn an_open_idle_socket_is_no_use_of_its_token() {
    let (watch, srv) = watched(behind_a_proxy).await;
    let c = client(&srv, "bob", V4).await;
    let mut ws = socket(&c, V4, true).await;
    watch.forget();
    stays_open(&mut ws, SEVERAL).await;
    let told = watch.told("bob");
    assert!(!told.is_empty(), "nobody asked");
    let uses = |told: &[Option<CheckContext>]| {
        let used = told.iter().filter(|c| c.is_none_or(|c| !c.recheck));
        used.count()
    };
    assert_eq!(uses(&told), 0, "{told:?}");
    c.get("/v1/session").await.expect(200);
    assert_eq!(uses(&watch.told("bob")), 1);
}

#[tokio::test]
async fn a_recheck_of_call_media_gives_the_address_of_the_join() {
    let (watch, srv) = watched(behind_a_proxy).await;
    let bob = client(&srv, "bob", ELSEWHERE).await;
    let call = call(&bob).await;
    for (name, from) in [("bob", V4), ("carol", V6)] {
        let c = client(&srv, name, from).await;
        let mut media = media(&c, &call).await;
        watch.forget();
        assert_eq!(media.ended(SEVERAL).await, None, "{name}: cut");
        let told = watch.told(name);
        assert!(!told.is_empty(), "{name}: nobody asked");
        let context = Some(CheckContext::of_recheck(ip(from)));
        assert!(told.iter().all(|c| *c == context), "{name}: {told:?}");
    }
}

/// The validator may say yes to one address and no to another, so the answer
/// for the socket is none for the media.
#[tokio::test]
async fn an_event_socket_elsewhere_does_not_answer_for_call_media() {
    let (watch, srv) = watched(behind_a_proxy).await;
    let mut c = client(&srv, "bob", V4).await;
    let call = call(&c).await;
    let _socket = socket(&c, V4, true).await;
    c.http = through_proxy(V6);
    let mut media = media(&c, &call).await;
    assert_eq!(media.ended(SEVERAL).await, None, "cut for nothing");
    *watch.barred.lock().unwrap() = ip(V6);
    assert_eq!(media.ended(WAIT).await, Some(Some(4003)));
}
