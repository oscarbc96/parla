//! Action records of account security changes: passwords, second factors,
//! sign-outs, the first setup and sign-up. One for each event, with who did
//! it, from which device and address, and never what was typed or sent.
//! Passkeys are in `passkeys.rs`, sign-up by an added method is in
//! `redirect_sign_in.rs`.

use test_support as common;

use std::net::IpAddr;

use common::accounts::PW;
use common::auth::*;
use common::convs_people::{SEC, poll};
use common::http::{Client, TestServer};
use parla_server_ext::{Actor, NewAction, Outcome};
use serde_json::{Value, json};
use server_http::auth::totp::{base32_decode, code_at, step_of};
use server_http::store::{ManualClock, sql};

use crate::sign_in_records::{CLIENT, behind_proxy, id_of, one, records};

const FRESH: &str = "a freshly typed passphrase";

/// `c`, from the address `CLIENT` behind the trusted proxy.
pub(crate) fn proxied(mut c: Client) -> Client {
    let mut h = reqwest::header::HeaderMap::new();
    h.insert("x-forwarded-for", CLIENT.parse().unwrap());
    c.http = reqwest::Client::builder()
        .default_headers(h)
        .build()
        .unwrap();
    c
}

fn browser(srv: &TestServer) -> Browser {
    let mut b = Browser::new(srv);
    b.with_headers(&[("x-forwarded-for", CLIENT)]);
    b
}

/// Checks who did `r`, to what, from which device, and from `CLIENT`.
pub(crate) fn done_by(r: &NewAction, who: &str, target: (&str, &str), device: Option<&str>) {
    assert_eq!(r.actor, Actor::User(who.to_owned()), "{r:?}");
    assert_eq!((&*r.target.kind, &*r.target.id), target, "{r:?}");
    assert_eq!(r.device.as_deref(), device, "{r:?}");
    assert_eq!(r.outcome, Outcome::Ok, "{r:?}");
    assert_eq!(r.source_ip, CLIENT.parse::<IpAddr>().ok(), "{r:?}");
}

/// No record holds any of `secrets`.
pub(crate) fn nothing_typed(srv: &TestServer, secrets: &[&str]) {
    let all = srv.storage().read_actions(None, 1000).unwrap().records;
    let text = format!("{all:?}");
    for s in secrets {
        assert!(!text.contains(s), "`{s}` is in the records: {text}");
    }
}

async fn signed_in(srv: &TestServer, who: &str) -> (Signed, Client) {
    let s = sign_in(srv, who, PW).await;
    let c = proxied(s.client(srv).await);
    (s, c)
}

/// The server behind a proxy, where alice (owner) and bob have passwords.
async fn server() -> TestServer {
    let srv = start_with(behind_proxy).await;
    give_password(&srv, "alice", PW);
    give_password(&srv, "bob", PW);
    srv
}

/// Turns the second factor of `c` on; the secret and the recovery codes.
async fn enrol(c: &Client, clk: &ManualClock) -> (String, Value) {
    let r = c
        .post_json("/v1/me/totp", &json!({ "password": PW }))
        .await
        .expect(200)
        .json();
    let secret = r["secret"].as_str().unwrap().to_owned();
    let code = code_now(&secret, clk);
    let r = c
        .post_json("/v1/me/totp/confirm", &json!({ "code": code }))
        .await
        .expect(200)
        .json();
    (secret, r["recovery_codes"].clone())
}

fn code_now(secret: &str, clk: &ManualClock) -> String {
    code_at(&base32_decode(secret).unwrap(), step_of(clk.now_us() / SEC))
}

/// Sends a password on the sign-in page; the browser and the answer.
async fn password(srv: &TestServer, who: &str, pw: &str) -> (Browser, Page) {
    let mut b = browser(srv);
    let csrf = b.get(&authorize_path(&auth_req())).await.csrf();
    let fields = [("csrf", &*csrf), ("identifier", who), ("password", pw)];
    let p = b.post("/signin", &fields).await;
    (b, p)
}

#[tokio::test]
async fn a_password_change_is_recorded_with_its_device() {
    let srv = server().await;
    let (s, c) = signed_in(&srv, "bob").await;
    let body = |old: &str| json!({ "current_password": old, "new_password": FRESH });
    c.post_json("/v1/me/password", &body("typed-wrong-one"))
        .await
        .expect(403);
    assert!(records(&srv, "password.changed").is_empty());
    c.post_json("/v1/me/password", &body(PW)).await.expect(204);
    let r = one(&srv, "password.changed");
    done_by(&r, &s.user_id, ("account", &s.user_id), Some(&s.device_id));
    // One event, one record: ending the other sessions is part of it.
    assert!(records(&srv, "account.signed_out").is_empty());
    nothing_typed(&srv, &[PW, FRESH, "typed-wrong-one", &s.access]);
}

#[tokio::test]
async fn a_password_reset_by_mail_is_recorded() {
    let srv = server().await;
    let mailer = srv.mailer();
    let bob = user_id(&srv, "bob");
    let mut b = browser(&srv);
    let csrf = b.get("/reset").await.csrf();
    b.post("/reset", &[("csrf", &csrf), ("email", "bob@example.org")])
        .await;
    let sent = mailer.take();
    let link = sent[0]
        .body
        .split_whitespace()
        .find(|w| w.contains("/reset/"))
        .unwrap();
    let path = link.strip_prefix(&srv.base).unwrap();
    assert!(records(&srv, "password.reset").is_empty());
    let csrf = b.get(path).await.csrf();
    let p = b.post(path, &[("csrf", &csrf), ("password", FRESH)]).await;
    assert_eq!(p.status, 200, "{}", p.body);
    done_by(&one(&srv, "password.reset"), &bob, ("account", &bob), None);
    nothing_typed(&srv, &[FRESH, path.strip_prefix("/reset/").unwrap()]);
}

#[tokio::test]
async fn a_second_factor_is_recorded_when_turned_on_and_off() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), behind_proxy).await;
    give_password(&srv, "bob", PW);
    let (s, c) = signed_in(&srv, "bob").await;
    let (secret, recovery) = enrol(&c, &clk).await;
    let (who, device) = (&*s.user_id, Some(&*s.device_id));
    done_by(
        &one(&srv, "second_factor.enabled"),
        who,
        ("account", who),
        device,
    );
    let off = async |code: &str| {
        let body = json!({ "password": PW, "code": code }).to_string();
        c.send(reqwest::Method::DELETE, "/v1/me/totp", Some(body.into()))
            .await
    };
    off("not-a-code").await.expect(403);
    assert!(records(&srv, "second_factor.disabled").is_empty());
    let code = recovery[0].as_str().unwrap();
    off(code).await.expect(204);
    done_by(
        &one(&srv, "second_factor.disabled"),
        who,
        ("account", who),
        device,
    );
    nothing_typed(&srv, &[&secret, code, "not-a-code", PW]);
}

#[tokio::test]
async fn an_administrator_who_resets_a_second_factor_is_recorded() {
    let srv = server().await;
    let (s, a) = signed_in(&srv, "alice").await;
    let bob = user_id(&srv, "bob");
    let (ws, org) = (
        a.wpath(&format!("/admin/members/{bob}/reset-second-factor")),
        format!("/v1/admin/accounts/{bob}/reset-second-factor"),
    );
    for path in [ws, org] {
        a.post_json(&path, &json!({})).await.expect(204);
    }
    let r = records(&srv, "second_factor.reset");
    assert_eq!(r.len(), 2, "{r:?}");
    for r in &r {
        done_by(r, &s.user_id, ("account", &bob), Some(&s.device_id));
    }
    assert_eq!(r[0].workspace.as_deref(), Some(&*a.ws));
    assert_eq!(r[1].workspace, None);
    assert!(records(&srv, "account.signed_out").is_empty());
}

/// Marks bob for a new password; the record of it is checked.
async fn force_reset(srv: &TestServer) -> String {
    let (s, a) = signed_in(srv, "alice").await;
    let bob = user_id(srv, "bob");
    let path = a.wpath(&format!("/admin/members/{bob}/force-password-reset"));
    a.post_json(&path, &json!({})).await.expect(204);
    let r = one(srv, "password.reset_required");
    done_by(&r, &s.user_id, ("account", &bob), Some(&s.device_id));
    assert_eq!(r.workspace.as_deref(), Some(&*a.ws));
    assert!(records(srv, "account.signed_out").is_empty());
    bob
}

/// A sign-in as `user` was right, but a new password comes first.
pub(crate) fn stopped_for_a_reset(srv: &TestServer, user: &str, method: &str) {
    let r = one(srv, "sign_in.failed");
    assert_eq!(r.actor, Actor::System);
    assert_eq!((&*r.target.kind, &*r.target.id), ("account", user));
    assert_eq!(r.outcome, Outcome::Denied);
    assert_eq!(id_of(&r, "method"), method);
    assert_eq!(id_of(&r, "reason"), "password_reset_required");
    assert!(r.source_ip.is_some());
}

#[tokio::test]
async fn a_right_password_that_needs_a_new_one_first_is_recorded() {
    let srv = server().await;
    let bob = force_reset(&srv).await;
    let signed = records(&srv, "sign_in.completed").len();
    let (mut b, p) = password(&srv, "bob", PW).await;
    assert_eq!(p.status, 303, "{}", p.body);
    let path = p.location();
    assert!(path.contains("/reset/"), "{path}");
    stopped_for_a_reset(&srv, &bob, "password");
    assert_eq!(records(&srv, "sign_in.completed").len(), signed);

    let csrf = b.follow(&path).await.csrf();
    let p = b.post(&path, &[("csrf", &csrf), ("password", FRESH)]).await;
    assert_eq!(p.status, 200, "{}", p.body);
    done_by(&one(&srv, "password.reset"), &bob, ("account", &bob), None);
    let token = path.rsplit('/').next().unwrap();
    nothing_typed(&srv, &[PW, FRESH, token]);
}

#[tokio::test]
async fn an_emailed_code_that_needs_a_new_password_first_is_recorded() {
    let srv = server().await;
    let mailer = srv.mailer();
    srv.client("alice")
        .await
        .patch_json("/v1/admin/org", &json!({ "email_code_sign_in": true }))
        .await
        .expect(200);
    let bob = force_reset(&srv).await;
    let mut b = browser(&srv);
    let csrf = b.get(&authorize_path(&auth_req())).await.csrf();
    let email = ("email", "bob@example.org");
    mailer.take();
    b.post("/signin/email", &[("csrf", &csrf), email]).await;
    let sent = mailer.take();
    let code = sent[0]
        .body
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap();
    let p = b
        .post("/signin/email", &[("csrf", &csrf), email, ("code", code)])
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    assert!(p.location().contains("/reset/"), "{}", p.location());
    stopped_for_a_reset(&srv, &bob, "email_code");
}

#[tokio::test]
async fn a_second_factor_that_needs_a_new_password_first_is_recorded() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), behind_proxy).await;
    give_password(&srv, "alice", PW);
    give_password(&srv, "bob", PW);
    let (_, c) = signed_in(&srv, "bob").await;
    let (secret, _) = enrol(&c, &clk).await;
    let bob = force_reset(&srv).await;
    srv.advance(&clk, 90);
    let (mut b, p) = password(&srv, "bob", PW).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let code = code_now(&secret, &clk);
    let p = b
        .post("/signin/code", &[("csrf", &p.csrf()), ("code", &code)])
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    assert!(p.location().contains("/reset/"), "{}", p.location());
    stopped_for_a_reset(&srv, &bob, "password");
    assert_eq!(id_of(&one(&srv, "sign_in.failed"), "second_factor"), "code");
}

#[tokio::test]
async fn signing_one_device_out_is_recorded() {
    let srv = server().await;
    let (other, _) = signed_in(&srv, "bob").await;
    let (this, c) = signed_in(&srv, "bob").await;
    let who = &*this.user_id;
    c.delete(&format!("/v1/me/sessions/{}", other.device_id))
        .await
        .expect(204);
    done_by(
        &one(&srv, "device.signed_out"),
        who,
        ("device", &other.device_id),
        Some(&this.device_id),
    );
    // Again: it is gone, so nothing happened.
    c.delete(&format!("/v1/me/sessions/{}", other.device_id))
        .await
        .expect(404);
    one(&srv, "device.signed_out");

    // What an app does when the person signs out in it.
    for _ in 0..2 {
        c.http
            .post(c.url("/oauth/revoke"))
            .form(&[("token", &this.refresh)])
            .send()
            .await
            .unwrap();
    }
    let r = records(&srv, "device.signed_out");
    assert_eq!(r.len(), 2, "{r:?}");
    done_by(
        &r[1],
        who,
        ("device", &this.device_id),
        Some(&this.device_id),
    );
    nothing_typed(&srv, &[&this.refresh, &this.access]);
}

#[tokio::test]
async fn signing_out_everywhere_is_recorded_once_with_the_number_of_devices() {
    let srv = server().await;
    signed_in(&srv, "bob").await;
    let (s, c) = signed_in(&srv, "bob").await;
    let (who, device) = (&*s.user_id, Some(&*s.device_id));
    c.delete("/v1/me/sessions?keep_current=true")
        .await
        .expect(204);
    c.delete("/v1/me/sessions").await.expect(204);
    let r = records(&srv, "account.signed_out");
    assert_eq!(r.len(), 2, "{r:?}");
    for r in &r {
        done_by(r, who, ("account", who), device);
        assert_eq!(r.counts["devices"], 1, "{r:?}");
    }
    assert!(records(&srv, "device.signed_out").is_empty());
}

#[tokio::test]
async fn an_administrator_who_signs_a_member_out_is_recorded() {
    let srv = server().await;
    let (s, a) = signed_in(&srv, "alice").await;
    signed_in(&srv, "bob").await;
    let bob = user_id(&srv, "bob");
    let (ws, org) = (
        a.wpath(&format!("/admin/members/{bob}/sign-out")),
        format!("/v1/admin/accounts/{bob}/sign-out"),
    );
    for path in [ws, org] {
        a.post_json(&path, &json!({})).await.expect(204);
    }
    let r = records(&srv, "account.signed_out");
    assert_eq!(r.len(), 2, "{r:?}");
    for (r, devices) in r.iter().zip([1, 0]) {
        done_by(r, &s.user_id, ("account", &bob), Some(&s.device_id));
        assert_eq!(r.counts["devices"], devices, "{r:?}");
    }
    assert_eq!(r[0].workspace.as_deref(), Some(&*a.ws));
    assert_eq!(r[1].workspace, None);
}

#[tokio::test]
async fn an_account_action_refused_for_the_role_is_recorded_as_denied() {
    let srv = server().await;
    let (s, b) = signed_in(&srv, "bob").await;
    let carol = user_id(&srv, "carol");
    for (what, action) in [
        ("sign-out", "account.signed_out"),
        ("force-password-reset", "password.reset_required"),
        ("reset-second-factor", "second_factor.reset"),
    ] {
        let path = b.wpath(&format!("/admin/members/{carol}/{what}"));
        b.post_json(&path, &json!({})).await.expect(403);
        // Written after the answer.
        let r = poll("the refusal", || {
            let r = records(&srv, action);
            async move { r.into_iter().next() }
        })
        .await;
        assert_eq!(r.outcome, Outcome::Denied);
        assert_eq!(r.actor, Actor::User(s.user_id.clone()));
        assert_eq!((&*r.target.kind, &*r.target.id), ("account", &*carol));
        assert_eq!(r.workspace.as_deref(), Some(&*b.ws));
        assert_eq!(r.device.as_deref(), Some(&*s.device_id));
        assert_eq!(r.source_ip, CLIENT.parse::<IpAddr>().ok());
    }
}

#[tokio::test]
async fn a_confirmed_new_address_records_the_sign_out_of_the_other_devices() {
    let srv = server().await;
    let mailer = srv.mailer();
    signed_in(&srv, "bob").await;
    let (s, c) = signed_in(&srv, "bob").await;
    mailer.take();
    let new = "bob-new@example.org";
    c.post_json("/v1/me/email", &json!({ "email": new, "password": PW }))
        .await
        .expect(204);
    let sent = mailer.take();
    let mail = sent.iter().find(|m| m.to == new).unwrap();
    let code = mail
        .body
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap();
    c.post_json("/v1/me/email/confirm", &json!({ "code": code }))
        .await
        .expect(204);
    let r = one(&srv, "account.signed_out");
    done_by(&r, &s.user_id, ("account", &s.user_id), Some(&s.device_id));
    assert_eq!(r.counts["devices"], 1);
    nothing_typed(&srv, &[new, PW]);
}

#[tokio::test]
async fn the_first_setup_is_recorded() {
    let srv = start_empty(behind_proxy).await;
    let mut b = browser(&srv);
    let csrf = b.get("/setup").await.csrf();
    let form = |token: &'static str| {
        [
            ("csrf", csrf.clone()),
            ("setup_token", token.to_owned()),
            ("workspace", "Acme".to_owned()),
            ("handle", "ada".to_owned()),
            ("display_name", "Ada Typed".to_owned()),
            ("email", "ada@example.org".to_owned()),
            ("password", FRESH.to_owned()),
        ]
    };
    for (token, status) in [("typed-wrong-token", 403), ("setup-token-for-tests", 200)] {
        assert!(records(&srv, "setup.completed").is_empty());
        let form = form(token);
        let form: Vec<_> = form.iter().map(|(k, v)| (*k, &**v)).collect();
        let p = b.post("/setup", &form).await;
        assert_eq!(p.status, status, "{}", p.body);
    }
    let ada = user_id(&srv, "ada");
    let r = one(&srv, "setup.completed");
    done_by(&r, &ada, ("account", &ada), None);
    let ws = srv.storage().list_workspaces().unwrap()[0].id.clone();
    assert_eq!(r.workspace, Some(ws));
    assert!(records(&srv, "account.created").is_empty());
    nothing_typed(
        &srv,
        &[FRESH, "setup-token-for-tests", "typed-wrong-token", "Typed"],
    );
}

#[tokio::test]
async fn sign_up_is_recorded() {
    let srv = server().await;
    let mailer = srv.mailer();
    sql(&*srv.storage())
        .set_auth_setting("signup", "open")
        .unwrap();
    let mut b = browser(&srv);
    let csrf = b.get("/signup").await.csrf();
    let email = ("email", "typed@example.org");
    b.post("/signup", &[("csrf", &csrf), email]).await;
    let sent = mailer.take();
    let code = sent[0]
        .body
        .split(|c: char| !c.is_ascii_digit())
        .find(|w| w.len() == 6)
        .unwrap();
    assert!(records(&srv, "account.created").is_empty());
    let form = [
        ("csrf", &*csrf),
        email,
        ("handle", "walker"),
        ("display_name", "Typed Name"),
        ("password", FRESH),
        ("code", code),
    ];
    let p = b.post("/signup", &form).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let new = user_id(&srv, "walker");
    let r = one(&srv, "account.created");
    done_by(&r, &new, ("account", &new), None);
    assert_eq!(id_of(&r, "method"), "password");
    nothing_typed(&srv, &[FRESH, "typed@", "Typed Name", "walker"]);
}

#[tokio::test]
async fn an_imported_id_never_stops_a_sign_in_a_password_change_or_a_sign_out() {
    let srv = server().await;
    let ws = srv.storage().list_workspaces().unwrap()[0].id.clone();
    // As an import that kept the ids of its source leaves it.
    sql(&*srv.storage())
        .write(|t| {
            t.conn.execute(
                "INSERT INTO users (id, handle, created) VALUES ('u_1', 'dave', 1)",
                [],
            )?;
            t.conn.execute(
                "INSERT INTO memberships (workspace, user, role, joined)
                 VALUES (?1, 'u_1', 'member', 1)",
                [&ws],
            )?;
            Ok(())
        })
        .unwrap();
    give_password(&srv, "dave", PW);
    password(&srv, "dave", "typed-wrong-one").await;
    let (s, c) = signed_in(&srv, "dave").await;
    assert_eq!(s.user_id, "u_1");
    let body = json!({ "current_password": PW, "new_password": FRESH });
    c.post_json("/v1/me/password", &body).await.expect(204);
    c.delete("/v1/me/sessions").await.expect(204);
    c.get("/v1/session").await.expect(401);
    for action in [
        "sign_in.failed",
        "sign_in.completed",
        "password.changed",
        "account.signed_out",
    ] {
        let r = one(&srv, action);
        assert_eq!(r.actor, Actor::System, "{r:?}");
        assert_eq!((&*r.target.kind, &*r.target.id), ("account", "unknown"));
    }
}
