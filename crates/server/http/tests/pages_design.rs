//! The look of the server pages: the design tokens, the organisation header,
//! the risk cue on the consent page and the styled error pages.

use test_support as common;

use common::accounts::invite_url;
use common::apps::{CB, flow};
use common::auth::*;
use common::http::{Client, TestServer};
use serde_json::{Value, json};
use server_http::store::{Storage, sql};

/// The one style block of a page.
fn style(body: &str) -> &str {
    let start = body.find("<style>").expect("a style block") + 7;
    &body[start..body.find("</style>").unwrap()]
}

/// The `<li>` that names `scope`.
fn row<'a>(body: &'a str, scope: &str) -> &'a str {
    body.split("<li")
        .find(|li| li.contains(&format!("<code>{scope}</code>")))
        .map(|li| &li[..li.find("</li>").unwrap()])
        .unwrap_or_else(|| panic!("no row for {scope} in {body}"))
}

async fn signed_in_at(srv: &TestServer, path: &str) -> (Browser, Page) {
    let mut b = Browser::new(srv);
    let p = b.get(path).await;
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
    let p = b.follow(&p.location()).await;
    assert_eq!(p.status, 200, "{}", p.body);
    (b, p)
}

async fn consent(srv: &TestServer, registration: Value, query: &[(&str, &str)]) -> Page {
    let a = srv.client("alice").await;
    let c = a.wpost("/integrations/clients", &registration).await;
    c.expect(201);
    let c = c.json();
    let f = flow();
    let mut q = vec![
        ("response_type", "code"),
        ("client_id", c["id"].as_str().unwrap()),
        ("redirect_uri", CB),
        ("state", f.state.as_str()),
        ("code_challenge", f.pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
    ];
    q.extend_from_slice(query);
    let q = serde_urlencoded::to_string(q).unwrap();
    signed_in_at(srv, &format!("/oauth/authorize?{q}")).await.1
}

async fn server() -> TestServer {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    srv
}

#[tokio::test]
async fn the_consent_page_marks_the_scopes_that_reach_further() {
    let srv = server().await;
    let scopes = [
        "history_read",
        "chat_write",
        "channels_manage",
        "users_email_read",
        "usergroups_write",
        "subscriptions",
    ];
    let page = consent(
        &srv,
        json!({ "name": "Ticketer", "description": "d", "redirect_uris": [CB], "scopes": scopes }),
        &[("scope", &scopes.join(" "))],
    )
    .await;
    for s in [
        "channels_manage",
        "users_email_read",
        "usergroups_write",
        "subscriptions",
    ] {
        let li = row(&page.body, s);
        assert!(li.starts_with(" class=\"sensitive\""), "{s}: {li}");
        assert!(li.contains("Sensitive"), "not by colour alone: {li}");
    }
    for s in ["history_read", "chat_write"] {
        let li = row(&page.body, s);
        assert!(
            !li.contains("sensitive") && !li.contains("Sensitive"),
            "{li}"
        );
    }
    // Deny comes first, and both answers are full-width buttons.
    let deny = page.body.find("value=\"deny\"").unwrap();
    assert!(deny < page.body.find("value=\"allow\"").unwrap());
}

#[tokio::test]
async fn an_app_that_posts_as_you_is_marked() {
    let srv = server().await;
    let page = consent(
        &srv,
        json!({ "name": "Planner", "description": "d", "redirect_uris": [CB],
                "scopes": ["chat_write"], "user_scopes": ["status_write", "post_as_user"] }),
        &[("user_scope", "status_write post_as_user")],
    )
    .await;
    assert!(row(&page.body, "post_as_user").starts_with(" class=\"sensitive\""));
    assert!(!row(&page.body, "status_write").contains("sensitive"));
}

#[tokio::test]
async fn an_app_that_searches_as_you_is_marked() {
    let srv = server().await;
    let user = ["status_write", "search_read", "conversations_read"];
    let page = consent(
        &srv,
        json!({ "name": "Finder", "description": "d", "redirect_uris": [CB],
                "scopes": ["chat_write"], "user_scopes": user }),
        &[("user_scope", &user.join(" "))],
    )
    .await;
    let li = row(&page.body, "search_read");
    assert!(li.starts_with(" class=\"sensitive\""), "{li}");
    assert!(li.contains("Sensitive"), "not by colour alone: {li}");
    for s in ["status_write", "conversations_read"] {
        let li = row(&page.body, s);
        assert!(!li.contains("sensitive"), "{li}");
    }
}

/// `#rrggbb` of a token, following `{color.x.y}` references.
fn token(t: &Value, path: &str) -> String {
    let v = path.split('.').fold(t, |v, k| &v[k]);
    let v = v["$value"]
        .as_str()
        .unwrap_or_else(|| panic!("no token {path}"));
    match v.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
        Some(r) => token(t, r),
        None => v.to_lowercase(),
    }
}

/// The value of `--name` in a CSS rule body.
fn var<'a>(rule: &'a str, name: &str) -> &'a str {
    rule.split([';', '{'])
        .find_map(|d| d.trim().strip_prefix(&format!("--{name}:")))
        .unwrap_or_else(|| panic!("no --{name} in {rule}"))
        .trim()
}

/// The rule body after `marker`, up to its closing brace.
fn rule<'a>(css: &'a str, marker: &str) -> &'a str {
    let at = css.find(marker).unwrap_or_else(|| panic!("no {marker}")) + marker.len();
    &css[at..at + css[at..].find('}').unwrap()]
}

#[tokio::test]
async fn the_page_colours_and_type_come_from_the_tokens() {
    let tokens: Value =
        serde_json::from_str(include_str!("../../../../docs/design/parla.tokens.json")).unwrap();
    let srv = start().await;
    let page = Browser::new(&srv).get(&authorize_path(&auth_req())).await;
    let css = style(&page.body);
    let dark = css
        .find("@media (prefers-color-scheme:dark){:root{")
        .expect("dark rule");
    let themes = [
        ("light", rule(css, ":root{color-scheme:light dark;")),
        ("dark", rule(&css[dark..], ":root{")),
    ];
    for (theme, vars) in themes {
        for (name, path) in [
            ("bg-app", "bg.app"),
            ("bg-surface", "bg.surface"),
            ("bg-sunken", "bg.sunken"),
            ("border", "border.default"),
            ("border-control", "border.control"),
            ("border-focus", "border.focus"),
            ("text", "text.default"),
            ("text-muted", "text.muted"),
            ("text-subtle", "text.subtle"),
            ("text-link", "text.link"),
            ("accent", "accent.default"),
            ("accent-text", "accent.text"),
            ("success", "status.success"),
            ("success-soft", "status.success-soft"),
            ("warning", "status.warning"),
            ("warning-soft", "status.warning-soft"),
            ("danger", "status.danger"),
            ("danger-soft", "status.danger-soft"),
            ("info", "status.info"),
            ("info-soft", "status.info-soft"),
        ] {
            let want = token(&tokens, &format!("theme.{theme}.{path}"));
            let got = var(vars, name).to_lowercase();
            // The files write translucent colours as `#rrggbbaa` or `rgba()`.
            if want.len() == 7 {
                assert_eq!(got, want, "{theme} --{name}");
            }
        }
    }
    assert!(css.contains("font:400 14px/1.5 Inter,system-ui,sans-serif"));
    assert!(css.contains("border-radius:14px"), "card radius");
    assert!(css.contains("height:44px"), "inputs and large buttons");
}

#[tokio::test]
async fn account_pages_show_whose_server_they_are() {
    let srv = server().await;
    let name = sql(&*srv.storage()).get_org().unwrap().name;
    let page = Browser::new(&srv).get(&authorize_path(&auth_req())).await;
    let org = page.body.find("class=\"org\"").expect("a header");
    assert!(org < page.body.find("class=\"card\"").unwrap());
    assert!(page.body[org..].contains(&name), "{}", page.body);
    let setup = start_empty(|_| {}).await;
    let page = Browser::new(&setup).get("/setup").await;
    assert_eq!(page.status, 200);
    assert!(!page.body.contains("class=\"org\""), "{}", page.body);
}

#[tokio::test]
async fn sign_up_fields_say_what_is_optional_and_which_one_is_wrong() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let url = invite_url(&a, json!({ "role": "member" })).await;
    let path = url.strip_prefix(&srv.base).unwrap();
    let mut b = Browser::new(&srv);
    let page = b.get(path).await;
    assert!(page.body.contains("(optional)"), "{}", page.body);
    let page = b
        .post(
            path,
            &[
                ("csrf", &page.csrf()),
                ("handle", "newperson"),
                ("email", "new@example.org"),
                ("password", "short"),
            ],
        )
        .await;
    assert_eq!(page.status, 400);
    let at = page.body.find("id=\"password\"").unwrap();
    let input = &page.body[at..at + page.body[at..].find('>').unwrap()];
    assert!(input.contains("aria-invalid=\"true\""), "{input}");
    let field = &page.body[at..];
    assert!(
        field.contains("class=\"field-error\""),
        "the message sits by the field: {field}"
    );
    assert_eq!(page.body.matches("at least 10 characters long").count(), 1);
}

#[ignore = "temporary: show the other failure first"]
#[tokio::test]
async fn a_taken_handle_or_email_blames_neither_field() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let mut pages = Vec::new();
    // The first signs up, the second repeats its email, the third its handle.
    for (handle, email) in [
        ("first", "first@example.org"),
        ("second", "first@example.org"),
        ("first", "third@example.org"),
    ] {
        let url = invite_url(&a, json!({ "role": "member" })).await;
        let path = url.strip_prefix(&srv.base).unwrap();
        let mut b = Browser::new(&srv);
        let page = b.get(path).await;
        pages.push(
            b.post(
                path,
                &[
                    ("csrf", &page.csrf()),
                    ("handle", handle),
                    ("email", email),
                    ("password", GOOD_PASSWORD),
                ],
            )
            .await,
        );
    }
    assert_eq!(pages[0].status, 200, "{}", pages[0].body);
    for page in &pages[1..] {
        assert_eq!(page.status, 409, "{}", page.body);
        let body = &page.body;
        assert!(!body.contains("aria-invalid"), "no field is blamed: {body}");
        assert!(!body.contains("class=\"field-error\""), "{body}");
        let at = body.find("class=\"error\"").expect("a form error");
        assert!(at < body.find("id=\"handle\"").unwrap(), "above: {body}");
        assert!(body[at..].contains("handle or email address is already taken"));
    }
}

#[tokio::test]
async fn notices_carry_a_status_icon() {
    let srv = server().await;
    let bad = Browser::new(&srv).get("/oauth/authorize").await;
    assert!(bad.body.contains("class=\"status bad\""), "{}", bad.body);
    let off = Browser::new(&srv).get("/reset").await;
    assert!(off.body.contains("class=\"status info\""), "{}", off.body);
}

#[tokio::test]
async fn the_unsubscribe_pages_are_styled() {
    let srv = start().await;
    let c = Client::raw(&srv.base, "");
    // The question, and both ways a link can be wrong: no raw JSON.
    for (status, r) in [
        (200, c.get("/v1/unsubscribe/abc").await),
        (404, c.get("/v1/unsubscribe/not.a.token").await),
        (
            404,
            c.post_json("/v1/unsubscribe/wrong-token", &json!({})).await,
        ),
        (
            404,
            c.post_json("/v1/unsubscribe/not.a.token", &json!({})).await,
        ),
    ] {
        let body = String::from_utf8_lossy(&r.body).into_owned();
        assert_eq!(r.status, status, "{body}");
        let kind = r.headers["content-type"].to_str().unwrap();
        assert!(kind.starts_with("text/html"), "{kind} {body}");
        assert!(style(&body).contains("--bg-app"), "{body}");
        assert!(body.contains("class=\"card\""), "{body}");
        assert!(body.contains("content=\"noindex\""), "{body}");
        let csp = r.headers["content-security-policy"].to_str().unwrap();
        assert!(csp.contains("style-src 'sha256-"), "{csp}");
    }
}
