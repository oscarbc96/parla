//! Helpers of the sign-in tests: a browser that follows redirects by hand,
//! PKCE, and the full authorisation code flow as a native client does it.
#![allow(dead_code, clippy::missing_panics_doc)]

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde_json::Value;
use server_http::Config;
use server_http::auth::{ArgonParams, tokens};
use server_http::store::{ManualClock, sql};

use super::convs_people::T0;
use super::http::{Client, Opts, Resp, TestServer};

pub const REDIRECT: &str = "http://127.0.0.1:43111/callback";
pub const GOOD_PASSWORD: &str = "correct horse battery";

pub fn cheap() -> ArgonParams {
    ArgonParams {
        memory_kib: 8,
        iterations: 1,
        lanes: 1,
    }
}

pub fn fast(cfg: &mut Config) {
    cfg.auth.argon = cheap();
}

/// The demo organisation with dev tokens and cheap password hashing.
pub async fn start() -> TestServer {
    start_with(|_| {}).await
}

pub async fn start_with(f: impl FnOnce(&mut Config) + Send + 'static) -> TestServer {
    TestServer::start_full(
        Opts {
            prefix: String::new(),
            tweak: Box::new(move |c| {
                fast(c);
                f(c);
            }),
        },
        None,
    )
    .await
}

pub async fn start_clocked(
    clock: Arc<ManualClock>,
    f: impl FnOnce(&mut Config) + Send + 'static,
) -> TestServer {
    TestServer::start_full(
        Opts {
            prefix: String::new(),
            tweak: Box::new(move |c| {
                fast(c);
                f(c);
            }),
        },
        Some(clock),
    )
    .await
}

pub fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(T0))
}

/// An empty database: no dev tokens, no demo data, a fixed setup token.
pub async fn start_empty(f: impl FnOnce(&mut Config) + Send + 'static) -> TestServer {
    start_with(move |c| {
        c.dev_tokens.clear();
        c.seed_demo = false;
        c.auth.setup_token = Some("setup-token-for-tests".into());
        f(c);
    })
    .await
}

pub fn user_id(srv: &TestServer, login: &str) -> String {
    let s = srv.storage();
    sql(&*s)
        .find_user_by_login(login)
        .unwrap()
        .unwrap_or_else(|| panic!("no user {login}"))
        .id
}

/// Gives a seeded user a password.
pub fn give_password(srv: &TestServer, login: &str, pw: &str) {
    let phc = server_http::auth::password::hash(&cheap(), pw).unwrap();
    let s = srv.storage();
    let id = user_id(srv, login);
    sql(&*s).set_credential(&id, "password", &phc).unwrap();
}

// ---------------------------------------------------------------- PKCE

#[derive(Clone)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

pub fn pkce() -> Pkce {
    let verifier = tokens::random_token(32);
    Pkce {
        challenge: tokens::sha256_b64url(&verifier),
        verifier,
    }
}

#[derive(Clone)]
pub struct AuthReq {
    pub redirect: String,
    pub state: String,
    pub pkce: Pkce,
    pub scope: String,
}

pub fn auth_req() -> AuthReq {
    AuthReq {
        redirect: REDIRECT.into(),
        state: tokens::random_token(12),
        pkce: pkce(),
        scope: "chat admin".into(),
    }
}

pub fn authorize_path(r: &AuthReq) -> String {
    let q = serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", "parla-desktop"),
        ("redirect_uri", r.redirect.as_str()),
        ("state", r.state.as_str()),
        ("code_challenge", r.pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("scope", r.scope.as_str()),
    ])
    .unwrap();
    format!("/oauth/authorize?{q}")
}

pub fn query_of(location: &str) -> HashMap<String, String> {
    let q = location.split_once('?').map_or("", |(_, q)| q);
    serde_urlencoded::from_str(q).unwrap_or_default()
}

// ---------------------------------------------------------------- browser

pub struct Page {
    pub status: u16,
    pub headers: reqwest::header::HeaderMap,
    pub body: String,
}

impl Page {
    pub fn location(&self) -> String {
        self.headers
            .get("location")
            .unwrap_or_else(|| panic!("no Location ({}): {}", self.status, self.body))
            .to_str()
            .unwrap()
            .to_owned()
    }

    pub fn header(&self, name: &str) -> String {
        self.headers
            .get(name)
            .map(|v| v.to_str().unwrap().to_owned())
            .unwrap_or_default()
    }

    pub fn csrf(&self) -> String {
        let key = "name=\"csrf\" value=\"";
        let i = self
            .body
            .find(key)
            .unwrap_or_else(|| panic!("no csrf field in ({}): {}", self.status, self.body))
            + key.len();
        self.body[i..i + self.body[i..].find('"').unwrap()].to_owned()
    }

    /// The body with the per-session CSRF token blanked, for comparisons.
    pub fn normalised(&self) -> String {
        match self.body.find("name=\"csrf\" value=\"") {
            Some(i) => {
                let s = i + "name=\"csrf\" value=\"".len();
                let e = s + self.body[s..].find('"').unwrap();
                format!("{}{}", &self.body[..s], &self.body[e..])
            }
            None => self.body.clone(),
        }
    }
}

pub struct Browser {
    http: reqwest::Client,
    pub base: String,
    origin: String,
    pub cookie: Option<String>,
    /// The `req` field of the last consent form seen (the page binds the
    /// form to its authorisation request); sent with `/oauth/continue`.
    last_req: Option<String>,
    accept_language: Option<String>,
    /// Headers sent with every request from now on (as a browser adds its
    /// Fetch Metadata and Origin headers).
    extra: Vec<(String, String)>,
}

impl Browser {
    /// Sends these headers with every request from now on (replacing the
    /// ones set before).
    pub fn with_headers(&mut self, h: &[(&str, &str)]) {
        self.extra = h
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
    }

    /// The origin of the server (`http://host:port`).
    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// Sends `Accept-Language: lang` from now on.
    pub fn accept_language(&mut self, lang: &str) {
        self.accept_language = Some(lang.to_owned());
    }

    pub fn new(srv: &TestServer) -> Self {
        let origin = {
            let rest = srv.base.strip_prefix("http://").unwrap();
            format!("http://{}", rest.split('/').next().unwrap())
        };
        Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            base: srv.base.clone(),
            origin,
            cookie: None,
            last_req: None,
            accept_language: None,
            extra: Vec::new(),
        }
    }

    async fn send(&mut self, rb: reqwest::RequestBuilder) -> Page {
        let rb = self
            .extra
            .iter()
            .fold(rb, |rb, (k, v)| rb.header(k.as_str(), v.as_str()));
        let rb = match &self.cookie {
            Some(c) => rb.header("cookie", format!("parla_sid={c}")),
            None => rb,
        };
        let rb = match &self.accept_language {
            Some(l) => rb.header("accept-language", l.as_str()),
            None => rb,
        };
        let r = rb.send().await.expect("request");
        let status = r.status().as_u16();
        let headers = r.headers().clone();
        for v in headers.get_all("set-cookie") {
            let v = v.to_str().unwrap();
            if let Some(rest) = v.strip_prefix("parla_sid=") {
                self.cookie = Some(rest.split(';').next().unwrap().to_owned());
            }
        }
        let body = r.text().await.unwrap_or_default();
        if let Some(i) = body.find("name=\"req\" value=\"") {
            let s = i + "name=\"req\" value=\"".len();
            self.last_req = body[s..].find('"').map(|e| body[s..s + e].to_owned());
        }
        Page {
            status,
            headers,
            body,
        }
    }

    /// `path` is relative to the server's base URL.
    pub async fn get(&mut self, path: &str) -> Page {
        let rb = self.http.get(format!("{}{path}", self.base));
        self.send(rb).await
    }

    /// Follows a `Location` header value (an absolute path or URL).
    pub async fn follow(&mut self, location: &str) -> Page {
        let url = if location.starts_with("http") {
            location.to_owned()
        } else {
            format!("{}{location}", self.origin)
        };
        let rb = self.http.get(url);
        self.send(rb).await
    }

    pub async fn post(&mut self, path: &str, fields: &[(&str, &str)]) -> Page {
        let mut fields = fields.to_vec();
        let req = self.last_req.clone().unwrap_or_default();
        if path.ends_with("/oauth/continue") && !fields.iter().any(|(k, _)| *k == "req") {
            fields.push(("req", req.as_str()));
        }
        let fields = fields.as_slice();
        let rb = self
            .http
            .post(format!("{}{path}", self.base))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(serde_urlencoded::to_string(fields).unwrap());
        self.send(rb).await
    }
}

// ---------------------------------------------------------------- native client

/// A raw form POST to an absolute path of the server (no browser state).
pub async fn form_post(srv: &TestServer, path: &str, fields: &[(&str, &str)]) -> Resp {
    let r = reqwest::Client::new()
        .post(format!("{}{path}", srv.base))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(serde_urlencoded::to_string(fields).unwrap())
        .send()
        .await
        .expect("request");
    Resp {
        status: r.status().as_u16(),
        headers: r.headers().clone(),
        body: r.bytes().await.unwrap().to_vec(),
    }
}

pub async fn exchange(srv: &TestServer, code: &str, verifier: &str, redirect: &str) -> Resp {
    form_post(
        srv,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", "parla-desktop"),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect),
            ("device_name", "Test laptop"),
            ("device_kind", "desktop"),
        ],
    )
    .await
}

pub async fn refresh(srv: &TestServer, refresh_token: &str) -> Resp {
    form_post(
        srv,
        "/oauth/token",
        &[
            ("grant_type", "refresh_token"),
            ("client_id", "parla-desktop"),
            ("refresh_token", refresh_token),
        ],
    )
    .await
}

#[derive(Clone, Debug)]
pub struct Signed {
    pub access: String,
    pub refresh: String,
    pub device_id: String,
    pub user_id: String,
    pub scope: String,
}

impl Signed {
    pub fn from(r: &Resp) -> Self {
        assert_eq!(
            r.status,
            200,
            "token response: {}",
            String::from_utf8_lossy(&r.body)
        );
        let v: Value = r.json();
        let s = |k: &str| v[k].as_str().unwrap().to_owned();
        Self {
            access: s("access_token"),
            refresh: s("refresh_token"),
            device_id: s("device_id"),
            user_id: s("user_id"),
            scope: s("scope"),
        }
    }

    pub async fn client(&self, srv: &TestServer) -> Client {
        Client::new(&srv.base, &self.access).await
    }

    pub fn raw(&self, srv: &TestServer) -> Client {
        Client::raw(&srv.base, &self.access)
    }
}

/// A session of `login` with the `chat` scope only, as a browser gets,
/// whatever the role.
pub async fn chat_session(srv: &TestServer, login: &str) -> Client {
    give_password(srv, login, GOOD_PASSWORD);
    let mut req = auth_req();
    req.scope = "chat".into();
    let q = browser_to_redirect(srv, login, GOOD_PASSWORD, None, &req).await;
    let r = exchange(srv, &q["code"], &req.pkce.verifier, &req.redirect).await;
    let s = Signed::from(&r);
    assert_eq!(s.scope, "chat");
    s.client(srv).await
}

/// Drives the browser from `/oauth/authorize` to the redirect and returns it
/// as `(code, state, iss)` query values (the whole query map).
pub async fn browser_to_redirect(
    srv: &TestServer,
    login: &str,
    password: &str,
    second_factor: Option<&str>,
    req: &AuthReq,
) -> HashMap<String, String> {
    let mut b = Browser::new(srv);
    let p = b.get(&authorize_path(req)).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", login),
                ("password", password),
            ],
        )
        .await;
    let p = if let Some(code) = second_factor {
        assert_eq!(p.status, 200, "expected the second factor page: {}", p.body);
        assert!(p.body.contains("name=\"code\""));
        b.post("/signin/code", &[("csrf", &p.csrf()), ("code", code)])
            .await
    } else {
        p
    };
    assert_eq!(p.status, 303, "{}", p.body);
    let p = b.follow(&p.location()).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &p.csrf()), ("action", "allow")],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let loc = p.location();
    assert!(loc.starts_with(&req.redirect), "{loc}");
    query_of(&loc)
}

/// The whole flow: browser sign-in, redirect checks, code exchange.
pub async fn sign_in(srv: &TestServer, login: &str, password: &str) -> Signed {
    sign_in_mfa(srv, login, password, None).await
}

pub async fn sign_in_mfa(
    srv: &TestServer,
    login: &str,
    password: &str,
    second_factor: Option<&str>,
) -> Signed {
    let req = auth_req();
    let q = browser_to_redirect(srv, login, password, second_factor, &req).await;
    assert_eq!(q["state"], req.state);
    assert_eq!(q["iss"], srv.base);
    Signed::from(&exchange(srv, &q["code"], &req.pkce.verifier, &req.redirect).await)
}

/// [`sign_in`] naming the device.
pub async fn sign_in_named(srv: &TestServer, login: &str, password: &str, device: &str) -> Signed {
    let req = auth_req();
    let q = browser_to_redirect(srv, login, password, None, &req).await;
    Signed::from(
        &form_post(
            srv,
            "/oauth/token",
            &[
                ("grant_type", "authorization_code"),
                ("client_id", "parla-desktop"),
                ("code", &q["code"]),
                ("code_verifier", &req.pkce.verifier),
                ("redirect_uri", &req.redirect),
                ("device_name", device),
                ("device_kind", "desktop"),
            ],
        )
        .await,
    )
}

impl Browser {
    /// A browser for a server at `base` that is not a [`TestServer`] (a child
    /// process, for example).
    pub fn at(base: &str) -> Self {
        let origin = {
            let rest = base.strip_prefix("http://").unwrap();
            format!("http://{}", rest.split('/').next().unwrap())
        };
        Self {
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            base: base.to_owned(),
            origin,
            cookie: None,
            last_req: None,
            accept_language: None,
            extra: Vec::new(),
        }
    }
}

impl Browser {
    /// A browser that talks through `http` (a client with its own address
    /// overrides, for example) to the server at `base`.
    pub fn using(http: reqwest::Client, base: &str) -> Self {
        let origin = {
            let rest = base.strip_prefix("http://").unwrap();
            format!("http://{}", rest.split('/').next().unwrap())
        };
        Self {
            http,
            base: base.to_owned(),
            origin,
            cookie: None,
            last_req: None,
            accept_language: None,
            extra: Vec::new(),
        }
    }
}

pub fn host(srv: &TestServer) -> String {
    srv.base
        .strip_prefix("http://")
        .unwrap()
        .split(':')
        .next()
        .unwrap()
        .to_owned()
}

pub fn dec(v: &Value, k: &str) -> Vec<u8> {
    B64.decode(v[k].as_str().unwrap()).unwrap()
}
