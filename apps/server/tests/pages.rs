//! The server-rendered pages: headers, cookies, no script, and the
//! rule that no secret reaches the log.

use test_support as common;

use std::sync::{Arc, Mutex};

use common::auth::*;
use parla_server::auth::CapturingMailer;
use parla_server::auth::totp::{base32_decode, code_at, step_of};
use serde_json::json;

async fn sign_in_page(srv: &common::http::TestServer) -> Page {
    Browser::new(srv).get(&authorize_path(&auth_req())).await
}

#[tokio::test]
async fn pages_send_a_strict_policy_and_no_script() {
    let srv = start().await;
    let mut b = Browser::new(&srv);
    let mut p = b.get(&authorize_path(&auth_req())).await;
    assert_eq!(p.status, 200);
    let csp = p.header("content-security-policy");
    assert!(csp.contains("default-src 'none'"), "{csp}");
    assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
    assert!(csp.contains("style-src 'sha256-"), "{csp}");
    // The sign-in page alone carries the one same-origin passkey script
    // (loopback is a secure context); the rest of this test looks at what
    // is left once that element is taken out.
    assert!(csp.contains("script-src 'self'"), "{csp}");
    assert!(csp.contains("connect-src 'self'"), "{csp}");
    let tag = "<script src=\"/static/passkey.js\"></script>";
    assert_eq!(p.body.matches("<script").count(), 1);
    p.body = p.body.replace(tag, "");
    assert!(!csp.contains("unsafe-inline"), "{csp}");
    assert_eq!(p.header("referrer-policy"), "same-origin");
    assert_eq!(p.header("x-content-type-options"), "nosniff");
    assert_eq!(p.header("x-frame-options"), "DENY");
    assert_eq!(p.header("cache-control"), "no-store");
    assert!(p.header("content-type").starts_with("text/html"));
    let body = p.body.to_lowercase();
    assert!(!body.contains("<script"), "no script elements");
    assert!(!body.contains("onclick=") && !body.contains("onsubmit=") && !body.contains("onload="));
    assert!(!body.contains("src="), "no external assets");
    assert!(
        !body.contains("http://") && !body.contains("https://"),
        "no absolute links"
    );
    assert!(!body.contains("<link"), "no stylesheets to fetch");
    assert!(body.contains("prefers-color-scheme:dark"));
    assert!(body.contains("color-scheme:light dark"));
    // The style block is exactly the one the policy allows.
    use parla_server::auth::tokens::{b64url, sha256_hex};
    let start = body.find("<style>").unwrap() + 7;
    let end = body.find("</style>").unwrap();
    let css = &p.body[start..end];
    let digest: Vec<u8> = (0..32)
        .map(|i| u8::from_str_radix(&sha256_hex(css)[2 * i..2 * i + 2], 16).unwrap())
        .collect();
    let mut std64 = b64url(&digest).replace('-', "+").replace('_', "/");
    while !std64.len().is_multiple_of(4) {
        std64.push('=');
    }
    assert!(csp.contains(&format!("'sha256-{std64}'")), "{csp}");
}

#[tokio::test]
async fn the_session_cookie_is_host_only_http_only_and_lax() {
    let srv = start().await;
    let p = sign_in_page(&srv).await;
    let c = p.header("set-cookie");
    assert!(c.starts_with("parla_sid="), "{c}");
    assert!(c.contains("HttpOnly"));
    assert!(c.contains("SameSite=Lax"));
    assert!(c.contains("Path=/"));
    assert!(!c.contains("Domain"));
    // Loopback http: Secure is waived.
    assert!(!c.contains("Secure"), "{c}");
    // A public https address gets Secure.
    let srv = start_with(|c| c.public_url = "https://chat.example.org/parla".into()).await;
    let r = reqwest::Client::new()
        .get(format!("{}{}", srv.base, authorize_path(&auth_req())))
        .send()
        .await
        .unwrap();
    let c = r.headers()["set-cookie"].to_str().unwrap().to_owned();
    assert!(c.contains("; Secure"), "{c}");
    assert!(c.contains("Path=/parla"), "{c}");
}

#[tokio::test]
async fn pages_under_a_path_prefix_post_back_to_the_prefix() {
    let srv = common::http::TestServer::start_with(common::http::Opts {
        prefix: "/parla".into(),
        tweak: Box::new(|c| {
            fast(c);
        }),
    })
    .await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let p = Browser::new(&srv).get(&authorize_path(&auth_req())).await;
    assert!(p.body.contains("action=\"/parla/signin\""), "{}", p.body);
    let s = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    s.raw(&srv).get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn a_signed_in_browser_gets_a_continue_page() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let req = auth_req();
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&req)).await;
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
    let first = b.follow(&p.location()).await;
    assert!(first.body.contains("Continue"));
    // A second authorisation in the same browser skips the password.
    let again = b.get(&authorize_path(&auth_req())).await;
    assert_eq!(again.status, 200);
    assert!(again.body.contains("Signed in as"), "{}", again.body);
    assert!(!again.body.contains("name=\"password\""));
    // "Use another account" returns to the password form for the same request.
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &again.csrf()), ("action", "switch")],
        )
        .await;
    assert!(p.body.contains("name=\"password\""));
}

#[tokio::test]
async fn the_continue_step_is_single_use() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let req = auth_req();
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&req)).await;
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
    let csrf = page.csrf();
    assert_eq!(
        b.post("/oauth/continue", &[("csrf", &csrf), ("action", "allow")])
            .await
            .status,
        303
    );
    // The request was spent; posting it again does not mint another code.
    assert_eq!(
        b.post("/oauth/continue", &[("csrf", &csrf), ("action", "allow")])
            .await
            .status,
        400
    );
    assert_eq!(b.get("/oauth/continue").await.status, 400);
}

/// A capturing log: security events and console announcements.
fn capture(srv: &common::http::TestServer) -> Arc<Mutex<Vec<String>>> {
    let lines = Arc::new(Mutex::new(vec![]));
    let (a, b) = (lines.clone(), lines.clone());
    srv.state
        .auth
        .set_log_sink(move |l| a.lock().unwrap().push(l.to_owned()));
    srv.state
        .auth
        .set_console(move |l| b.lock().unwrap().push(l.to_owned()));
    lines
}

#[tokio::test]
async fn no_secret_reaches_the_log() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let lines = capture(&srv);
    let mailer = Arc::new(CapturingMailer::default());
    srv.state.auth.set_mailer(mailer.clone());
    let pw = "very secret passphrase";
    let new_pw = "another secret passphrase";
    give_password(&srv, "alice", pw);
    let mut secrets: Vec<String> = vec![pw.into(), new_pw.into(), "wrong secret guess".into()];

    // Sign in, with a wrong attempt first.
    let req = auth_req();
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&req)).await;
    b.post(
        "/signin",
        &[
            ("csrf", &p.csrf()),
            ("identifier", "alice"),
            ("password", "wrong secret guess"),
        ],
    )
    .await;
    b.post(
        "/signin",
        &[
            ("csrf", &p.csrf()),
            ("identifier", "ghost-user-name"),
            ("password", "wrong secret guess"),
        ],
    )
    .await;
    secrets.push("ghost-user-name".into());
    secrets.push(b.cookie.clone().unwrap());
    let q = browser_to_redirect(&srv, "alice", pw, None, &req).await;
    secrets.push(q["code"].clone());
    secrets.push(req.pkce.verifier.clone());
    let s = Signed::from(&exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await);
    secrets.push(s.access.clone());
    secrets.push(s.refresh.clone());
    let c = s.raw(&srv);

    // Second factor.
    let r = c
        .post_json("/v1/me/totp", &json!({ "password": pw }))
        .await
        .expect(200)
        .json();
    let secret_b32 = r["secret"].as_str().unwrap().to_owned();
    secrets.push(secret_b32.clone());
    let secret = base32_decode(&secret_b32).unwrap();
    let step = step_of(clk.now_us() / 1_000_000);
    let code = code_at(&secret, step);
    secrets.push(code.clone());
    let rc = c
        .post_json("/v1/me/totp/confirm", &json!({ "code": code }))
        .await
        .expect(200)
        .json();
    for rc in rc["recovery_codes"].as_array().unwrap() {
        secrets.push(rc.as_str().unwrap().to_owned());
    }

    // Reply, refresh, password change, invite, reset.
    let s2 = Signed::from(&refresh(&srv, &s.refresh).await);
    secrets.push(s2.access.clone());
    secrets.push(s2.refresh.clone());
    refresh(&srv, &s.refresh).await; // reuse: revokes
    let s3 = sign_in_mfa(
        &srv,
        "alice",
        pw,
        Some(rc["recovery_codes"][0].as_str().unwrap()),
    )
    .await;
    secrets.push(s3.access.clone());
    s3.raw(&srv)
        .post_json(
            "/v1/me/password",
            &json!({ "current_password": pw, "new_password": new_pw }),
        )
        .await
        .expect(204);
    let alice = common::http::Client::new(&srv.base, "tok-alice").await;
    let inv = alice
        .post_json(
            &alice.wpath("/admin/invites"),
            &json!({ "email": "friend@example.org" }),
        )
        .await
        .expect(201)
        .json();
    let token = inv["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    secrets.push(token);
    secrets.push("friend@example.org".into());
    let mut b = Browser::new(&srv);
    let p = b.get("/reset").await;
    b.post(
        "/reset",
        &[("csrf", &p.csrf()), ("email", "alice@example.org")],
    )
    .await;
    let mail = mailer.take();
    let reset = mail.iter().find(|m| m.body.contains("/reset/")).unwrap();
    secrets.push(
        reset
            .body
            .split("/reset/")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned(),
    );
    secrets.push("alice@example.org".into());

    let log = lines.lock().unwrap().join("\n");
    assert!(log.contains("event=sign_in "), "events are logged: {log}");
    assert!(log.contains("event=sign_in_failed"));
    assert!(log.contains("event=refresh_reuse"));
    assert!(log.contains("event=password_changed"));
    for s in secrets {
        assert!(s.len() >= 6);
        assert!(!log.contains(&s), "the log contains a secret: {s}");
    }
    // Entries name ids, not accounts.
    assert!(log.contains("user=u_"));
    assert!(!log.contains("alice"));
}

// ------------------------------------------------- opener isolation (F-6)

/// Fetch Metadata of a top-level navigation; `user` adds `Sec-Fetch-User`.
fn nav(site: &'static str, user: bool) -> Vec<(&'static str, &'static str)> {
    let mut h = vec![
        ("sec-fetch-site", site),
        ("sec-fetch-mode", "navigate"),
        ("sec-fetch-dest", "document"),
    ];
    if user {
        h.push(("sec-fetch-user", "?1"));
    }
    h
}

/// The account pages: sign-in, setup, reset, sign-up and passkeys.
fn account_paths() -> Vec<String> {
    vec![
        authorize_path(&auth_req()),
        "/setup".into(),
        "/reset".into(),
        "/signup".into(),
        "/security/passkeys".into(),
    ]
}

#[tokio::test]
async fn account_pages_cut_their_opener_and_deny_framing() {
    let srv = start().await;
    for path in account_paths() {
        let p = Browser::new(&srv).get(&path).await;
        // `same-origin` would match the guest page's own policy and keep the
        // two in one browsing context group; this value never does.
        assert_eq!(
            p.header("cross-origin-opener-policy"),
            "noopener-allow-popups",
            "{path}"
        );
        assert_eq!(p.header("x-frame-options"), "DENY", "{path}");
        assert!(
            p.header("content-security-policy")
                .contains("frame-ancestors 'none'"),
            "{path}"
        );
        // Same-origin referrers, so navigations between the pages carry one
        // and form posts carry their Origin (`no-referrer` makes it `null`).
        assert_eq!(p.header("referrer-policy"), "same-origin", "{path}");
        assert!(
            !p.body.contains("content=\"no-referrer\""),
            "{path}: {}",
            p.body
        );
    }
}

#[tokio::test]
async fn an_account_page_opened_by_script_from_this_site_is_refused() {
    let srv = start().await;
    for path in account_paths() {
        // `window.open()` or `location` from a script of this origin without
        // a user activation, from a page that sends no referrer (the guest
        // page): same-origin, no `Sec-Fetch-User`, no `Referer`.
        let mut b = Browser::new(&srv);
        b.with_headers(&nav("same-origin", false));
        let p = b.get(&path).await;
        assert_eq!(p.status, 403, "{path}");
        assert!(
            p.body.contains("Open this page directly"),
            "{path}: {}",
            p.body
        );
        assert!(p.header("set-cookie").is_empty(), "{path}");
        assert_eq!(
            p.header("cross-origin-opener-policy"),
            "noopener-allow-popups"
        );
        assert_eq!(p.header("x-frame-options"), "DENY");
        // The same with a referrer under the guest page.
        let guest = format!("{}/call/AAAAAAAAAAAAAAAAAAAAAA", b.origin());
        let mut h = nav("same-origin", true);
        h.push(("referer", &guest));
        let mut b = Browser::new(&srv);
        b.with_headers(&h);
        assert_eq!(b.get(&path).await.status, 403, "{path} from the guest page");
        // Framed, or embedded: never.
        let mut b = Browser::new(&srv);
        b.with_headers(&[
            ("sec-fetch-site", "same-origin"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "iframe"),
            ("sec-fetch-user", "?1"),
        ]);
        assert_eq!(b.get(&path).await.status, 403, "{path} in a frame");
    }
}

#[tokio::test]
async fn user_navigations_and_direct_visits_reach_the_account_pages() {
    let srv = start().await;
    for path in account_paths() {
        let origin = Browser::new(&srv).origin().to_owned();
        let from_signin = format!("{origin}/oauth/authorize?x=1");
        let cases: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("typed or bookmarked", nav("none", true)),
            ("opened by the app", nav("none", false)),
            ("a click on this site", nav("same-origin", true)),
            ("a link from another site", nav("cross-site", true)),
            ("a script elsewhere", nav("cross-site", false)),
            ("a browser without Fetch Metadata", vec![]),
            ("Safari (no Sec-Fetch-User) from another account page", {
                let mut h = nav("same-origin", false);
                h.push(("referer", &from_signin));
                h
            }),
        ];
        // The status without any of these headers (`/signup` is closed here).
        let plain = Browser::new(&srv).get(&path).await.status;
        for (what, h) in cases {
            let mut b = Browser::new(&srv);
            b.with_headers(&h);
            let p = b.get(&path).await;
            assert_eq!(p.status, plain, "{path}: {what}: {}", p.body);
            assert!(
                !p.body.contains("Open this page directly"),
                "{path}: {what}"
            );
        }
    }
}

#[tokio::test]
async fn a_whole_sign_in_with_browser_headers_works() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let mut b = Browser::new(&srv);
    b.with_headers(&nav("none", false));
    let p = b.get(&authorize_path(&auth_req())).await;
    assert_eq!(p.status, 200);
    // The form post: a user activation, the page's origin and its referrer.
    let origin = b.origin().to_owned();
    let referer = format!("{origin}/oauth/authorize");
    let mut h = nav("same-origin", true);
    h.extend([("origin", origin.as_str()), ("referer", referer.as_str())]);
    b.with_headers(&h);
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
    assert_eq!(p.status, 303, "{}", p.body);
    // The redirect keeps the activation and the referrer.
    let first = b.follow(&p.location()).await;
    assert!(first.body.contains("Continue"), "{}", first.body);
}

#[tokio::test]
async fn form_posts_from_another_origin_are_refused() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let csrf = p.csrf();
    let fields = [
        ("csrf", csrf.as_str()),
        ("identifier", "alice"),
        ("password", GOOD_PASSWORD),
    ];
    for (what, h) in [
        ("another origin", vec![("origin", "https://evil.example")]),
        (
            "a null origin from another site",
            vec![("origin", "null"), ("sec-fetch-site", "cross-site")],
        ),
        ("a sibling site", vec![("sec-fetch-site", "same-site")]),
    ] {
        b.with_headers(&h);
        let p = b.post("/signin", &fields).await;
        assert_eq!(p.status, 403, "{what}");
        assert!(p.header("set-cookie").is_empty(), "{what}");
    }
    // A post without an Origin (an old browser, or a native client) still
    // passes on its CSRF token.
    b.with_headers(&[]);
    assert_eq!(b.post("/signin", &fields).await.status, 303);
}
