//! Devices and sessions, revocation and socket closing, the session lifetime,
//! anonymous browser sessions per address, and the sign-in records of a member.

use test_support as common;

use common::accounts::PW;
use common::adm::uid;
use common::auth::*;
use common::convs_people::{SEC, clock, clock as b34_clock};
use common::env_of;
use common::http::TestServer;
use parla_server::store::sql;
use protocol::ErrorCode;
use serde_json::{Value, json};

async fn alice_server() -> TestServer {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    give_password(&srv, "bob", GOOD_PASSWORD);
    srv
}

#[tokio::test]
async fn sessions_list_devices_with_a_current_flag() {
    let srv = alice_server().await;
    let a = sign_in_named(&srv, "alice", GOOD_PASSWORD, "Work laptop").await;
    let b = sign_in_named(&srv, "alice", GOOD_PASSWORD, "Phone").await;
    let v: Value = a.raw(&srv).get("/v1/me/sessions").await.expect(200).json();
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let me = items.iter().find(|i| i["id"] == a.device_id).unwrap();
    let other = items.iter().find(|i| i["id"] == b.device_id).unwrap();
    assert_eq!(me["name"], "Work laptop");
    assert_eq!(me["current"], true);
    assert_eq!(other["name"], "Phone");
    assert_eq!(other["current"], false);
    assert_eq!(other["kind"], "desktop");
    assert!(me["created"].as_u64().unwrap() > 0);
    // Coarse: a multiple of five minutes.
    assert_eq!(me["last_used"].as_u64().unwrap() % (300 * SEC), 0);
    // The protocol's own listing has the same devices with `last_seen`.
    let d: Value = a.raw(&srv).get("/v1/devices").await.expect(200).json();
    assert_eq!(d["items"].as_array().unwrap().len(), 2);
    assert!(d["items"][0].get("last_seen").is_some());
    // Another user sees only their own.
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let v: Value = bob
        .raw(&srv)
        .get("/v1/me/sessions")
        .await
        .expect(200)
        .json();
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn deleting_a_session_revokes_it_at_once_and_closes_its_socket() {
    let srv = alice_server().await;
    let a = sign_in_named(&srv, "alice", GOOD_PASSWORD, "one").await;
    let b = sign_in_named(&srv, "alice", GOOD_PASSWORD, "two").await;
    let (ca, cb) = (a.client(&srv).await, b.client(&srv).await);
    let mut wa = ca.live().await;
    let mut wb = cb.live().await;
    ca.delete(&format!("/v1/me/sessions/{}", b.device_id))
        .await
        .expect(204);
    cb.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert_eq!(wb.close_code().await, Some(4003));
    // The other session and its socket are untouched.
    ca.get("/v1/session").await.expect(200);
    assert!(matches!(
        wa.next(std::time::Duration::from_millis(300)).await,
        common::http::Got::Timeout
    ));
    // The refresh token of the deleted session is dead.
    assert_eq!(
        refresh(&srv, &b.refresh).await.json()["error"],
        "invalid_grant"
    );
    let v: Value = ca.get("/v1/me/sessions").await.json();
    assert_eq!(v["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn nobody_else_can_delete_a_session() {
    let srv = alice_server().await;
    let a = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    bob.raw(&srv)
        .delete(&format!("/v1/me/sessions/{}", a.device_id))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.raw(&srv).get("/v1/session").await.expect(200);
    a.raw(&srv)
        .delete("/v1/me/sessions/dev_nope")
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn a_session_can_sign_itself_out() {
    let srv = alice_server().await;
    let a = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let c = a.raw(&srv);
    c.delete(&format!("/v1/devices/{}", a.device_id))
        .await
        .expect(204);
    c.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
}

#[tokio::test]
async fn sign_out_everywhere_ends_every_session_and_socket() {
    let srv = alice_server().await;
    let a = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let b = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut wa = a.client(&srv).await.live().await;
    let mut wb = b.client(&srv).await.live().await;
    a.raw(&srv).delete("/v1/me/sessions").await.expect(204);
    assert_eq!(wa.close_code().await, Some(4003));
    assert_eq!(wb.close_code().await, Some(4003));
    for s in [&a, &b] {
        s.raw(&srv)
            .get("/v1/session")
            .await
            .expect_error(401, ErrorCode::TokenRevoked);
    }
}

#[tokio::test]
async fn sign_out_everywhere_can_keep_this_session() {
    let srv = alice_server().await;
    let a = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let b = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    a.raw(&srv)
        .delete("/v1/me/sessions?keep_current=true")
        .await
        .expect(204);
    a.raw(&srv).get("/v1/session").await.expect(200);
    b.raw(&srv)
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
}

#[tokio::test]
async fn an_open_socket_closes_when_its_access_token_expires() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let a = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let mut ws = a.client(&srv).await.live().await;
    srv.advance(&clk, 3000);
    assert!(matches!(
        ws.next(std::time::Duration::from_millis(300)).await,
        common::http::Got::Timeout
    ));
    srv.advance(&clk, 601);
    assert_eq!(ws.close_code().await, Some(4001));
    // After a refresh the new token opens a socket again.
    let s2 = Signed::from(&refresh(&srv, &a.refresh).await);
    let _ws2 = s2.client(&srv).await.live().await;
}

#[tokio::test]
async fn an_expired_token_cannot_open_a_socket() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let a = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let c = a.client(&srv).await;
    srv.advance(&clk, 3601);
    let r = c.get(&c.wpath("/bootstrap")).await;
    r.expect_error(401, ErrorCode::TokenExpired);
}

#[tokio::test]
async fn a_deactivated_account_is_revoked_not_unknown() {
    let srv = alice_server().await;
    let b = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let id = user_id(&srv, "bob");
    let s = srv.storage();
    let ws = parla_server::store::sql(&*s)
        .workspaces_of(&id)
        .unwrap()
        .remove(0);
    let owner = user_id(&srv, "alice");
    parla_server::store::sql(&*s)
        .set_deactivated(&ws, &owner, &id, true)
        .unwrap();
    b.raw(&srv)
        .get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
}

mod anon_sessions_per_address {
    use super::env_of;
    use parla_server::cli::settings::{build, resolve_all};
    use test_support::auth::*;

    /// Opens a sign-in page and tries a wrong sign-in with its CSRF token:
    /// `403` when the session is gone, `401` when it is live.
    async fn open(srv: &test_support::http::TestServer) -> (Browser, String) {
        let mut b = Browser::new(srv);
        let p = b.get(&authorize_path(&auth_req())).await;
        assert_eq!(p.status, 200);
        let csrf = p.csrf();
        (b, csrf)
    }

    async fn status_of(b: &mut Browser, csrf: &str) -> u16 {
        b.post(
            "/signin",
            &[
                ("csrf", csrf),
                ("identifier", "nobody"),
                ("password", "wrong wrong wrong"),
            ],
        )
        .await
        .status
    }

    #[tokio::test]
    async fn the_oldest_sessions_of_one_address_go_first() {
        let srv = start_with(|c| c.auth.anon_sessions_per_addr = 3).await;
        let mut all = vec![];
        for _ in 0..5 {
            all.push(open(&srv).await);
        }
        let mut seen = vec![];
        for (b, csrf) in &mut all {
            seen.push(status_of(b, csrf).await);
        }
        assert_eq!(seen, vec![403, 403, 401, 401, 401], "{seen:?}");
    }

    #[tokio::test]
    async fn zero_removes_the_per_address_cap() {
        let srv = start_with(|c| c.auth.anon_sessions_per_addr = 0).await;
        let mut all = vec![];
        for _ in 0..5 {
            all.push(open(&srv).await);
        }
        for (b, csrf) in &mut all {
            assert_eq!(status_of(b, csrf).await, 401);
        }
    }

    #[test]
    fn the_cap_is_a_registered_setting() {
        let r = resolve_all(
            None,
            &env_of(&[("PARLA_SERVER_AUTH_ANON_SESSIONS_PER_ADDRESS", "7")]),
        )
        .unwrap();
        let (_, c) = build(&r).unwrap();
        assert_eq!(c.auth.anon_sessions_per_addr, 7);
        let r = resolve_all(None, &env_of(&[])).unwrap();
        assert_eq!(build(&r).unwrap().1.auth.anon_sessions_per_addr, 50);
    }
}

#[tokio::test]
async fn the_session_lifetime_is_an_organisation_setting_in_a_bounded_range() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "bob", PW);
    let a = srv.client("alice").await;
    for bad in [json!(0), json!(2161), json!("x"), json!(-1)] {
        a.patch_json("/v1/admin/org", &json!({ "session_lifetime_hours": bad }))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    srv.client("bob")
        .await
        .patch_json("/v1/admin/org", &json!({ "session_lifetime_hours": 2 }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let org = a
        .patch_json("/v1/admin/org", &json!({ "session_lifetime_hours": 2 }))
        .await
        .expect(200)
        .json();
    assert_eq!(org["session_lifetime_hours"], 2);
    // The browser session lasts that long.
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let p = b
        .post(
            "/signin",
            &[("csrf", &p.csrf()), ("identifier", "bob"), ("password", PW)],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    assert!(
        p.header("set-cookie").contains("Max-Age=7200"),
        "{}",
        p.header("set-cookie")
    );
    // So does a signed-in device: its refresh token ends after two hours.
    let s = sign_in(&srv, "bob", PW).await;
    srv.advance(&clk, 2 * 3600 + 1);
    assert_ne!(refresh(&srv, &s.refresh).await.status, 200);
    // Cleared, the configured default applies again.
    a.patch_json("/v1/admin/org", &json!({ "session_lifetime_hours": null }))
        .await
        .expect(200);
    let s = sign_in(&srv, "bob", PW).await;
    srv.advance(&clk, 2 * 3600 + 1);
    assert_eq!(refresh(&srv, &s.refresh).await.status, 200);
}

const US_DAY: u64 = 24 * 3_600 * 1_000_000;

async fn me(c: &common::http::Client, query: &str) -> Value {
    c.get(&format!("/v1/me/sign-ins{query}"))
        .await
        .expect(200)
        .json()
}

#[tokio::test]
async fn capability_is_advertised() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let caps = a.bootstrap().await.capabilities;
    assert!(caps.contains(&"access_logs".to_owned()), "{caps:?}");
}

#[tokio::test]
async fn a_sign_in_is_recorded_with_time_address_device_and_method() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in_named(&srv, "alice", GOOD_PASSWORD, "Work laptop").await;
    let c = s.client(&srv).await;
    let v = me(&c, "").await;
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{v}");
    let r = &items[0];
    assert_eq!(r["device"], "Work laptop");
    assert_eq!(r["method"], "password");
    assert_eq!(r["address"], "127.0.0.1");
    assert_eq!(r["outcome"], "success");
    assert!(r["at"].as_u64().unwrap() > 0);
    assert!(r.get("content").is_none() && r.get("text").is_none());
    // A failed password and a token refresh are not sign-ins.
    let p = Browser::new(&srv).get(&authorize_path(&auth_req())).await;
    assert_eq!(p.status, 200);
    refresh(&srv, &s.refresh).await.expect(200);
    let n = sql(&*srv.storage()).sign_in_count(&s.user_id).unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn sign_ins_page_newest_first_with_a_bounded_limit() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    for d in ["one", "two", "three"] {
        sign_in_named(&srv, "alice", GOOD_PASSWORD, d).await;
    }
    let c = sign_in_named(&srv, "alice", GOOD_PASSWORD, "four")
        .await
        .client(&srv)
        .await;
    let first = me(&c, "?limit=3").await;
    let names: Vec<&str> = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["device"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["four", "three", "two"], "{first}");
    let cur = first["next_cursor"].as_str().unwrap().to_owned();
    let rest = me(&c, &format!("?limit=3&cursor={cur}")).await;
    assert_eq!(rest["items"].as_array().unwrap().len(), 1);
    assert!(rest["next_cursor"].is_null());
    c.get("/v1/me/sign-ins?limit=0").await.expect(400);
    c.get("/v1/me/sign-ins?limit=101").await.expect(400);
    c.get("/v1/me/sign-ins?cursor=junk").await.expect(400);
}

#[tokio::test]
async fn only_the_member_and_those_who_outrank_them_read_sign_ins() {
    let srv = start().await;
    for u in ["alice", "bob", "carol"] {
        give_password(&srv, u, GOOD_PASSWORD);
        sign_in_named(&srv, u, GOOD_PASSWORD, &format!("{u} phone")).await;
    }
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let (bob, carol, alice) = (uid(&srv, "bob"), uid(&srv, "carol"), uid(&srv, "alice"));
    let read = |who: &common::http::Client, of: &str| {
        let p = who.wpath(&format!("/members/{of}/sign-ins"));
        let who = who.clone();
        async move { who.get(&p).await }
    };
    // The member reads their own; another member does not.
    read(&b, &bob).await.expect(200);
    read(&b, &carol).await.expect(403);
    // The workspace owner (and organisation owner) reads a member's.
    let v = read(&a, &bob).await.expect(200).json();
    assert_eq!(v["items"][0]["device"], "bob phone");
    // An admin reads members below them, not the owner, not another admin.
    a.patch_member(&carol, &json!({ "role": "admin" }))
        .await
        .expect(200);
    a.patch_member(&bob, &json!({ "role": "admin" }))
        .await
        .expect(200);
    read(&c, &alice).await.expect(403);
    read(&c, &bob).await.expect(403);
    // Bob steps down: Carol (admin) outranks him.
    a.patch_member(&bob, &json!({ "role": "member" }))
        .await
        .expect(200);
    read(&c, &bob).await.expect(200);
    // Not a member of the workspace: not found.
    read(&a, "u_missing").await.expect(404);
}

#[tokio::test]
async fn old_records_go_with_the_housekeeping_job() {
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let s = sign_in_named(&srv, "alice", GOOD_PASSWORD, "Old").await;
    let st = srv.storage();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64;
    assert_eq!(sql(&*st).purge_access_logs(now + 89 * US_DAY).unwrap(), 0);
    assert_eq!(sql(&*st).sign_in_count(&s.user_id).unwrap(), 1);
    assert!(sql(&*st).purge_access_logs(now + 91 * US_DAY).unwrap() >= 1);
    assert_eq!(sql(&*st).sign_in_count(&s.user_id).unwrap(), 0);
}

#[tokio::test]
async fn a_read_only_session_cannot_sign_anyone_out() {
    let srv = start().await;
    give_password(&srv, "alice", PW);
    let full = sign_in(&srv, "alice", PW).await;
    let mut req = auth_req();
    req.scope = "read".into();
    let q = browser_to_redirect(&srv, "alice", PW, None, &req).await;
    let ro = Signed::from(&exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await);
    let c = ro.raw(&srv);
    c.delete(&format!("/v1/me/sessions/{}", full.device_id))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.delete("/v1/me/sessions")
        .await
        .expect_error(403, ErrorCode::Forbidden);
    full.raw(&srv).get("/v1/session").await.expect(200);
}

#[tokio::test]
async fn the_session_lifetime_does_not_slide_with_refreshes() {
    let clk = b34_clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    give_password(&srv, "bob", PW);
    a.patch_json("/v1/admin/org", &json!({ "session_lifetime_hours": 2 }))
        .await
        .expect(200);
    let s = sign_in(&srv, "bob", PW).await;
    srv.advance(&clk, 5400);
    let r = refresh(&srv, &s.refresh).await;
    r.expect(200);
    let next = r.json()["refresh_token"].as_str().unwrap().to_owned();
    srv.advance(&clk, 3600);
    assert_ne!(
        refresh(&srv, &next).await.status,
        200,
        "two and a half hours after the sign-in"
    );
}
