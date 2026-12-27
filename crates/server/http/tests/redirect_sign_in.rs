//! Sign-in methods that redirect the browser (`RedirectSignIn`, spec 11): the
//! button, the callback, who may finish a sign-in, accounts made at a first
//! sign-in, and users who may not use a password.

use test_support as common;

use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, OnceLock};

use axum::Router;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use common::auth::*;
use common::convs_people::SEC;
use common::http::{Client, TestServer};
use parla_server_ext::{
    AccountError, Actor, BoxFuture, ExtRequest, NewAccount, OrgContext, Outcome, RedirectSignIn,
    RedirectStart, RedirectTo, RouterExt, SignInServer, StartFailed,
};
use serde_json::json;
use server_http::auth::totp::{base32_decode, code_at, step_of};
use server_http::store::{ManualClock, NewUser, Storage, sql};
use server_http::{Config, Server, ServerBuilder};

use crate::sign_in_records::{CLIENT, behind_proxy, id_of, one, records};

const LABEL: &str = "Continue with Door & Co";
const TOTP_SECRET: &str = "JBSWY3DPEHPK3PXP";
/// The longest name a method may have.
const LONGEST: &str = "a_long_way_to_the_far_door";
/// Longer than a pending sign-in lives, shorter than the browser session.
const TOO_LATE: u64 = 11 * 60;

/// A method whose other site is the test: the callback takes the answer from
/// its query (`user`, `new` or `no`).
struct Door {
    name: &'static str,
    url: &'static str,
    offered: bool,
    server: OnceLock<Arc<dyn SignInServer<dyn Storage>>>,
    /// Users who may not use a password.
    barred: Mutex<BTreeSet<String>>,
    /// The accounts `password_allowed` was asked about.
    asked: Mutex<Vec<Option<String>>>,
    /// What the callback was given back as `data`.
    data: Mutex<Vec<String>>,
    /// The answers of `create_account`.
    made: Mutex<Vec<Result<String, AccountError>>>,
}

impl Door {
    fn named(name: &'static str) -> Self {
        Self {
            name,
            url: "https://id.example.org/go",
            offered: true,
            server: OnceLock::new(),
            barred: Mutex::default(),
            asked: Mutex::default(),
            data: Mutex::default(),
            made: Mutex::default(),
        }
    }

    fn bar(&self, user: &str) {
        self.barred.lock().unwrap().insert(user.to_owned());
    }

    async fn callback(&self, parts: Parts) -> Response {
        let Some(server) = self.server.get() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let q = query_of(&parts.uri.to_string());
        let of = |k: &str| q.get(k).cloned().unwrap_or_default();
        let pending = match server.take(&parts, &of("state")).await {
            Ok(p) => p,
            Err(page) => return page,
        };
        self.data.lock().unwrap().push(pending.data().to_owned());
        if q.contains_key("no") {
            return pending.fail(&of("no")).await;
        }
        if !q.contains_key("new") {
            return pending.complete(&of("user")).await;
        }
        let org = parts.extensions.get::<ExtRequest>().unwrap().org_id.clone();
        let mut account = NewAccount::new(of("new"), "New Person");
        if let Some(email) = q.get("email") {
            account = account.with_email(email, q.contains_key("verified"));
        }
        let made = server.create_account(&org, account).await;
        self.made.lock().unwrap().push(made.clone());
        match made {
            Ok(id) => pending.complete(&id).await,
            Err(_) => pending.fail("no_account").await,
        }
    }
}

impl RedirectSignIn<dyn Storage> for Door {
    fn name(&self) -> &str {
        self.name
    }
    fn label(&self, _org_id: &str, lang: &str) -> String {
        match lang {
            "es" => "Continuar con Door".into(),
            _ => LABEL.into(),
        }
    }
    fn offered(&self, _org_id: &str) -> bool {
        self.offered
    }
    fn attach(&self, server: Arc<dyn SignInServer<dyn Storage>>) {
        assert!(self.server.set(server).is_ok(), "attached once");
    }
    fn start<'a>(
        &'a self,
        _org: &'a OrgContext<dyn Storage>,
        start: RedirectStart,
    ) -> BoxFuture<'a, Result<RedirectTo, StartFailed>> {
        Box::pin(async move {
            Ok(RedirectTo::new(
                format!("{}?state={}&lang={}", self.url, start.state, start.lang),
                format!("nonce of {}", self.name),
            ))
        })
    }
    fn password_allowed<'a>(
        &'a self,
        _org: &'a OrgContext<dyn Storage>,
        user_id: Option<&'a str>,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            self.asked.lock().unwrap().push(user_id.map(str::to_owned));
            !user_id.is_some_and(|u| self.barred.lock().unwrap().contains(u))
        })
    }
}

/// The public callback of a [`Door`].
struct Callback {
    name: String,
    door: Arc<Door>,
}

impl RouterExt for Callback {
    fn name(&self) -> &str {
        &self.name
    }
    fn public(&self) -> bool {
        true
    }
    fn router(&self) -> Router {
        let door = self.door.clone();
        Router::new().route(
            "/callback",
            get(move |parts: Parts| async move { door.callback(parts).await }),
        )
    }
}

/// The extension that serves the callback of `method`.
fn extension_of(method: &str) -> String {
    format!("org.example.{}", method.replace('_', "-"))
}

fn install(b: ServerBuilder, door: &Arc<Door>) -> ServerBuilder {
    b.redirect_sign_in(door.clone())
        .router_ext(Arc::new(Callback {
            name: extension_of(door.name),
            door: door.clone(),
        }))
}

async fn serve() -> (TestServer, Arc<Door>, Arc<ManualClock>) {
    let (door, clk) = (Arc::new(Door::named("door")), clock());
    let srv = TestServer::start_built(fast, |b| install(b, &door).clock(clk.clone())).await;
    (srv, door, clk)
}

/// A browser on the sign-in page.
async fn at_sign_in(srv: &TestServer) -> (Browser, Page) {
    let mut b = Browser::new(srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    assert_eq!(p.status, 200, "{}", p.body);
    (b, p)
}

/// Where a page sends the browser on.
fn sent_to(p: &Page) -> String {
    assert_eq!(p.status, 200, "{}", p.body);
    let refresh = p.header("refresh");
    let to = refresh.strip_prefix("0; url=");
    assert!(to.is_some(), "no address in `{refresh}`: {}", p.body);
    to.unwrap_or_default().to_owned()
}

/// Presses the button of `method`; the address the browser goes to.
async fn press(b: &mut Browser, page: &Page, method: &str) -> String {
    let path = format!("/signin/with/{method}");
    let p = b.post(&path, &[("csrf", &page.csrf())]).await;
    sent_to(&p)
}

/// A browser that pressed the button, and the `state` it left with.
async fn left(srv: &TestServer, method: &str) -> (Browser, String) {
    let (mut b, p) = at_sign_in(srv).await;
    let to = press(&mut b, &p, method).await;
    let state = query_of(&to).remove("state").unwrap_or_default();
    assert!(state.len() >= 32, "a long random state: {to}");
    (b, state)
}

fn back(method: &str, state: &str, answer: &str) -> String {
    let ext = extension_of(method);
    format!("/v1/ext/{ext}/callback?state={state}&{answer}")
}

fn assert_signed_in(p: &Page) {
    assert_eq!(p.status, 303, "{}", p.body);
    assert!(
        p.location().ends_with("/oauth/continue"),
        "{}",
        p.location()
    );
}

/// The body without the session's CSRF token, which every form has.
fn blanked(p: &Page) -> String {
    p.body.replace(&p.csrf(), "")
}

/// The session of `b` is nobody's: there is nothing to allow.
async fn assert_signed_out(b: &mut Browser) {
    let p = b.get("/oauth/continue").await;
    assert!(matches!(p.status, 400 | 403), "{}: {}", p.status, p.body);
}

async fn methods(srv: &TestServer) -> Vec<String> {
    let c = srv.stranger().without_token();
    let d = c.get("/.well-known/parla").await.json();
    serde_json::from_value(d["auth"]["methods"].clone()).unwrap()
}

#[tokio::test]
async fn a_method_has_a_button_and_signs_in_through_its_own_callback() {
    let (srv, door, _) = serve().await;
    let mut b = Browser::new(&srv);
    let req = auth_req();
    let page = b.get(&authorize_path(&req)).await;
    assert!(
        page.body.contains("Continue with Door &amp; Co"),
        "{}",
        page.body
    );
    assert!(page.body.contains("action=\"/signin/with/door\""));
    let known = methods(&srv).await;
    assert!(known.contains(&"door".to_owned()), "{known:?}");
    assert!(known.contains(&"password".to_owned()), "{known:?}");

    let to = press(&mut b, &page, "door").await;
    assert!(to.starts_with("https://id.example.org/go?state="), "{to}");
    assert!(to.ends_with("&lang=en"), "{to}");
    let before = b.cookie.clone();
    let alice = user_id(&srv, "alice");
    let state = &query_of(&to)["state"];
    let p = b.get(&back("door", state, &format!("user={alice}"))).await;
    assert_signed_in(&p);
    assert_ne!(b.cookie, before, "a new session");
    assert_eq!(*door.data.lock().unwrap(), ["nonce of door"]);

    let p = b.follow(&p.location()).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &p.csrf()), ("action", "allow")],
        )
        .await;
    let code = query_of(&p.location()).remove("code").unwrap_or_default();
    let s = Signed::from(&exchange(&srv, &code, &req.pkce.verifier, &req.redirect).await);
    assert_eq!(s.user_id, alice);
    for action in ["sign_in.completed", "token_exchange.completed"] {
        assert_eq!(id_of(&one(&srv, action), "method"), "door", "{action}");
    }
}

#[tokio::test]
async fn the_button_and_the_method_get_the_page_language() {
    let (srv, _, _) = serve().await;
    let mut b = Browser::new(&srv);
    b.accept_language("es");
    let page = b.get(&authorize_path(&auth_req())).await;
    assert!(page.body.contains("Continuar con Door"), "{}", page.body);
    let to = press(&mut b, &page, "door").await;
    assert!(to.ends_with("&lang=es"), "{to}");
    // The pages of the callback are the server's own.
    let state = &query_of(&to)["state"];
    let p = b.get(&back("door", state, "no=denied")).await;
    assert_eq!(p.header("content-language"), "es");
}

#[tokio::test]
async fn a_second_factor_is_asked_as_after_a_password() {
    let (srv, _, clk) = serve().await;
    let alice = user_id(&srv, "alice");
    let totp = json!({ "secret": TOTP_SECRET, "confirmed": true, "last_step": 0 });
    sql(&*srv.storage())
        .set_credential(&alice, "totp", &totp.to_string())
        .unwrap();
    let (mut b, state) = left(&srv, "door").await;
    let p = b.get(&back("door", &state, &format!("user={alice}"))).await;
    assert_eq!(p.status, 200, "{}", p.body);
    assert!(p.body.contains("action=\"/signin/code\""), "{}", p.body);
    assert_signed_out(&mut b).await;
    assert_eq!(
        id_of(&one(&srv, "sign_in.first_factor_passed"), "method"),
        "door"
    );
    let secret = base32_decode(TOTP_SECRET).unwrap();
    let code = code_at(&secret, step_of(clk.now_us() / SEC));
    let p = b
        .post("/signin/code", &[("csrf", &p.csrf()), ("code", &code)])
        .await;
    assert_signed_in(&p);
    let r = one(&srv, "sign_in.completed");
    assert_eq!(id_of(&r, "method"), "door");
    assert_eq!(id_of(&r, "second_factor"), "code");
}

#[tokio::test]
async fn a_pending_sign_in_is_used_once() {
    let (srv, _, _) = serve().await;
    let (alice, bob) = (user_id(&srv, "alice"), user_id(&srv, "bob"));
    let (mut b, state) = left(&srv, "door").await;
    let old = b.cookie.clone();
    let p = b.get(&back("door", &state, &format!("user={alice}"))).await;
    assert_signed_in(&p);
    // Again with the new session, and with the cookie it started with.
    let new = b.cookie.clone();
    for cookie in [new, old] {
        b.cookie = cookie;
        let p = b.get(&back("door", &state, &format!("user={bob}"))).await;
        assert_eq!(p.status, 403, "{}", p.body);
    }
    // A refusal uses it up too, though the session stays the same.
    let (mut b, state) = left(&srv, "door").await;
    b.get(&back("door", &state, "no=denied")).await;
    let p = b.get(&back("door", &state, &format!("user={alice}"))).await;
    assert_eq!(p.status, 403, "{}", p.body);
    assert_signed_out(&mut b).await;
    assert_eq!(records(&srv, "sign_in.completed").len(), 1);
}

#[tokio::test]
async fn another_browser_cannot_finish_a_sign_in_nor_use_it_up() {
    let (srv, _, _) = serve().await;
    let answer = format!("user={}", user_id(&srv, "alice"));
    let (mut b, state) = left(&srv, "door").await;
    let mut none = Browser::new(&srv);
    let (mut other, _) = at_sign_in(&srv).await;
    let (mut left_too, _) = left(&srv, "door").await;
    for x in [&mut none, &mut other, &mut left_too] {
        let p = x.get(&back("door", &state, &answer)).await;
        assert_eq!(p.status, 403, "{}", p.body);
        assert_signed_out(x).await;
    }
    // A wrong state from the right browser changes nothing either.
    let p = b.get(&back("door", "guess", &answer)).await;
    assert_eq!(p.status, 403, "{}", p.body);
    assert_signed_in(&b.get(&back("door", &state, &answer)).await);
}

#[tokio::test]
async fn a_pending_sign_in_expires_before_its_session() {
    let (srv, _, clk) = serve().await;
    let answer = format!("user={}", user_id(&srv, "alice"));
    let (mut b, state) = left(&srv, "door").await;
    clk.advance(TOO_LATE * SEC);
    let p = b.get(&back("door", &state, &answer)).await;
    assert_eq!(p.status, 403, "{}", p.body);
    assert_signed_out(&mut b).await;
}

#[tokio::test]
async fn a_new_start_replaces_the_one_before_in_the_same_browser() {
    let (srv, _, _) = serve().await;
    let answer = format!("user={}", user_id(&srv, "alice"));
    let (mut b, page) = at_sign_in(&srv).await;
    let mut states = vec![];
    for _ in 0..2 {
        let to = press(&mut b, &page, "door").await;
        states.push(query_of(&to).remove("state").unwrap_or_default());
    }
    let p = b.get(&back("door", &states[0], &answer)).await;
    assert_eq!(p.status, 403, "{}", p.body);
    assert_signed_in(&b.get(&back("door", &states[1], &answer)).await);
}

#[tokio::test]
async fn a_method_cannot_take_a_sign_in_of_another_method() {
    let (door, gate) = (Arc::new(Door::named("door")), Arc::new(Door::named("gate")));
    let srv = TestServer::start_built(fast, |b| install(install(b, &door), &gate)).await;
    let answer = format!("user={}", user_id(&srv, "alice"));
    let (mut b, state) = left(&srv, "door").await;
    let p = b.get(&back("gate", &state, &answer)).await;
    assert_eq!(p.status, 403, "{}", p.body);
    assert_signed_in(&b.get(&back("door", &state, &answer)).await);
}

#[tokio::test]
async fn a_callback_that_names_no_pending_sign_in_is_recorded() {
    let (srv, _, clk) = serve().await;
    let answer = format!("user={}", user_id(&srv, "alice"));
    let (mut used, spent) = left(&srv, "door").await;
    assert_signed_in(&used.get(&back("door", &spent, &answer)).await);
    let (mut late, state) = left(&srv, "door").await;
    let (mut other, _) = left(&srv, "door").await;
    let mut none = Browser::new(&srv);
    // Used, unknown, another browser's, no session at all, and expired.
    used.get(&back("door", &spent, &answer)).await;
    late.get(&back("door", "typed-by-hand", &answer)).await;
    other.get(&back("door", &state, &answer)).await;
    none.get(&back("door", &state, &answer)).await;
    clk.advance(TOO_LATE * SEC);
    late.get(&back("door", &state, &answer)).await;

    let failed = records(&srv, "sign_in.failed");
    assert_eq!(failed.len(), 5, "{failed:?}");
    for r in &failed {
        assert_eq!(r.target.id, "unknown");
        assert_eq!(id_of(r, "method"), "door");
        assert_eq!(id_of(r, "reason"), "invalid_state");
        assert_eq!(r.source_ip, "127.0.0.1".parse::<IpAddr>().ok());
        assert!(!format!("{r:?}").contains("typed-by-hand"), "{r:?}");
    }
}

#[tokio::test]
async fn bad_callbacks_never_lock_an_address_out_of_signing_in() {
    let (srv, _, _) = serve().await;
    let mailer = srv.mailer();
    let a = Client::new(&srv.base, "tok-alice").await;
    a.patch_json("/v1/admin/org", &json!({ "email_code_sign_in": true }))
        .await
        .expect(200);
    give_password(&srv, "alice", GOOD_PASSWORD);
    let signed = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let (mut away, state) = left(&srv, "door").await;

    // Any web page can make a browser here send these; no cookie is needed.
    let mut anyone = Browser::new(&srv);
    let mut last = 0;
    for n in 0..40 {
        last = anyone
            .get(&back("door", &format!("guess{n}"), "user=x"))
            .await
            .status;
    }
    assert_eq!(last, 429, "the callbacks themselves are limited");

    assert_signed_in(&password(&srv, "alice", GOOD_PASSWORD).await);
    let (mut b, p) = at_sign_in(&srv).await;
    let csrf = p.csrf();
    let to = "alice@example.org";
    let fields = [("csrf", &*csrf), ("email", to)];
    let p = b.post("/signin/email", &fields).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let mail = mailer.take();
    let code = mail[0]
        .body
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap();
    let fields = [("csrf", &*csrf), ("email", to), ("code", code)];
    assert_signed_in(&b.post("/signin/email", &fields).await);
    assert_eq!(refresh(&srv, &signed.refresh).await.status, 200);
    let answer = format!("user={}", signed.user_id);
    assert_signed_in(&away.get(&back("door", &state, &answer)).await);
}

#[tokio::test]
async fn failed_callbacks_have_their_own_counter_and_stay_bounded_in_the_records() {
    let (door, clk) = (Arc::new(Door::named("door")), clock());
    let strict = |c: &mut Config| {
        fast(c);
        behind_proxy(c);
        c.auth.throttle.free_address = 3;
    };
    let srv = TestServer::start_built(strict, |b| install(b, &door).clock(clk.clone())).await;
    let answer = format!("user={}", user_id(&srv, "alice"));
    let (mut b, state) = left(&srv, "door").await;
    let (mut next, page) = at_sign_in(&srv).await;
    for x in [&mut b, &mut next] {
        x.with_headers(&[("x-forwarded-for", CLIENT)]);
    }
    let (mut checked, mut refused) = (0, 0);
    for n in 0..20 {
        match b.get(&back("door", &format!("guess{n}"), &answer)).await {
            p if p.status == 403 => checked += 1,
            p if p.status == 429 => refused += 1,
            p => panic!("unexpected status {}: {}", p.status, p.body),
        }
    }
    assert!(refused >= 10, "{refused}");
    let failed = records(&srv, "sign_in.failed");
    assert_eq!(failed.len(), checked);
    assert_eq!(failed[0].source_ip, CLIENT.parse::<IpAddr>().ok());
    assert!(records(&srv, "sign_in.throttled").is_empty());

    // The form does not share that counter.
    let csrf = page.csrf();
    let fields = [("csrf", &*csrf), ("identifier", "alice"), ("password", "x")];
    let p = next.post("/signin", &fields).await;
    assert_eq!(p.status, 401, "{}", p.body);
    // The browser that really left still finishes: its state is no guess.
    assert_signed_in(&b.get(&back("door", &state, &answer)).await);

    srv.advance(&clk, 1000);
    b.get(&back("door", "guess", &answer)).await;
    let r = one(&srv, "sign_in.throttled");
    assert_eq!(r.counts.get("attempts"), Some(&refused));
    assert_eq!(r.source_ip, CLIENT.parse::<IpAddr>().ok());
}

#[tokio::test]
async fn a_refused_sign_in_shows_the_sign_in_page_and_is_recorded() {
    let (srv, _, _) = serve().await;
    let (mut b, state) = left(&srv, "door").await;
    let p = b.get(&back("door", &state, "no=not_a_member")).await;
    assert_eq!(p.status, 401, "{}", p.body);
    assert!(p.body.contains("role=\"alert\""), "{}", p.body);
    let r = one(&srv, "sign_in.failed");
    assert_eq!(r.target.id, "unknown");
    assert_eq!(id_of(&r, "method"), "door");
    assert_eq!(id_of(&r, "reason"), "not_a_member");
    assert_eq!(r.source_ip, "127.0.0.1".parse::<IpAddr>().ok());
    // The same browser can go on from there.
    let to = press(&mut b, &p, "door").await;
    let answer = format!("user={}", user_id(&srv, "alice"));
    assert_signed_in(&b.get(&back("door", &query_of(&to)["state"], &answer)).await);
}

#[tokio::test]
async fn the_longest_name_reaches_the_records_unchanged() {
    let door = Arc::new(Door::named(LONGEST));
    let srv = TestServer::start_built(fast, |b| install(b, &door)).await;
    let answer = format!("user={}", user_id(&srv, "alice"));
    let (mut b, state) = left(&srv, LONGEST).await;
    b.get(&back(LONGEST, "guess", &answer)).await;
    assert_signed_in(&b.get(&back(LONGEST, &state, &answer)).await);
    for action in ["sign_in.failed", "sign_in.completed"] {
        assert_eq!(id_of(&one(&srv, action), "method"), LONGEST, "{action}");
    }
}

#[tokio::test]
async fn an_account_that_may_not_sign_in_is_refused_whatever_the_method_says() {
    let (srv, _, _) = serve().await;
    let s = srv.storage();
    let ws = s.list_workspaces().unwrap()[0].id.clone();
    let (alice, bob) = (user_id(&srv, "alice"), user_id(&srv, "bob"));
    let bot = s
        .create_user(NewUser {
            handle: "robot".into(),
            display_name: "Robot".into(),
            is_bot: true,
            ..NewUser::default()
        })
        .unwrap()
        .id;
    sql(&*s).set_deactivated(&ws, &alice, &bob, true).unwrap();
    for user in [bob.as_str(), bot.as_str(), "usr_nobody", ""] {
        let (mut b, state) = left(&srv, "door").await;
        let p = b.get(&back("door", &state, &format!("user={user}"))).await;
        assert_eq!(p.status, 401, "{user}: {}", p.body);
        assert_signed_out(&mut b).await;
    }
    assert_eq!(records(&srv, "sign_in.failed").len(), 4);
    assert!(records(&srv, "sign_in.completed").is_empty());
}

#[tokio::test]
async fn a_start_needs_the_form_an_offered_method_and_a_safe_address() {
    let plain = Arc::new(Door {
        url: "http://id.example.org/go",
        ..Door::named("plain")
    });
    let hidden = Arc::new(Door {
        offered: false,
        ..Door::named("hidden")
    });
    let door = Arc::new(Door::named("door"));
    let srv = TestServer::start_built(fast, |b| {
        install(install(install(b, &door), &plain), &hidden)
    })
    .await;
    let (mut b, page) = at_sign_in(&srv).await;
    assert!(page.body.contains("/signin/with/plain"), "{}", page.body);
    assert!(!page.body.contains("/signin/with/hidden"));
    assert!(!methods(&srv).await.contains(&"hidden".to_owned()));
    let csrf = page.csrf();
    // An unknown method and one that is not offered are the same.
    for method in ["hidden", "nothing"] {
        let path = format!("/signin/with/{method}");
        let p = b.post(&path, &[("csrf", &csrf)]).await;
        assert_eq!(p.status, 404, "{method}: {}", p.body);
    }
    let p = b.post("/signin/with/door", &[("csrf", "wrong")]).await;
    assert_eq!(p.status, 403, "{}", p.body);
    let p = b.post("/signin/with/plain", &[("csrf", &csrf)]).await;
    assert_eq!(p.status, 503, "{}", p.body);
    assert_eq!(p.header("refresh"), "");
    assert!(p.body.contains("role=\"alert\""), "{}", p.body);
}

/// Sends a password from a new browser.
async fn password(srv: &TestServer, who: &str, pw: &str) -> Page {
    let (mut b, p) = at_sign_in(srv).await;
    let csrf = p.csrf();
    let fields = [("csrf", &*csrf), ("identifier", who), ("password", pw)];
    b.post("/signin", &fields).await
}

#[tokio::test]
async fn a_user_whose_password_is_off_gets_the_answer_of_a_wrong_password() {
    let (srv, door, _) = serve().await;
    let alice = user_id(&srv, "alice");
    give_password(&srv, "alice", GOOD_PASSWORD);
    give_password(&srv, "bob", GOOD_PASSWORD);
    door.bar(&alice);

    let off = password(&srv, "alice", GOOD_PASSWORD).await;
    assert_eq!(off.status, 401, "{}", off.body);
    let wrong = password(&srv, "bob", "not the password").await;
    let unknown = password(&srv, "nobody", GOOD_PASSWORD).await;
    let same = |p: &Page, who: &str| {
        let body = blanked(p);
        let value = format!("value=\"{who}\"");
        assert!(body.contains(&value), "{body}");
        (p.status, body.replace(&value, "value=\"\""))
    };
    assert_eq!(same(&off, "alice"), same(&wrong, "bob"));
    assert_eq!(same(&off, "alice"), same(&unknown, "nobody"));
    // The method was asked every time, with no account for the last one.
    let asked = door.asked.lock().unwrap().clone();
    assert_eq!(
        asked,
        [Some(alice.clone()), Some(user_id(&srv, "bob")), None]
    );
    let reasons: Vec<_> = records(&srv, "sign_in.failed")
        .iter()
        .map(|r| id_of(r, "reason").to_owned())
        .collect();
    assert_eq!(
        reasons,
        ["password_off", "wrong_credentials", "wrong_credentials"]
    );

    // Everybody else keeps the password, and alice has the method.
    assert_signed_in(&password(&srv, "bob", GOOD_PASSWORD).await);
    let (mut b, state) = left(&srv, "door").await;
    let p = b.get(&back("door", &state, &format!("user={alice}"))).await;
    assert_signed_in(&p);
}

#[tokio::test]
async fn a_user_whose_password_is_off_gets_no_emailed_code_and_no_reset_form() {
    let (srv, door, _) = serve().await;
    let mailer = srv.mailer();
    let a = Client::new(&srv.base, "tok-alice").await;
    a.patch_json("/v1/admin/org", &json!({ "email_code_sign_in": true }))
        .await
        .expect(200);
    let bob = user_id(&srv, "bob");
    door.bar(&bob);
    let mut answers = vec![];
    for who in ["bob", "alice"] {
        let (mut b, p) = at_sign_in(&srv).await;
        let email = format!("{who}@example.org");
        let p = b
            .post("/signin/email", &[("csrf", &p.csrf()), ("email", &email)])
            .await;
        answers.push((p.status, blanked(&p).replace(&email, "x")));
    }
    assert_eq!(answers[0], answers[1]);
    let to: Vec<_> = mailer.take().into_iter().map(|m| m.to).collect();
    assert_eq!(to, ["alice@example.org"]);

    // A forced reset asks for a new password, which would be of no use.
    let s = srv.storage();
    let ws = s.list_workspaces().unwrap()[0].id.clone();
    let admin = server_http::store::AccountCaller {
        user: user_id(&srv, "alice"),
        device: None,
        source_ip: None,
    };
    sql(&*s).force_password_reset(&admin, &ws, &bob).unwrap();
    let (mut b, state) = left(&srv, "door").await;
    let p = b.get(&back("door", &state, &format!("user={bob}"))).await;
    assert_signed_in(&p);
}

#[tokio::test]
async fn an_account_is_made_at_the_first_sign_in() {
    let (srv, door, _) = serve().await;
    let (mut b, state) = left(&srv, "door").await;
    let p = b
        .get(&back(
            "door",
            &state,
            "new=Dora&email=Dora@Example.org&verified",
        ))
        .await;
    assert_signed_in(&p);
    let s = srv.storage();
    let dora = s.get_user(&user_id(&srv, "dora")).unwrap();
    assert_eq!(dora.email.as_deref(), Some("dora@example.org"));
    assert_eq!(dora.display_name, "New Person");
    assert!(!dora.is_bot);
    let ws = s.list_workspaces().unwrap()[0].id.clone();
    let role = s.workspace_role(&ws, &dora.id).unwrap();
    assert_eq!(role.as_deref(), Some("member"));
    let credential = |user: &str, kind: &str| sql(&*s).credential(user, kind).unwrap();
    assert_eq!(credential(&dora.id, "password"), None);
    assert_eq!(credential(&dora.id, "email_unverified"), None);

    // An address nobody checked is marked, like one typed at sign-up.
    let (mut b, state) = left(&srv, "door").await;
    let p = b
        .get(&back("door", &state, "new=ed&email=ed@example.org"))
        .await;
    assert_signed_in(&p);
    let ed = user_id(&srv, "ed");
    assert_eq!(credential(&ed, "email_unverified").as_deref(), Some("1"));

    // A taken handle or address never becomes a sign-in to that account.
    for (answer, why) in [
        ("new=alice", AccountError::Taken),
        ("new=al&email=ALICE@example.org", AccountError::Taken),
        ("new=not+a+handle", AccountError::Invalid("handle")),
        ("new=al&email=nowhere", AccountError::Invalid("email")),
    ] {
        let (mut b, state) = left(&srv, "door").await;
        let p = b.get(&back("door", &state, answer)).await;
        assert_eq!(p.status, 401, "{answer}: {}", p.body);
        assert_eq!(door.made.lock().unwrap().last(), Some(&Err(why)));
        assert_signed_out(&mut b).await;
    }
}

#[tokio::test]
async fn the_button_stays_when_password_sign_in_is_off_for_everybody() {
    let door = Arc::new(Door::named("door"));
    let off = |c: &mut Config| {
        fast(c);
        c.auth.password_login = false;
    };
    let srv = TestServer::start_built(off, |b| install(b, &door)).await;
    let (mut b, page) = at_sign_in(&srv).await;
    assert!(!page.body.contains("name=\"password\""), "{}", page.body);
    assert!(page.body.contains("/signin/with/door"), "{}", page.body);
    let to = press(&mut b, &page, "door").await;
    let answer = format!("user={}", user_id(&srv, "alice"));
    assert_signed_in(&b.get(&back("door", &query_of(&to)["state"], &answer)).await);
}

#[tokio::test]
async fn a_bad_a_built_in_or_a_repeated_name_is_refused_at_start() {
    let start = |names: &[&'static str]| {
        let d = tempfile::tempdir().unwrap();
        let mut b = Server::builder(Config::new("http://127.0.0.1:1", d.path()));
        for name in names {
            b = b.redirect_sign_in(Arc::new(Door::named(name)));
        }
        b.build().map(|_| ())
    };
    assert_eq!(start(&["door", "side_door", LONGEST]), Ok(()));
    for bad in [
        "",
        "Door",
        "side-door",
        "_door",
        "door_",
        "side__door",
        "2door",
        "2_door",
        // The records take no digits in a word.
        "door2",
        "side_2",
        "o2door",
        "a_name_that_is_far_too_long",
        "password",
        "email_code",
        "passkey",
        "token",
        "link",
        "unknown",
    ] {
        assert!(start(&[bad]).is_err(), "`{bad}` was accepted");
    }
    assert!(start(&["door", "door"]).is_err(), "twice");
}

#[tokio::test]
async fn a_server_without_a_method_is_as_before() {
    let srv = start().await;
    let (mut b, page) = at_sign_in(&srv).await;
    assert!(!page.body.contains("/signin/with/"), "{}", page.body);
    assert!(methods(&srv).await.contains(&"password".to_owned()));
    let p = b.post("/signin/with/door", &[("csrf", &page.csrf())]).await;
    assert_eq!(p.status, 404, "{}", p.body);
}

#[tokio::test]
async fn an_account_made_by_a_method_is_recorded_without_an_address() {
    let (srv, _, _) = serve().await;
    let (mut b, state) = left(&srv, "door").await;
    let p = b
        .get(&back("door", &state, "new=Dora&email=Dora@Example.org"))
        .await;
    assert_signed_in(&p);
    let dora = user_id(&srv, "dora");
    let r = one(&srv, "account.created");
    assert_eq!(r.actor, Actor::User(dora.clone()));
    assert_eq!((&*r.target.kind, &*r.target.id), ("account", &*dora));
    assert_eq!(r.outcome, Outcome::Ok);
    assert_eq!(id_of(&r, "method"), "door");
    // The method answers for the browser; the server sees no request here.
    assert_eq!((r.source_ip, r.device), (None, None));
}

/// Failures an address has in the tests of its counter.
const FREE: u64 = 3;

/// A server whose addresses have [`FREE`] failures, and Alice's id.
async fn counted() -> (TestServer, Arc<ManualClock>, String) {
    let (door, clk) = (Arc::new(Door::named("door")), clock());
    let strict = |c: &mut Config| {
        fast(c);
        c.auth.throttle.free_address = 3;
    };
    let srv = TestServer::start_built(strict, |b| install(b, &door).clock(clk.clone())).await;
    let alice = user_id(&srv, "alice");
    (srv, clk, alice)
}

/// What a wrong password is answered with.
async fn guessed(srv: &TestServer) -> u16 {
    let (mut b, p) = at_sign_in(srv).await;
    let csrf = p.csrf();
    let fields = [
        ("csrf", &*csrf),
        ("identifier", "nobody"),
        ("password", "x"),
    ];
    b.post("/signin", &fields).await.status
}

/// Pressing the button proves nothing yet.
#[tokio::test]
async fn starts_that_never_come_back_count_for_a_while() {
    let (srv, clk, _) = counted().await;
    for _ in 0..=FREE {
        left(&srv, "door").await;
    }
    let (mut b, p) = at_sign_in(&srv).await;
    let again = b.post("/signin/with/door", &[("csrf", &p.csrf())]).await;
    assert_eq!(again.status, 429, "{}", again.body);
    assert_eq!(guessed(&srv).await, 429);
    srv.advance(&clk, 200);
    for _ in 0..=FREE {
        assert_eq!(guessed(&srv).await, 401, "they are no failures");
    }
    assert_eq!(guessed(&srv).await, 429);
}

#[tokio::test]
async fn round_trips_that_sign_in_do_not_count() {
    let (srv, clk, alice) = counted().await;
    let answer = format!("user={alice}");
    for away in [0, 0, 0, 0, 0, 0, 130, 130, 400] {
        let (mut b, state) = left(&srv, "door").await;
        srv.advance(&clk, away);
        assert_signed_in(&b.get(&back("door", &state, &answer)).await);
    }
    // Neither did they forgive a failure of somebody else.
    for _ in 0..FREE {
        assert_eq!(guessed(&srv).await, 401);
        let (mut b, state) = left(&srv, "door").await;
        assert_signed_in(&b.get(&back("door", &state, &answer)).await);
    }
    assert_eq!(guessed(&srv).await, 401);
    assert_eq!(guessed(&srv).await, 429);
}

/// A busy address: somebody's app refreshes its session every minute.
#[tokio::test]
async fn successes_do_not_keep_unfinished_starts() {
    let (srv, clk, _) = counted().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let mut s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    for _ in 0..FREE {
        left(&srv, "door").await;
    }
    for n in 0..5 {
        srv.advance(&clk, 60);
        let r = refresh(&srv, &s.refresh).await;
        assert_eq!(r.status, 200, "refresh {n}");
        s = Signed::from(&r);
    }
    for _ in 0..=FREE {
        assert_eq!(guessed(&srv).await, 401, "every free failure is there");
    }
    assert_eq!(guessed(&srv).await, 429);
}
