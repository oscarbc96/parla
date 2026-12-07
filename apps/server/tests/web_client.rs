//! The browser client (web client design 5): the `parla-web` public OAuth
//! client, the discovery fields, the event socket's first-frame sign-in and
//! the bundle served under `/app/`.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::auth::*;
use common::http::{Opts, Resp, TestServer};
use parla_server::Config;
use parla_server::auth::tokens::sha256_hex;
use parla_server::store::sql;
use parla_server::web_client::WebClient;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const INDEX: &str = "<!doctype html><title>Parla</title><script type=\"module\" src=\"assets/app-0123456789abcdef.js\"></script>";
const JS: &str = "console.log('app');";
const ASSET: &str = "/app/assets/app-0123456789abcdef.js";
const PROD_URL: &str = "https://chat.example.test";

fn bundle() -> Arc<WebClient> {
    Arc::new(
        WebClient::from_files(vec![
            ("index.html".to_owned(), INDEX.as_bytes().to_vec()),
            (
                "assets/app-0123456789abcdef.js".to_owned(),
                JS.as_bytes().to_vec(),
            ),
            (
                "assets/app_bg-0123456789abcdef.wasm".to_owned(),
                b"\0asm\x01\0\0\0".to_vec(),
            ),
            ("version.txt".to_owned(), b"0.1.2\n".to_vec()),
        ])
        .expect("a valid bundle"),
    )
}

/// A server that serves the client and is not in development: an https
/// public URL and no development tokens.
async fn prod(f: impl FnOnce(&mut Config) + Send + 'static) -> TestServer {
    start_with(move |c| {
        c.public_url = PROD_URL.into();
        c.dev_tokens.clear();
        c.web_client = Some(bundle());
        f(c);
    })
    .await
}

fn web_authorize(client: &str, redirect: &str, scope: Option<&str>) -> (String, AuthReq) {
    let mut r = auth_req();
    r.redirect = redirect.to_owned();
    let mut q = vec![
        ("response_type", "code".to_owned()),
        ("client_id", client.to_owned()),
        ("redirect_uri", redirect.to_owned()),
        ("state", r.state.clone()),
        ("code_challenge", r.pkce.challenge.clone()),
        ("code_challenge_method", "S256".to_owned()),
    ];
    if let Some(s) = scope {
        q.push(("scope", s.to_owned()));
    }
    let q = serde_urlencoded::to_string(&q).unwrap();
    (format!("/oauth/authorize?{q}"), r)
}

async fn authorize_status(srv: &TestServer, client: &str, redirect: &str) -> u16 {
    let (path, _) = web_authorize(client, redirect, None);
    Browser::new(srv).get(&path).await.status
}

#[tokio::test]
async fn web_redirects_are_https_exact_matches_of_the_served_callback_or_the_operators_list() {
    let srv = prod(|c| {
        c.auth.web_redirect_uris = vec![
            "https://site.example.org/app/callback/".into(),
            // Never matches: the list is https only.
            "http://plain.example.org/app/callback/".into(),
        ];
    })
    .await;
    for good in [
        "https://chat.example.test/app/callback/",
        "https://site.example.org/app/callback/",
    ] {
        assert_eq!(
            authorize_status(&srv, "parla-web", good).await,
            200,
            "{good}"
        );
    }
    for bad in [
        "https://chat.example.test/app/callback",
        "https://chat.example.test/app/callback/?x=1",
        "https://chat.example.test/app/callback/#f",
        "https://chat.example.test/app/",
        "https://evil.example/app/callback/",
        "https://site.example.org/app/callback/x",
        "http://chat.example.test/app/callback/",
        "http://plain.example.org/app/callback/",
        // Loopback only in development, and the desktop's forms never.
        "http://127.0.0.1:5173/app/callback/",
        "http://127.0.0.1:43111/callback",
        "parla://auth/callback",
    ] {
        assert_eq!(authorize_status(&srv, "parla-web", bad).await, 400, "{bad}");
    }
}

#[tokio::test]
async fn the_clients_keep_to_their_own_redirects() {
    let srv = prod(|c| {
        c.auth.web_redirect_uris = vec!["https://site.example.org/app/callback/".into()];
    })
    .await;
    for r in [
        "https://chat.example.test/app/callback/",
        "https://site.example.org/app/callback/",
    ] {
        assert_eq!(authorize_status(&srv, "parla-desktop", r).await, 400, "{r}");
    }
    // The desktop client still takes its own.
    assert_eq!(
        authorize_status(&srv, "parla-desktop", "parla://auth/callback").await,
        200
    );
}

#[tokio::test]
async fn the_served_callback_needs_the_served_client_and_follows_the_prefix() {
    let srv = start_with(|c| {
        c.public_url = format!("{PROD_URL}/parla");
        c.dev_tokens.clear();
        c.web_client = None;
    })
    .await;
    let own = "https://chat.example.test/parla/app/callback/";
    assert_eq!(authorize_status(&srv, "parla-web", own).await, 400);
    let srv = start_with(|c| {
        c.public_url = format!("{PROD_URL}/parla");
        c.dev_tokens.clear();
        c.web_client = Some(bundle());
    })
    .await;
    assert_eq!(authorize_status(&srv, "parla-web", own).await, 200);
    assert_eq!(
        authorize_status(&srv, "parla-web", "https://chat.example.test/app/callback/").await,
        400
    );
}

#[tokio::test]
async fn loopback_callbacks_are_for_development_only() {
    // The default test server has development tokens.
    let srv = start_with(|c| c.web_client = Some(bundle())).await;
    for good in [
        "http://127.0.0.1:5173/app/callback/",
        "http://127.0.0.1:1/app/callback/",
    ] {
        assert_eq!(
            authorize_status(&srv, "parla-web", good).await,
            200,
            "{good}"
        );
    }
    for bad in [
        "http://127.0.0.1:5173/callback",
        "http://127.0.0.1:5173/app/callback",
        "http://127.0.0.1:5173/app/callback/x",
        "http://127.0.0.1:99999/app/callback/",
        "http://127.0.0.1/app/callback/",
        "http://localhost:5173/app/callback/",
        "http://127.0.0.1.evil.example:5173/app/callback/",
        "http://user@127.0.0.1:5173/app/callback/",
    ] {
        assert_eq!(authorize_status(&srv, "parla-web", bad).await, 400, "{bad}");
    }
}

const DEV_REDIRECT: &str = "http://127.0.0.1:5173/app/callback/";

async fn web_code(srv: &TestServer, login: &str, scope: Option<&str>) -> (String, AuthReq) {
    let (path, req) = web_authorize("parla-web", DEV_REDIRECT, scope);
    let mut b = Browser::new(srv);
    let p = b.get(&path).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", login),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let p = b.follow(&p.location()).await;
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &p.csrf()), ("action", "allow")],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let loc = p.location();
    assert!(loc.starts_with(DEV_REDIRECT), "{loc}");
    let q = query_of(&loc);
    assert_eq!(q["state"], req.state);
    assert_eq!(q["iss"], srv.base);
    (q["code"].clone(), req)
}

async fn token(srv: &TestServer, client: &str, code: &str, req: &AuthReq, kind: &str) -> Resp {
    form_post(
        srv,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", client),
            ("code", code),
            ("code_verifier", &req.pkce.verifier),
            ("redirect_uri", DEV_REDIRECT),
            ("device_name", "Firefox"),
            ("device_kind", kind),
        ],
    )
    .await
}

async fn refresh_as(srv: &TestServer, client: &str, refresh: &str) -> Resp {
    form_post(
        srv,
        "/oauth/token",
        &[
            ("grant_type", "refresh_token"),
            ("client_id", client),
            ("refresh_token", refresh),
        ],
    )
    .await
}

#[tokio::test]
async fn a_web_sign_in_makes_a_web_device_with_the_chat_scope_and_its_own_refresh_lifetime() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |c| {
        c.web_client = Some(bundle());
        c.auth.web_refresh_ttl_s = 1234;
        c.auth.refresh_ttl_s = 99_999;
    })
    .await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    // Alice is an admin; the browser still gets chat only, and the client's
    // claim about its device kind is ignored.
    let (code, req) = web_code(&srv, "alice", Some("chat admin")).await;
    let r = token(&srv, "parla-web", &code, &req, "desktop").await;
    let s = Signed::from(&r);
    assert_eq!(s.scope, "chat");
    let dev = sql(&*srv.storage())
        .list_devices(&s.user_id)
        .unwrap()
        .into_iter()
        .find(|d| d.id == s.device_id)
        .unwrap();
    assert_eq!(dev.kind, "web");
    let info = sql(&*srv.storage())
        .token_info(&sha256_hex(&s.refresh))
        .unwrap()
        .unwrap();
    assert_eq!(
        info.expires,
        Some(common::convs_people::T0 + 1234 * 1_000_000)
    );
    s.client(&srv).await.get("/v1/session").await.expect(200);

    // It refreshes as the web client only, keeping its kind and lifetime.
    let r = refresh_as(&srv, "parla-desktop", &s.refresh).await;
    assert_eq!(r.json()["error"], "invalid_grant");
    let r = refresh_as(&srv, "parla-web", &s.refresh).await;
    let s2 = Signed::from(&r);
    assert_eq!(s2.device_id, s.device_id);
    assert_eq!(s2.scope, "chat");
    let info = sql(&*srv.storage())
        .token_info(&sha256_hex(&s2.refresh))
        .unwrap()
        .unwrap();
    assert_eq!(
        info.expires,
        Some(common::convs_people::T0 + 1234 * 1_000_000)
    );
}

#[tokio::test]
async fn no_scope_asked_is_chat_and_a_desktop_token_is_not_a_web_one() {
    let srv = start_with(|c| c.web_client = Some(bundle())).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (code, req) = web_code(&srv, "alice", None).await;
    let s = Signed::from(&token(&srv, "parla-web", &code, &req, "web").await);
    assert_eq!(s.scope, "chat");
    // The code belongs to the client it was issued for.
    let (code, req) = web_code(&srv, "alice", None).await;
    let r = token(&srv, "parla-desktop", &code, &req, "desktop").await;
    assert_eq!(r.status, 400);
    assert_eq!(r.json()["error"], "invalid_grant");
    // A desktop refresh token is no use to the web client.
    let d = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    assert_eq!(d.scope, "chat admin");
    let r = refresh_as(&srv, "parla-web", &d.refresh).await;
    assert_eq!(r.json()["error"], "invalid_grant");
    // A desktop device cannot call itself a web one.
    let dev = sql(&*srv.storage())
        .list_devices(&d.user_id)
        .unwrap()
        .into_iter()
        .find(|x| x.id == d.device_id)
        .unwrap();
    assert_eq!(dev.kind, "desktop");
}

#[tokio::test]
async fn a_desktop_sign_in_cannot_claim_the_web_kind() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let req = auth_req();
    let q = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    let r = form_post(
        &srv,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", "parla-desktop"),
            ("code", &q["code"]),
            ("code_verifier", &req.pkce.verifier),
            ("redirect_uri", &req.redirect),
            ("device_kind", "web"),
        ],
    )
    .await;
    let s = Signed::from(&r);
    let dev = sql(&*srv.storage())
        .list_devices(&s.user_id)
        .unwrap()
        .into_iter()
        .find(|x| x.id == s.device_id)
        .unwrap();
    assert_eq!(dev.kind, "desktop");
}

async fn discovery(srv: &TestServer) -> Value {
    reqwest::get(format!("{}/.well-known/parla", srv.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn discovery_announces_the_served_client() {
    let srv = start_with(|c| c.web_client = Some(bundle())).await;
    let d = discovery(&srv).await;
    assert_eq!(d["web_url"], format!("{}/app/", srv.base));
    assert_eq!(d["auth"]["web_client_id"], "parla-web");
    assert_eq!(d["auth"]["client_id"], "parla-desktop");
    assert_eq!(d["web"], json!({ "version": "0.1.2" }));
    let caps = d["capabilities"].as_array().unwrap();
    assert!(caps.contains(&json!("events_auth_frame")));
}

#[tokio::test]
async fn discovery_without_a_served_client_still_names_the_web_client_id() {
    let srv = start_with(|c| c.web_client = None).await;
    let d = discovery(&srv).await;
    assert!(d.get("web_url").is_none());
    assert!(d.get("web").is_none());
    assert_eq!(d["auth"]["web_client_id"], "parla-web");
    assert!(
        d["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("events_auth_frame"))
    );
}

// ---------------------------------------------------------------- socket

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn raw_socket(srv: &TestServer, ws: &str, query: &str) -> Socket {
    try_raw_socket(srv, ws, query).await.expect("socket opens")
}

async fn try_raw_socket(
    srv: &TestServer,
    ws: &str,
    query: &str,
) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
    let url = format!(
        "{}/v1/workspaces/{ws}/events{query}",
        srv.base.replacen("http", "ws", 1)
    );
    let req = url.into_client_request().unwrap();
    Ok(tokio_tungstenite::connect_async(req).await?.0)
}

async fn try_raw_socket_from(
    srv: &TestServer,
    ws: &str,
    forwarded_for: &str,
) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
    let url = format!(
        "{}/v1/workspaces/{ws}/events",
        srv.base.replacen("http", "ws", 1)
    );
    let mut req = url.into_client_request().unwrap();
    req.headers_mut()
        .insert("x-forwarded-for", forwarded_for.parse().unwrap());
    Ok(tokio_tungstenite::connect_async(req).await?.0)
}

async fn next_text(s: &mut Socket, within: Duration) -> Result<Value, Option<u16>> {
    use futures_util::StreamExt;
    loop {
        match tokio::time::timeout(within, s.next()).await {
            Err(_) => panic!("nothing within {within:?}"),
            Ok(Some(Ok(Ws::Text(t)))) => return Ok(serde_json::from_str(t.as_str()).unwrap()),
            Ok(Some(Ok(Ws::Close(c)))) => return Err(c.map(|c| u16::from(c.code))),
            Ok(Some(Ok(_))) => continue,
            Ok(_) => return Err(None),
        }
    }
}

async fn send(s: &mut Socket, v: &Value) {
    use futures_util::SinkExt;
    s.send(Ws::Text(v.to_string().into())).await.unwrap();
}

#[tokio::test]
async fn the_first_frame_signs_the_socket_in() {
    let srv = start().await;
    let alice = srv.client("alice").await;
    let mut s = raw_socket(&srv, &alice.ws, "").await;
    send(&mut s, &json!({ "type": "auth", "token": "tok-alice" })).await;
    let hello = next_text(&mut s, Duration::from_secs(5)).await.unwrap();
    assert_eq!(hello["type"], "hello");
    assert!(hello["epoch"].is_string());
}

#[tokio::test]
async fn the_header_still_signs_a_socket_in_and_a_url_token_does_not() {
    let srv = start_with(|c| c.events_auth_wait = Duration::from_millis(300)).await;
    let alice = srv.client("alice").await;
    let mut e = alice.events(None, None).await;
    e.hello().await;
    // A token in the URL is no credential: the socket waits for a frame.
    let mut s = raw_socket(&srv, &alice.ws, "?access_token=tok-alice&token=tok-alice").await;
    assert_eq!(
        next_text(&mut s, Duration::from_secs(5)).await,
        Err(Some(1008))
    );
}

#[tokio::test]
async fn a_socket_that_sends_no_frame_is_closed_with_1008() {
    let srv = start_with(|c| c.events_auth_wait = Duration::from_millis(300)).await;
    let alice = srv.client("alice").await;
    let mut s = raw_socket(&srv, &alice.ws, "").await;
    assert_eq!(
        next_text(&mut s, Duration::from_secs(5)).await,
        Err(Some(1008))
    );
}

#[tokio::test]
async fn the_wait_is_ten_seconds_by_default() {
    assert_eq!(
        Config::new("http://x", ".").events_auth_wait,
        Duration::from_secs(10)
    );
}

#[tokio::test]
async fn a_bad_token_closes_the_socket() {
    let srv = start().await;
    let alice = srv.client("alice").await;
    let mut s = raw_socket(&srv, &alice.ws, "").await;
    send(&mut s, &json!({ "type": "auth", "token": "tok-nobody" })).await;
    assert_eq!(
        next_text(&mut s, Duration::from_secs(5)).await,
        Err(Some(4003))
    );
}

#[tokio::test]
async fn an_expired_token_closes_the_socket_with_4001() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s0 = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let ws = s0.client(&srv).await.ws;
    srv.advance(&clk, 3601);
    let mut s = raw_socket(&srv, &ws, "").await;
    send(&mut s, &json!({ "type": "auth", "token": s0.access })).await;
    assert_eq!(
        next_text(&mut s, Duration::from_secs(5)).await,
        Err(Some(4001))
    );
}

#[tokio::test]
async fn a_malformed_first_frame_closes_with_1008() {
    let srv = start().await;
    let alice = srv.client("alice").await;
    for bad in [
        json!({ "type": "hello" }),
        json!({ "type": "auth" }),
        json!({ "type": "auth", "token": 5 }),
        json!({ "type": "auth", "token": "" }),
        json!("tok-alice"),
    ] {
        let mut s = raw_socket(&srv, &alice.ws, "").await;
        send(&mut s, &bad).await;
        assert_eq!(
            next_text(&mut s, Duration::from_secs(5)).await,
            Err(Some(1008)),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn a_token_that_is_not_in_the_workspace_is_refused() {
    let srv = start().await;
    let alice = srv.client("alice").await;
    let mut s = raw_socket(&srv, "ws_nope", "").await;
    send(&mut s, &json!({ "type": "auth", "token": "tok-alice" })).await;
    assert_eq!(
        next_text(&mut s, Duration::from_secs(5)).await,
        Err(Some(4003))
    );
    let _ = alice;
}

fn behind_a_proxy(c: &mut Config) {
    c.trusted_proxies = vec![parla_server::config::Cidr::parse("127.0.0.0/8").unwrap()];
    c.events_auth_wait = Duration::from_millis(20);
}

/// Opens a socket from `addr`, sends nothing and waits for its close.
async fn fail_a_handshake(srv: &TestServer, ws: &str, addr: &str) -> bool {
    let Ok(mut s) = try_raw_socket_from(srv, ws, addr).await else {
        return false;
    };
    assert_eq!(
        next_text(&mut s, Duration::from_secs(5)).await,
        Err(Some(1008))
    );
    true
}

#[tokio::test]
async fn failed_handshakes_are_limited_per_address_and_successes_are_free() {
    let srv = start_with(behind_a_proxy).await;
    let alice = srv.client("alice").await;
    // Many successful sign-ins from one address never use the bucket up.
    for _ in 0..80 {
        let mut s = try_raw_socket_from(&srv, &alice.ws, "10.0.0.3")
            .await
            .expect("a successful sign-in is never refused");
        send(&mut s, &json!({ "type": "auth", "token": "tok-alice" })).await;
        assert_eq!(
            next_text(&mut s, Duration::from_secs(5)).await.unwrap()["type"],
            "hello"
        );
    }
    // Failed ones (no frame in time) are charged to their address only.
    let mut refused = false;
    for _ in 0..120 {
        if !fail_a_handshake(&srv, &alice.ws, "10.0.0.1").await {
            refused = true;
            break;
        }
    }
    assert!(refused, "no handshake was refused");
    assert!(
        fail_a_handshake(&srv, &alice.ws, "10.0.0.2").await,
        "another address is not affected"
    );
    // The header form is never charged to that bucket.
    alice.events(None, None).await.hello().await;
}

// ---------------------------------------------------------------- serving

fn header<'a>(r: &'a Resp, name: &str) -> &'a str {
    r.headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

async fn get(srv: &TestServer, path: &str) -> Resp {
    common::http::Client::raw(&srv.base, "").get(path).await
}

#[tokio::test]
async fn the_client_page_is_served_with_a_strict_policy() {
    let srv = start_with(|c| c.web_client = Some(bundle())).await;
    for path in ["/app/", "/app/callback/"] {
        let r = get(&srv, path).await;
        r.expect(200);
        assert_eq!(String::from_utf8_lossy(&r.body), INDEX, "{path}");
        assert!(header(&r, "content-type").starts_with("text/html"));
        assert_eq!(header(&r, "cache-control"), "no-store");
        let csp = header(&r, "content-security-policy");
        for want in [
            "default-src 'none'",
            "script-src 'self' 'wasm-unsafe-eval'",
            "frame-ancestors 'none'",
            "form-action 'none'",
            "base-uri 'none'",
        ] {
            assert!(csp.contains(want), "{want} in {csp}");
        }
        let ws = srv.base.replacen("http://", "ws://", 1);
        assert!(csp.contains(&format!("connect-src 'self' {ws}")), "{csp}");
        assert!(!csp.contains("unsafe-inline"), "{csp}");
        assert!(!csp.contains("unsafe-eval'") || csp.contains("wasm-unsafe-eval"));
        // Streams are attached as objects, not by URL: no `mediastream:`; and
        // no script from a blob.
        assert!(csp.contains("media-src 'self' blob:;"), "{csp}");
        assert!(!csp.contains("mediastream:"), "{csp}");
        let script = csp
            .split(';')
            .find(|d| d.trim_start().starts_with("script-src"))
            .unwrap_or_default();
        assert!(!script.contains("blob:"), "{script}");
        assert_eq!(header(&r, "cross-origin-embedder-policy"), "");
        assert_eq!(header(&r, "cross-origin-opener-policy"), "same-origin");
        assert_eq!(header(&r, "referrer-policy"), "no-referrer");
        assert_eq!(header(&r, "x-content-type-options"), "nosniff");
        assert_eq!(header(&r, "x-frame-options"), "DENY");
    }
    // Other paths under /app/ are not pages.
    get(&srv, "/app/elsewhere/").await.expect(404);
}

#[tokio::test]
async fn assets_are_hashed_and_immutable() {
    let srv = start_with(|c| c.web_client = Some(bundle())).await;
    let r = get(&srv, ASSET).await;
    r.expect(200);
    assert_eq!(String::from_utf8_lossy(&r.body), JS);
    assert!(header(&r, "content-type").starts_with("text/javascript"));
    assert_eq!(
        header(&r, "cache-control"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(header(&r, "x-content-type-options"), "nosniff");
    assert!(header(&r, "content-security-policy").contains("script-src 'self'"));
    let etag = header(&r, "etag").to_owned();
    assert!(!etag.is_empty());
    let r304 = common::http::Client::raw(&srv.base, "")
        .http
        .get(format!("{}{ASSET}", srv.base))
        .header("if-none-match", etag)
        .send()
        .await
        .unwrap();
    assert_eq!(r304.status().as_u16(), 304);
    let w = get(&srv, "/app/assets/app_bg-0123456789abcdef.wasm").await;
    w.expect(200);
    assert_eq!(header(&w, "content-type"), "application/wasm");
    get(&srv, "/app/assets/missing.js").await.expect(404);
    // The bundle's own bookkeeping is not an asset.
    get(&srv, "/app/assets/version.txt").await.expect(404);
    get(&srv, "/app/version.txt").await.expect(404);
}

#[tokio::test]
async fn truetype_fonts_are_served_for_the_canvas_text() {
    let font = WebClient::from_files(vec![
        ("index.html".to_owned(), b"<html></html>".to_vec()),
        (
            "assets/Inter-Regular-0123456789abcdef.ttf".to_owned(),
            b"font".to_vec(),
        ),
    ])
    .unwrap();
    let srv = start_with(|c| c.web_client = Some(Arc::new(font))).await;
    let r = get(&srv, "/app/assets/Inter-Regular-0123456789abcdef.ttf").await;
    r.expect(200);
    assert_eq!(header(&r, "content-type"), "font/ttf");
}

/// The app's own page template, filled in as `web:build` does.
fn real_index() -> String {
    include_str!("../../web/web/index.html")
        .replace("@MODE@", "embedded")
        .replace("@FONTS@", "Inter-Regular-0123456789abcdef.ttf")
        .replace("@JS@", "parla_web-0123456789abcdef.js")
        .replace("@WASM@", "parla_web_bg-0123456789abcdef.wasm")
        .replace("@CSS@", "boot-0123456789abcdef.css")
        .replace("@BOOT@", "boot-0123456789abcdef.js")
}

#[tokio::test]
async fn the_page_names_its_public_base_under_a_path_prefix() {
    let client = WebClient::from_files(vec![
        ("index.html".to_owned(), real_index().into_bytes()),
        (
            "assets/parla_web-0123456789abcdef.js".to_owned(),
            JS.as_bytes().to_vec(),
        ),
    ])
    .unwrap();
    let srv = TestServer::start_with(Opts {
        prefix: "/parla".into(),
        tweak: Box::new(move |c| c.web_client = Some(Arc::new(client))),
    })
    .await;
    let base = format!("{}/app/", srv.base);
    // Assets are same-origin paths (the CSP allows only 'self'): they carry
    // the prefix but not the host, so another host name for the same server
    // still loads them.
    let assets = "/parla/app/";
    for path in ["/app/", "/app/callback/"] {
        let r = get(&srv, path).await;
        r.expect(200);
        let page = String::from_utf8_lossy(&r.body).into_owned();
        // Nothing is left to guess: the base, the scripts and the wasm all
        // carry the prefix, and no path assumes the root.
        assert!(
            page.contains(&format!("<meta name=\"parla-base\" content=\"{base}\"")),
            "{path}: {page}"
        );
        assert!(
            page.contains(&format!(
                "<meta name=\"parla-js\" content=\"{assets}assets/parla_web-0123456789abcdef.js\""
            )),
            "{path}"
        );
        assert!(
            page.contains(&format!(
                "<script type=\"module\" src=\"{assets}assets/boot-0123456789abcdef.js\""
            )),
            "{path}"
        );
        assert!(
            !page.contains("@BASE@") && !page.contains("@PATH@"),
            "{path}"
        );
        assert!(
            !page.contains(&format!("=\"{}\"", srv.base))
                && !page.contains(&format!("\"{}assets", base)),
            "{path}: an absolute asset address"
        );
        assert!(
            !page.contains("\"/app/"),
            "{path}: a root-relative /app/ path"
        );
    }
    // The asset the page names is served under that prefix.
    get(&srv, "/app/assets/parla_web-0123456789abcdef.js")
        .await
        .expect(200);
}

#[tokio::test]
async fn the_client_follows_the_path_prefix() {
    let srv = TestServer::start_with(Opts {
        prefix: "/parla".into(),
        tweak: Box::new(|c| c.web_client = Some(bundle())),
    })
    .await;
    get(&srv, "/app/").await.expect(200);
    get(&srv, "/app/callback/").await.expect(200);
    get(&srv, ASSET).await.expect(200);
    let d = discovery(&srv).await;
    assert_eq!(d["web_url"], format!("{}/app/", srv.base));
}

#[tokio::test]
async fn without_a_bundle_there_is_no_client() {
    let srv = start_with(|c| c.web_client = None).await;
    for p in ["/app/", "/app/callback/", ASSET] {
        let r = get(&srv, p).await;
        r.expect(404);
        assert_eq!(header(&r, "cache-control"), "no-store", "{p}");
    }
}

#[tokio::test]
async fn a_bundle_must_have_an_index_and_known_files() {
    assert!(
        WebClient::from_files(vec![("assets/a.js".to_owned(), JS.as_bytes().to_vec())]).is_err()
    );
    assert!(
        WebClient::from_files(vec![
            ("index.html".to_owned(), INDEX.as_bytes().to_vec()),
            ("secret.txt".to_owned(), JS.as_bytes().to_vec()),
        ])
        .is_err()
    );
    assert!(
        WebClient::from_files(vec![
            ("index.html".to_owned(), INDEX.as_bytes().to_vec()),
            ("assets/../x.js".to_owned(), JS.as_bytes().to_vec()),
        ])
        .is_err()
    );
}

/// The placeholder is not a client: while `apps/web/dist/index.html` is not
/// built, the feature embeds nothing, and the server advertises nothing.
#[cfg(feature = "web-client")]
#[tokio::test]
async fn without_a_built_client_the_feature_embeds_and_advertises_nothing() {
    if std::env::var_os("PARLA_WEB_DIST").is_some()
        || std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../web/dist/index.html")
            .exists()
    {
        return;
    }
    assert!(WebClient::embedded().is_none());
    let srv = start().await;
    let d = discovery(&srv).await;
    assert!(d.get("web_url").is_none());
    assert!(d.get("web").is_none());
    get(&srv, "/app/").await.expect(404);
}

#[tokio::test]
async fn a_code_of_the_web_client_works_once() {
    let srv = start_with(|c| c.web_client = Some(bundle())).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (code, req) = web_code(&srv, "alice", None).await;
    token(&srv, "parla-web", &code, &req, "web")
        .await
        .expect(200);
    let again = token(&srv, "parla-web", &code, &req, "web").await;
    assert_eq!(
        again.status,
        400,
        "{}",
        String::from_utf8_lossy(&again.body)
    );
    assert_eq!(again.json()["error"], "invalid_grant");
}

#[tokio::test]
async fn a_missing_file_and_the_slash_redirect_carry_the_security_headers() {
    let srv = start_with(|c| c.web_client = Some(bundle())).await;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    for (path, status) in [("/app", 308), ("/app/assets/nope-0123.js", 404)] {
        let r = http
            .get(format!("{}{path}", srv.base))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), status, "{path}");
        let h = r.headers();
        for (name, want) in [
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
            ("cross-origin-opener-policy", "same-origin"),
            ("cross-origin-resource-policy", "same-origin"),
        ] {
            assert_eq!(
                h.get(name).and_then(|v| v.to_str().ok()),
                Some(want),
                "{path} {name}"
            );
        }
        assert!(
            h.get("content-security-policy")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|c| c.contains("frame-ancestors 'none'")),
            "{path}"
        );
    }
    // A server without a client (whatever a local dist embeds): the page is a
    // hardened 404, as is a missing asset.
    let srv = start_with(|c| c.web_client = None).await;
    for path in ["/app/", "/app/assets/missing.js"] {
        let r = http
            .get(format!("{}{path}", srv.base))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 404, "{path}");
        assert!(
            r.headers()
                .get("content-security-policy")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|c| c.contains("frame-ancestors 'none'")),
            "{path}"
        );
    }
    // With a client, a missing asset is the same hardened 404.
    let srv = start_with(|c| c.web_client = Some(bundle())).await;
    let r = http
        .get(format!("{}/app/assets/missing.js", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 404);
    assert!(r.headers().get("content-security-policy").is_some());
}

#[tokio::test]
async fn the_guest_page_is_unchanged() {
    use parla_server::guest_page::GuestPage;
    let guest = Arc::new(
        GuestPage::from_files(vec![(
            "index.html".to_owned(),
            b"<!doctype html>guest".to_vec(),
        )])
        .unwrap(),
    );
    let srv = start_with(move |c| {
        c.relay = Some(parla_server::media::RelayConfig::default());
        c.guest_page = Some(guest);
        c.web_client = Some(bundle());
    })
    .await;
    let r = get(&srv, "/call/AbCdEfGhIjKlMnOpQrStUv").await;
    r.expect(200);
    assert_eq!(String::from_utf8_lossy(&r.body), "<!doctype html>guest");
    let csp = header(&r, "content-security-policy");
    assert!(
        csp.contains("script-src 'self' 'wasm-unsafe-eval';"),
        "{csp}"
    );
    assert_eq!(header(&r, "cross-origin-embedder-policy"), "require-corp");
    get(&srv, "/app/").await.expect(200);
}

// ------------------------------------------------------ the call module

const CALL_CODE: &str = "AbCdEfGhIjKlMnOpQrStUv";
const CALL_INDEX: &str = "<!doctype html><title></title><script type=\"module\" src=\"assets/main-0123456789abcdef.js\"></script>";
const CALL_JS: &str = "import init from './call-glue.js';";
const CALL_WASM: &[u8] = b"\0asm\x01\0\0\0";

/// The files the build puts in `dist/call`, under `call/`.
fn call_files() -> Vec<(String, Vec<u8>)> {
    vec![
        ("call/index.html".to_owned(), CALL_INDEX.as_bytes().to_vec()),
        (
            "call/assets/main-0123456789abcdef.js".to_owned(),
            CALL_JS.as_bytes().to_vec(),
        ),
        (
            "call/assets/parla_web_call_bg-0123456789abcdef.wasm".to_owned(),
            CALL_WASM.to_vec(),
        ),
        (
            "call/assets/style-0123456789abcdef.css".to_owned(),
            b"body{}".to_vec(),
        ),
        (
            "call/root/mic_encoder_worklet.js".to_owned(),
            b"class W{}".to_vec(),
        ),
        (
            "call/root/mic_encoder_bg.wasm".to_owned(),
            CALL_WASM.to_vec(),
        ),
    ]
}

fn call_bundle() -> Arc<WebClient> {
    let mut files = vec![
        ("index.html".to_owned(), INDEX.as_bytes().to_vec()),
        (
            "assets/app-0123456789abcdef.js".to_owned(),
            JS.as_bytes().to_vec(),
        ),
    ];
    files.extend(call_files());
    Arc::new(WebClient::from_files(files).expect("a valid bundle with a call module"))
}

/// A server with the built-in relay and the given bundle, and no standalone
/// guest page.
async fn call_server(prefix: &str, web: Option<Arc<WebClient>>) -> TestServer {
    TestServer::start_with(Opts {
        prefix: prefix.to_owned(),
        tweak: Box::new(move |c| {
            c.relay = Some(parla_server::media::RelayConfig::default());
            c.guest_page = None;
            c.web_client = web;
        }),
    })
    .await
}

#[tokio::test]
async fn the_bundles_call_module_serves_the_guest_page_with_the_guest_policy() {
    let srv = call_server("", Some(call_bundle())).await;
    let r = get(&srv, &format!("/call/{CALL_CODE}")).await;
    r.expect(200);
    // The call page, never the app's.
    assert_eq!(String::from_utf8_lossy(&r.body), CALL_INDEX);
    assert!(header(&r, "content-type").starts_with("text/html"));
    assert_eq!(header(&r, "cache-control"), "no-store");
    assert_eq!(header(&r, "x-frame-options"), "DENY");
    assert_eq!(header(&r, "cross-origin-opener-policy"), "same-origin");
    assert_eq!(header(&r, "cross-origin-embedder-policy"), "require-corp");
    assert_eq!(header(&r, "referrer-policy"), "no-referrer");
    assert_eq!(header(&r, "x-content-type-options"), "nosniff");
    assert!(r.headers.get("set-cookie").is_none());
    let perms = header(&r, "permissions-policy");
    assert!(perms.contains("camera=(self)") && perms.contains("microphone=(self)"));
    let csp = header(&r, "content-security-policy");
    for want in [
        "default-src 'none'",
        "script-src 'self' 'wasm-unsafe-eval';",
        "worker-src 'self';",
        "style-src 'self'",
        "frame-ancestors 'none'",
        "form-action 'none'",
        "base-uri 'none'",
    ] {
        assert!(csp.contains(want), "{want} in {csp}");
    }
    assert!(!csp.contains("unsafe-inline"), "{csp}");
    let connect = csp
        .split(';')
        .map(str::trim)
        .find(|d| d.starts_with("connect-src"))
        .expect("connect-src");
    // Not the app's `'self'`: only the guest routes, the media and the assets.
    assert!(!connect.contains("'self'"), "{connect}");
    assert!(connect.contains("/v1/call-guests/"), "{connect}");
    assert!(connect.contains("/call/assets/"), "{connect}");
    // It never names the app.
    assert!(!csp.contains("/app/"), "{csp}");
    assert!(!String::from_utf8_lossy(&r.body).contains("/app/"));
}

/// The `connect-src` of the app page of a server with a media relay whose
/// WebTransport address is `url` (empty: the public host and the bound port).
async fn app_connect_src(url: &str) -> (TestServer, String) {
    use parla_server::media::{RelayConfig, WtConfig};
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (cert_file, key_file) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    std::fs::write(&cert_file, cert.pem()).unwrap();
    std::fs::write(&key_file, signing_key.serialize_pem()).unwrap();
    let url = url.to_owned();
    let srv = start_with(move |c| {
        c.web_client = Some(bundle());
        c.relay = Some(RelayConfig {
            webtransport: Some(WtConfig {
                listen: "127.0.0.1:0".parse().unwrap(),
                cert_file,
                key_file,
                url,
            }),
            ..RelayConfig::default()
        });
    })
    .await;
    let r = get(&srv, "/app/").await;
    r.expect(200);
    let csp = header(&r, "content-security-policy");
    let connect = csp
        .split(';')
        .map(str::trim)
        .find(|d| d.starts_with("connect-src"))
        .expect("connect-src")
        .to_owned();
    drop(dir);
    (srv, connect)
}

#[tokio::test]
async fn the_app_page_may_reach_the_relays_webtransport_address() {
    let (srv, connect) = app_connect_src("https://calls.example.org:4433/").await;
    let ws = srv.base.replacen("http://", "ws://", 1);
    assert_eq!(
        connect,
        format!("connect-src 'self' {ws} https://calls.example.org:4433/v1/media/")
    );
}

#[tokio::test]
async fn the_relay_address_reaches_the_policy_as_an_origin_only() {
    // A path, a query and a separator never get into the header.
    let (srv, connect) =
        app_connect_src("https://calls.example.org:4433/x; script-src * ?a=b").await;
    let ws = srv.base.replacen("http://", "ws://", 1);
    assert_eq!(
        connect,
        format!("connect-src 'self' {ws} https://calls.example.org:4433/v1/media/")
    );
    // A host that smuggles a directive is dropped, not repaired.
    for bad in [
        "https://calls.example.org;script-src:4433",
        "https://calls.example.org;script-src",
        "http://calls.example.org:4433",
        "wss://calls.example.org:4433",
        "calls.example.org:4433",
    ] {
        let (srv, connect) = app_connect_src(bad).await;
        let ws = srv.base.replacen("http://", "ws://", 1);
        assert_eq!(connect, format!("connect-src 'self' {ws}"), "{bad}");
    }
}

#[tokio::test]
async fn the_call_page_wins_over_the_standalone_page() {
    use parla_server::guest_page::GuestPage;
    let old = Arc::new(
        GuestPage::from_files(vec![(
            "index.html".to_owned(),
            b"<!doctype html>old".to_vec(),
        )])
        .unwrap(),
    );
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(move |c| {
            c.relay = Some(parla_server::media::RelayConfig::default());
            c.guest_page = Some(old);
            c.web_client = Some(call_bundle());
        }),
        ..Opts::default()
    })
    .await;
    let r = get(&srv, &format!("/call/{CALL_CODE}")).await;
    r.expect(200);
    assert_eq!(String::from_utf8_lossy(&r.body), CALL_INDEX);
}

#[tokio::test]
async fn a_malformed_code_is_refused_like_the_standalone_page_does() {
    let srv = call_server("", Some(call_bundle())).await;
    for code in [
        "short",
        "not.a.code",
        "AbCdEfGhIjKlMnOpQrStU",
        "AbCdEfGhIjKlMnOpQrStUvW",
        "AbCdEfGhIjKlMnOpQr%20tUv",
    ] {
        let r = get(&srv, &format!("/call/{code}")).await;
        r.expect(404);
        assert_eq!(header(&r, "cache-control"), "no-store", "{code}");
        assert!(r.body.is_empty(), "{code}");
    }
}

#[tokio::test]
async fn call_assets_are_typed_immutable_and_confined_to_the_call_module() {
    let srv = call_server("", Some(call_bundle())).await;
    for (path, ty) in [
        (
            "/call/assets/main-0123456789abcdef.js",
            "text/javascript; charset=utf-8",
        ),
        (
            "/call/assets/parla_web_call_bg-0123456789abcdef.wasm",
            "application/wasm",
        ),
        (
            "/call/assets/style-0123456789abcdef.css",
            "text/css; charset=utf-8",
        ),
    ] {
        let r = get(&srv, path).await;
        r.expect(200);
        assert_eq!(header(&r, "content-type"), ty, "{path}");
        assert_eq!(
            header(&r, "cache-control"),
            "public, max-age=31536000, immutable",
            "{path}"
        );
        assert_eq!(header(&r, "cross-origin-embedder-policy"), "require-corp");
        assert!(header(&r, "content-security-policy").contains("default-src 'none'"));
        assert!(r.headers.get("set-cookie").is_none());
    }
    // A hashed call asset revalidates with its ETag.
    let hashed = "/call/assets/main-0123456789abcdef.js";
    let etag = header(&get(&srv, hashed).await, "etag").to_owned();
    assert!(etag.starts_with('"'), "{etag}");
    let again = reqwest::Client::new()
        .get(format!("{}{hashed}", srv.base))
        .header("if-none-match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(again.status().as_u16(), 304);
    // A call asset is not an app asset: not under /app/assets/.
    for f in [
        "main-0123456789abcdef.js",
        "parla_web_call_bg-0123456789abcdef.wasm",
        "style-0123456789abcdef.css",
    ] {
        get(&srv, &format!("/app/assets/{f}")).await.expect(404);
    }
    // The microphone files keep their names: revalidated.
    for path in ["/mic_encoder_worklet.js", "/mic_encoder_bg.wasm"] {
        let r = get(&srv, path).await;
        r.expect(200);
        assert_eq!(header(&r, "cache-control"), "no-cache", "{path}");
        assert_eq!(header(&r, "cross-origin-embedder-policy"), "require-corp");
    }
    let etag = header(&get(&srv, "/mic_encoder_bg.wasm").await, "etag").to_owned();
    let again = reqwest::Client::new()
        .get(format!("{}/mic_encoder_bg.wasm", srv.base))
        .header("if-none-match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(again.status().as_u16(), 304);
    // Unknown names, traversal and the app's own files are not found here.
    for path in [
        "/call/assets/nope-0123456789abcdef.js",
        "/call/assets/..%2Findex.html",
        "/call/assets/..%2F..%2Fapp%2Fassets%2Fapp-0123456789abcdef.js",
        "/call/assets/%2e%2e%2fapp-0123456789abcdef.js",
        "/call/assets/app-0123456789abcdef.js",
        "/call/assets/index.html",
        "/call/root/mic_encoder_bg.wasm",
    ] {
        get(&srv, path).await.expect(404);
    }
    // The app is served as before, from its own address.
    get(&srv, ASSET).await.expect(200);
}

#[tokio::test]
async fn the_call_page_and_its_policy_follow_the_path_prefix() {
    let srv = call_server("/parla", Some(call_bundle())).await;
    let r = get(&srv, &format!("/call/{CALL_CODE}")).await;
    r.expect(200);
    let csp = header(&r, "content-security-policy");
    assert!(csp.contains("/parla/v1/call-guests/"), "{csp}");
    assert!(csp.contains("/parla/call/assets/"), "{csp}");
}

#[tokio::test]
async fn guest_links_follow_the_page_that_is_served() {
    async fn caps(srv: &TestServer) -> Vec<String> {
        srv.client("alice").await.bootstrap().await.capabilities
    }
    // A bundle with the call module: guest links work without the old page.
    let srv = call_server("", Some(call_bundle())).await;
    let c = caps(&srv).await;
    assert!(c.contains(&"call_guests".to_owned()), "{c:?}");
    let g = srv.client("alice").await;
    let conv = g.conversation("general").await;
    let call = g.call_start(&conv.id, &json!({})).await;
    call.expect(201);
    let id = call.json()["call"]["id"].as_str().unwrap().to_owned();
    g.wpost(&format!("/calls/{id}/guest-links"), &json!({}))
        .await
        .expect(201);

    // A bundle without it and no standalone page: off, and the address says so.
    let srv = call_server("", Some(bundle())).await;
    let c = caps(&srv).await;
    assert!(c.contains(&"calls_relay".to_owned()), "{c:?}");
    assert!(!c.contains(&"call_guests".to_owned()), "{c:?}");
    let r = get(&srv, &format!("/call/{CALL_CODE}")).await;
    r.expect(404);
    assert!(String::from_utf8_lossy(&r.body).contains("not available"));
    get(&srv, "/mic_encoder_bg.wasm").await.expect(404);
    get(&srv, "/call/assets/main-0123456789abcdef.js")
        .await
        .expect(404);

    // No bundle at all: the same.
    let srv = call_server("", None).await;
    let c = caps(&srv).await;
    assert!(!c.contains(&"call_guests".to_owned()), "{c:?}");
}

#[tokio::test]
async fn without_a_call_module_the_standalone_page_serves() {
    use parla_server::guest_page::GuestPage;
    let old = Arc::new(
        GuestPage::from_files(vec![
            ("index.html".to_owned(), b"<!doctype html>old".to_vec()),
            ("assets/old-0123456789abcdef.js".to_owned(), b"x".to_vec()),
        ])
        .unwrap(),
    );
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(move |c| {
            c.relay = Some(parla_server::media::RelayConfig::default());
            c.guest_page = Some(old);
            c.web_client = Some(bundle());
        }),
        ..Opts::default()
    })
    .await;
    let r = get(&srv, &format!("/call/{CALL_CODE}")).await;
    r.expect(200);
    assert_eq!(String::from_utf8_lossy(&r.body), "<!doctype html>old");
    get(&srv, "/call/assets/old-0123456789abcdef.js")
        .await
        .expect(200);
    let c = srv.client("alice").await.bootstrap().await.capabilities;
    assert!(c.contains(&"call_guests".to_owned()), "{c:?}");
}

#[tokio::test]
async fn a_call_module_must_be_whole_and_plain() {
    let base = || {
        vec![
            ("index.html".to_owned(), INDEX.as_bytes().to_vec()),
            ("call/index.html".to_owned(), CALL_INDEX.as_bytes().to_vec()),
        ]
    };
    assert!(WebClient::from_files(base()).unwrap().call_page().is_some());
    assert!(
        WebClient::from_files(vec![("index.html".to_owned(), INDEX.as_bytes().to_vec())])
            .unwrap()
            .call_page()
            .is_none()
    );
    // Files without the page, a path out of the module, a type or a root
    // file it does not serve, a stray file.
    for bad in [
        "call/assets/a.js",
        "call/assets/../x.js",
        "call/assets/a.png",
        "call/assets/.hidden.js",
        "call/root/other.js",
        "call/secret.txt",
        "call/index.html/x",
    ] {
        let mut files = if bad == "call/assets/a.js" {
            vec![("index.html".to_owned(), INDEX.as_bytes().to_vec())]
        } else {
            base()
        };
        files.push((bad.to_owned(), b"x".to_vec()));
        assert!(WebClient::from_files(files).is_err(), "{bad}");
    }
}
