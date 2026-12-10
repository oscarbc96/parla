//! Several workspaces in one organisation, joining by invite, leaving,
//! isolation between them, and deleting, restoring and purging a workspace.

use test_support as common;

use crate::support::run_cli;
use common::DAY;
use common::auth::{GOOD_PASSWORD, clock, give_password, start, start_clocked};
use common::auto::full_bot;
use common::convs_people::{SEC, T0, has};
use common::http::{Client, TestServer};
use common::waits::sleep_ms;
use futures_util::{SinkExt, StreamExt};
use parla_server::media::RelayConfig;
use parla_server::store::{NewUser, sql};
use parla_server_ext::MediaServer;
use protocol::{CLOSE_MEDIA_ENDED, ErrorCode, Join, Session, StartCallResponse};
use serde_json::{Value, json};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message as Ws;

async fn labs(srv: &TestServer, a: &Client) -> Client {
    let r = a
        .post_json("/v1/admin/workspaces", &json!({ "name": "Labs" }))
        .await;
    r.expect(201);
    let _ = srv;
    a.on(r.json()["id"].as_str().unwrap())
}

async fn session(c: &Client) -> Session {
    c.get("/v1/session").await.expect(200).typed()
}

#[tokio::test]
async fn an_organisation_owner_creates_and_lists_workspaces() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let r = a
        .post_json("/v1/admin/workspaces", &json!({ "name": "Labs" }))
        .await;
    r.expect(201);
    assert_eq!(r.json()["name"], "Labs");
    assert_eq!(r.json()["role"], "owner");
    let l = a.on(r.json()["id"].as_str().unwrap());

    // The creator is the owner and primary owner, with a general channel.
    let s = session(&a).await;
    assert_eq!(s.workspaces.len(), 2);
    assert_eq!(s.workspaces[1].name, "Labs");
    assert_eq!(s.workspaces[1].role, "owner");
    let boot = l.bootstrap().await;
    assert!(
        boot.conversations
            .iter()
            .any(|c| c.name.as_deref() == Some("general"))
    );
    assert!(boot.policies.can("manage_workspace"));
    assert_eq!(boot.members.len(), 1);

    let all = a.get("/v1/admin/workspaces").await;
    all.expect(200);
    assert_eq!(all.json()["items"].as_array().unwrap().len(), 2);
    assert_eq!(all.json()["items"][1]["members"], 1);
    // Members neither list nor create, unless the organisation says so.
    b.get("/v1/admin/workspaces")
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let e = b
        .post_json("/v1/admin/workspaces", &json!({ "name": "Mine" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "create_workspace");
    b.patch_json(
        "/v1/admin/org",
        &json!({ "members_create_workspaces": true }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    a.patch_json(
        "/v1/admin/org",
        &json!({ "members_create_workspaces": true }),
    )
    .await
    .expect(200);
    assert_eq!(
        a.get("/v1/admin/org").await.json()["members_create_workspaces"],
        true
    );
    b.post_json("/v1/admin/workspaces", &json!({ "name": "Mine" }))
        .await
        .expect(201);
    assert_eq!(session(&b).await.workspaces.len(), 2);
    // Names are validated.
    a.post_json("/v1/admin/workspaces", &json!({ "name": "  " }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let _ = l;
}

#[tokio::test]
async fn nothing_of_another_workspace_resolves() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let l = labs(&srv, &a).await;
    let a_gen = a.conversation("general").await;
    let l_gen = l.conversation("general").await;
    let m_a = a.post(&a_gen.id, "in the main workspace").await;
    let m_l = l.post(&l_gen.id, "in labs").await;

    // Bob is not in Labs: every path answers 404.
    for (method, path) in [
        ("GET", "/bootstrap".to_owned()),
        ("GET", "/conversations".to_owned()),
        ("GET", format!("/conversations/{}/messages", l_gen.id)),
        (
            "GET",
            format!("/conversations/{}/messages/{}", l_gen.id, m_l.ts),
        ),
        ("GET", "/members".to_owned()),
        ("GET", "/counts".to_owned()),
        ("GET", "/settings".to_owned()),
        ("GET", "/emoji".to_owned()),
        ("GET", "/user-groups".to_owned()),
        ("GET", "/threads".to_owned()),
        ("GET", "/search/messages?query=labs".to_owned()),
        ("GET", "/webhooks".to_owned()),
    ] {
        let r = b
            .send(
                reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
                &format!("/v1/workspaces/{}{path}", l.ws),
                None,
            )
            .await;
        assert_eq!(
            r.status,
            404,
            "{path}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    b.post_json(
        &format!(
            "/v1/workspaces/{}/conversations/{}/messages",
            l.ws, l_gen.id
        ),
        &json!({ "text": "x" }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    assert!(b.try_events_on(&l.ws).await.is_err(), "no socket");

    // Ids of one workspace never resolve in the other, even for a member of
    // both.
    let both = a.clone();
    both.get(&a.wpath(&format!("/conversations/{}/messages/{}", l_gen.id, m_l.ts)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    both.get(&l.wpath(&format!("/conversations/{}/messages/{}", a_gen.id, m_a.ts)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    both.post_resp_on(&l.ws, &a_gen.id, "wrong workspace")
        .await
        .expect_error(404, ErrorCode::NotFound);
    let hits = l.get(&l.wpath("/search/messages?query=main")).await.json();
    assert!(!hits.to_string().contains("main workspace"));
    // Each workspace lists its own members and conversations only.
    assert_eq!(l.bootstrap().await.members.len(), 1);
    assert!(a.bootstrap().await.members.len() >= 3);
    let names: Vec<_> = l
        .bootstrap()
        .await
        .conversations
        .into_iter()
        .filter_map(|c| c.name)
        .collect();
    assert_eq!(names, vec!["general".to_owned()]);
}

#[tokio::test]
async fn events_never_cross_workspaces() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let l = labs(&srv, &a).await;
    let a_gen = a.conversation("general").await;
    let l_gen = l.conversation("general").await;
    let mut ea = a.live().await;
    let mut el = l.live().await;
    a.post(&a_gen.id, "main only").await;
    let main = ea.settle().await;
    let labs_seen = el.settle().await;
    assert!(has(&main, "message_posted"));
    assert!(!has(&labs_seen, "message_posted"), "nothing crossed");
    l.post(&l_gen.id, "labs only").await;
    assert!(has(&el.settle().await, "message_posted"));
    assert!(!has(&ea.settle().await, "message_posted"));
    // A setting of one workspace does not reach the other's sockets.
    l.patch_settings(&json!({ "name": "Labs 2" }))
        .await
        .expect(200);
    assert!(has(&el.settle().await, "workspace_updated"));
    assert!(!has(&ea.settle().await, "workspace_updated"));
    // Policies are per workspace.
    l.set_perm("create_channel", "owners").await;
    assert_eq!(
        a.settings().await["permissions"]["create_channel"],
        "members"
    );
}

#[tokio::test]
async fn joining_by_invite_and_leaving() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let l = labs(&srv, &a).await;
    let invite = |body: Value| {
        let l = l.clone();
        async move {
            let r = l.post_json(&l.wpath("/admin/invites"), &body).await;
            r.expect(201);
            let url = r.json()["url"].as_str().unwrap().to_owned();
            (
                r.json()["id"].as_str().unwrap().to_owned(),
                url.rsplit('/').next().unwrap().to_owned(),
            )
        }
    };
    let (id, token) = invite(json!({ "role": "member" })).await;
    let mut ea = l.live().await;
    let r = b
        .post_json("/v1/invites/accept", &json!({ "token": token }))
        .await;
    r.expect(200);
    assert_eq!(r.json()["name"], "Labs");
    assert_eq!(r.json()["role"], "member");
    assert_eq!(session(&b).await.workspaces.len(), 2);
    assert!(has(&ea.settle().await, "member_updated"));
    // The invite counts a use; the same person cannot join twice.
    b.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect_error(409, ErrorCode::Conflict);
    let list = l.get(&l.wpath("/admin/invites")).await.json();
    assert_eq!(list["items"][0]["uses"], 1);
    let _ = id;
    // A guest invite makes a guest; an invite for another address is refused.
    let (_, gtoken) = invite(json!({ "role": "guest" })).await;
    let c = srv.client("carol").await;
    c.post_json("/v1/invites/accept", &json!({ "token": gtoken }))
        .await
        .expect(200);
    let cl = c.on(&l.ws);
    assert!(!cl.bootstrap().await.policies.can("create_channel"));
    let (_, mine) = invite(json!({ "email": "somebody@example.org" })).await;
    let d = srv.client("alice").await;
    d.post_json("/v1/invites/accept", &json!({ "token": mine }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Unknown token.
    b.post_json("/v1/invites/accept", &json!({ "token": "nope" }))
        .await
        .expect_error(404, ErrorCode::NotFound);

    // Leaving: the workspace disappears for Bob and the main one stays.
    let bl = b.on(&l.ws);
    let mut eb = bl.live().await;
    bl.post_json(&bl.wpath("/leave"), &json!({}))
        .await
        .expect(204);
    assert_eq!(eb.close_code().await, Some(4003));
    assert_eq!(session(&b).await.workspaces.len(), 1);
    b.bootstrap().await;
    // The only owner of Labs cannot.
    l.post_json(&l.wpath("/leave"), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
}

#[tokio::test]
async fn expired_revoked_and_used_up_invites_are_gone() {
    let c = clock();
    let srv = start_clocked(c.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let l = labs(&srv, &a).await;
    let make = |body: Value| {
        let l = l.clone();
        async move {
            let r = l.post_json(&l.wpath("/admin/invites"), &body).await;
            r.expect(201);
            let url = r.json()["url"].as_str().unwrap().to_owned();
            (
                r.json()["id"].as_str().unwrap().to_owned(),
                url.rsplit('/').next().unwrap().to_owned(),
            )
        }
    };
    let (_, short) = make(json!({ "expires_in_s": 120 })).await;
    let (rid, revoked) = make(json!({})).await;
    let (_, once) = make(json!({ "max_uses": 1 })).await;
    srv.advance(&c, 121);
    b.post_json("/v1/invites/accept", &json!({ "token": short }))
        .await
        .expect_error(410, ErrorCode::Gone);
    l.delete(&l.wpath(&format!("/admin/invites/{rid}")))
        .await
        .expect(204);
    b.post_json("/v1/invites/accept", &json!({ "token": revoked }))
        .await
        .expect_error(410, ErrorCode::Gone);
    srv.client("carol")
        .await
        .post_json("/v1/invites/accept", &json!({ "token": once }))
        .await
        .expect(200);
    b.post_json("/v1/invites/accept", &json!({ "token": once }))
        .await
        .expect_error(410, ErrorCode::Gone);
}

type Link =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn open_link(join: &Join) -> Link {
    let t = join
        .transports
        .iter()
        .find(|t| t.kind == "websocket")
        .expect("a websocket transport")
        .clone();
    let (mut ws, _) = tokio_tungstenite::connect_async(&t.url)
        .await
        .expect("connect");
    ws.send(Ws::Text(t.ticket.clone().into()))
        .await
        .expect("send the ticket");
    let first = ws.next().await.expect("a packet").expect("a packet");
    assert!(matches!(first, Ws::Binary(_)), "{first:?}");
    ws
}

async fn close_code(ws: &mut Link) -> Option<u16> {
    loop {
        match tokio::time::timeout(Duration::from_secs(3), ws.next()).await {
            Ok(Some(Ok(Ws::Close(f)))) => {
                return Some(f.map_or(1005, |f| u16::from(f.code)));
            }
            Ok(Some(Ok(_))) => continue,
            _ => return None,
        }
    }
}

#[tokio::test]
async fn deleting_a_workspace_ends_its_calls_and_cuts_their_media() {
    let srv = start_clocked(clock(), |cfg| {
        cfg.relay = Some(RelayConfig::default());
    })
    .await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let labs = a
        .post_json("/v1/admin/workspaces", &json!({ "name": "Labs" }))
        .await
        .expect(201)
        .json();
    let ws = labs["id"].as_str().unwrap().to_owned();
    srv.storage()
        .add_workspace_member(&ws, &b.user_id, "member")
        .unwrap();
    let (la, lb) = (a.on(&ws), b.on(&ws));
    let g = la.conversation("general").await;
    let started: StartCallResponse = la.call_start(&g.id, &json!({})).await.typed();
    let call = started.call.id.clone();
    let joined: StartCallResponse = lb.call_action(&call, "join").await.typed();
    let mut wa = open_link(&started.join).await;
    let mut wb = open_link(&joined.join).await;

    let org = srv.state.resolver.resolve(None, "/").expect("org").org_id;
    let relay = srv.state.features.relay().expect("the relay");
    for _ in 0..100 {
        if relay.members(&org, &call).len() == 2 {
            break;
        }
        sleep_ms(20).await;
    }
    assert_eq!(relay.members(&org, &call).len(), 2, "both are on the relay");

    let body = serde_json::to_vec(&json!({ "password": GOOD_PASSWORD })).unwrap();
    a.send(
        reqwest::Method::DELETE,
        &format!("/v1/admin/workspaces/{ws}"),
        Some(body),
    )
    .await
    .expect(200);

    assert_eq!(
        close_code(&mut wa).await,
        Some(CLOSE_MEDIA_ENDED),
        "the call's first media session closes"
    );
    assert_eq!(
        close_code(&mut wb).await,
        Some(CLOSE_MEDIA_ENDED),
        "the call's second media session closes"
    );
    assert!(
        relay.members(&org, &call).is_empty(),
        "the relay room is gone"
    );

    // Within the grace period the workspace comes back, and its call reads ended.
    a.post_json(&format!("/v1/admin/workspaces/{ws}/restore"), &json!({}))
        .await
        .expect(200);
    let got: protocol::Call = la.wget(&format!("/calls/{call}")).await.typed();
    assert!(got.ended.is_some(), "the call ended with its workspace");
    assert!(got.participants.is_empty());
}

async fn delete_ws(c: &Client, ws: &str, password: &str) -> common::http::Resp {
    c.send(
        reqwest::Method::DELETE,
        &format!("/v1/admin/workspaces/{ws}"),
        Some(serde_json::to_vec(&json!({ "password": password })).unwrap()),
    )
    .await
}

async fn restore_ws(c: &Client, ws: &str) -> common::http::Resp {
    c.post_json(&format!("/v1/admin/workspaces/{ws}/restore"), &json!({}))
        .await
}

/// Labs: alice owns it, carol is a member and bob is in it only.
async fn labs_with_bob_only(srv: &TestServer, a: &Client, b: &Client, c: &Client) -> Client {
    let labs = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Labs"}))
        .await
        .expect(201)
        .json();
    let id = labs["id"].as_str().unwrap().to_owned();
    srv.storage()
        .add_workspace_member(&id, &c.user_id, "member")
        .unwrap();
    srv.storage()
        .add_workspace_member(&id, &b.user_id, "member")
        .unwrap();
    a.wdelete(&format!("/admin/members/{}", b.user_id))
        .await
        .expect(204);
    a.on(&id)
}

fn listed(items: &Value, id: &str) -> Option<Value> {
    items["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == id)
        .cloned()
}

#[tokio::test]
async fn a_deleted_workspace_refuses_everything_at_once_and_can_be_restored() {
    let clk = common::convs_people::clock();
    let srv = common::auth::start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let labs = labs_with_bob_only(&srv, &a, &b, &c).await;
    let g = labs.conversation("general").await;
    let msg = labs.post(&g.id, "hello labs").await;
    let mut live = c.on(&labs.ws).live().await;

    // Rights and proof: a member may not, and the password is checked.
    delete_ws(&c, &labs.ws, "x")
        .await
        .expect_error(403, ErrorCode::Forbidden);
    delete_ws(&a, &labs.ws, "wrong password").await.expect(403);
    assert!(c.on(&labs.ws).get(&labs.wpath("/bootstrap")).await.status == 200);

    let r = delete_ws(&a, &labs.ws, GOOD_PASSWORD).await;
    r.expect(200);
    let v = r.json();
    assert_eq!(v["id"], json!(labs.ws));
    assert_eq!(v["deleted_at"], json!(common::convs_people::T0));
    assert_eq!(
        v["purge_at"],
        json!(common::convs_people::T0 + 7 * DAY * common::convs_people::SEC)
    );

    // Every route of the workspace is refused, for its owner and members alike.
    for who in [&a, &c, &b] {
        let w = who.on(&labs.ws);
        assert_eq!(w.get(&w.wpath("/bootstrap")).await.status, 404);
        assert_eq!(
            w.get(&w.wpath(&format!("/conversations/{}/messages", g.id)))
                .await
                .status,
            404
        );
        assert_eq!(
            w.post_json(
                &w.wpath(&format!("/conversations/{}/messages", g.id)),
                &json!({"text": "x"})
            )
            .await
            .status,
            404
        );
    }
    // The socket closed, the session no longer lists it, the other workspace works.
    assert!(live.close_code().await.is_some());
    let s = c.get("/v1/session").await.expect(200).json();
    let ids: Vec<&str> = s["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![a.ws.as_str()]);
    c.get(&c.wpath("/bootstrap")).await.expect(200);
    // The organisation's list shows it as deleted, with the end of the grace period.
    let all = a.get("/v1/admin/workspaces").await.expect(200).json();
    let row = listed(&all, &labs.ws).unwrap();
    assert_eq!(row["deleted_at"], json!(common::convs_people::T0));
    assert_eq!(row["purge_at"], v["purge_at"]);
    // The only workspace left cannot go.
    delete_ws(&a, &a.ws, GOOD_PASSWORD)
        .await
        .expect_error(409, ErrorCode::Conflict);
    // Deleting twice is refused.
    delete_ws(&a, &labs.ws, GOOD_PASSWORD)
        .await
        .expect_error(404, ErrorCode::NotFound);

    // Restore within the grace period: only an owner, and everything is back.
    restore_ws(&c, &labs.ws)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    srv.advance(&clk, 3 * DAY);
    restore_ws(&a, &labs.ws).await.expect(200);
    let w = c.on(&labs.ws);
    let got = w
        .get(&w.wpath(&format!("/conversations/{}/messages?limit=10", g.id)))
        .await
        .expect(200)
        .json();
    assert!(
        got["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["ts"] == json!(msg.ts)),
        "{got}"
    );
    let members = a
        .on(&labs.ws)
        .get(&labs.wpath("/admin/members"))
        .await
        .expect(200)
        .json();
    assert_eq!(members["items"].as_array().unwrap().len(), 3);
    let all = a.get("/v1/admin/workspaces").await.expect(200).json();
    assert!(listed(&all, &labs.ws).unwrap()["deleted_at"].is_null());
    restore_ws(&a, &labs.ws)
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn after_the_grace_period_the_workspace_is_gone_for_good() {
    let clk = common::convs_people::clock();
    let srv = common::auth::start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let labs = labs_with_bob_only(&srv, &a, &b, &c).await;
    delete_ws(&a, &labs.ws, GOOD_PASSWORD).await.expect(200);
    srv.advance(&clk, 7 * DAY + 5);
    // Whether or not the purge has run yet, the time to restore is over:
    // `410` before the purge, `404` once it has removed the workspace.
    let r = restore_ws(&a, &labs.ws).await;
    assert!(r.status == 410 || r.status == 404, "{}", r.status);
    let mut gone = false;
    for _ in 0..200 {
        let all = a.get("/v1/admin/workspaces").await.expect(200).json();
        if listed(&all, &labs.ws).is_none() {
            gone = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(gone, "the purge job did not run");
    restore_ws(&a, &labs.ws)
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn a_deleted_workspace_refuses_webhooks_bots_and_scheduled_posts() {
    let clk = common::convs_people::clock();
    let srv = common::auth::start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let labs = labs_with_bob_only(&srv, &a, &b, &c).await;
    let g = labs.conversation("general").await;
    // A webhook, a bot with a token, and a post scheduled for tomorrow.
    let hook = labs
        .post_json(
            &labs.wpath("/webhooks"),
            &json!({ "conversation": g.id, "name": "Deploys" }),
        )
        .await
        .expect(201)
        .json();
    let url = hook["url"].as_str().unwrap().to_owned();
    let hook_path = url.strip_prefix(&a.base).unwrap().to_owned();
    let (_, bot) = full_bot(&srv, &labs, "watcher", Some(&g.id)).await;
    labs.sched_new(
        &g.id,
        "tomorrow",
        common::convs_people::T0 + DAY * common::convs_people::SEC,
    )
    .await
    .expect(201);
    a.without_token()
        .post_json(&hook_path, &json!({"text": "before"}))
        .await
        .expect(201);

    delete_ws(&a, &labs.ws, GOOD_PASSWORD).await.expect(200);
    assert_eq!(
        a.without_token()
            .post_json(&hook_path, &json!({"text": "after"}))
            .await
            .status,
        404
    );
    let w = bot.on(&labs.ws);
    assert_eq!(w.get(&w.wpath("/bootstrap")).await.status, 404);
    // The scheduled post does not go out while the workspace is deleted.
    srv.advance(&clk, 2 * DAY);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    restore_ws(&a, &labs.ws).await.expect(200);
    let got = labs
        .get(&labs.wpath(&format!("/conversations/{}/messages?limit=50", g.id)))
        .await
        .expect(200)
        .json();
    let texts: Vec<&str> = got["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["text"].as_str())
        .collect();
    assert!(texts.contains(&"before"), "{texts:?}");
    assert!(!texts.contains(&"tomorrow"), "{texts:?}");
    assert!(!texts.contains(&"after"), "{texts:?}");
}

/// `(table, column)` of every column named `column` in the schema, and a
/// counter of the rows holding `value` there; the same for either back end.
struct Probe {
    lite: Option<rusqlite::Connection>,
    pg: Option<postgres::Client>,
}

impl Probe {
    fn open(srv: &TestServer) -> Self {
        match srv.pg_db() {
            Some(db) => Self {
                lite: None,
                pg: Some(db.cfg.connect().unwrap()),
            },
            None => Self {
                lite: Some(rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap()),
                pg: None,
            },
        }
    }

    fn tables_with(&mut self, column: &str) -> Vec<String> {
        if let Some(c) = &self.lite {
            let tables: Vec<String> = c
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            tables
                .into_iter()
                .filter(|t| {
                    c.prepare(&format!("SELECT name FROM pragma_table_info('{t}')"))
                        .unwrap()
                        .query_map([], |r| r.get::<_, String>(0))
                        .unwrap()
                        .any(|n| n.unwrap() == column)
                })
                .collect()
        } else {
            self.pg
                .as_mut()
                .unwrap()
                .query(
                    "SELECT table_name FROM information_schema.columns
                     WHERE table_schema = current_schema() AND column_name = $1 ORDER BY 1",
                    &[&column],
                )
                .unwrap()
                .iter()
                .map(|r| r.get(0))
                .collect()
        }
    }

    fn count(&mut self, table: &str, column: &str, value: &str) -> i64 {
        let q = format!("SELECT count(*) FROM \"{table}\" WHERE \"{column}\" = ");
        if let Some(c) = &self.lite {
            c.query_row(&format!("{q}?1"), [value], |r| r.get(0))
                .unwrap()
        } else {
            self.pg
                .as_mut()
                .unwrap()
                .query_one(&format!("{q}$1"), &[&value])
                .unwrap()
                .get(0)
        }
    }

    fn count_like(&mut self, table: &str, column: &str, needle: &str) -> i64 {
        let like = format!("%{needle}%");
        let q = format!("SELECT count(*) FROM \"{table}\" WHERE \"{column}\" LIKE ");
        if let Some(c) = &self.lite {
            c.query_row(&format!("{q}?1"), [&like], |r| r.get(0))
                .unwrap()
        } else {
            self.pg
                .as_mut()
                .unwrap()
                .query_one(&format!("{q}$1"), &[&like])
                .unwrap()
                .get(0)
        }
    }
}

fn on_thread<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| s.spawn(f).join().unwrap())
}

#[tokio::test]
async fn the_purge_removes_every_row_and_blob_of_the_workspace() {
    let clk = common::convs_people::clock();
    let srv = common::auth::start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let labs = labs_with_bob_only(&srv, &a, &b, &c).await;
    let g = labs.conversation("general").await;
    let side = labs.create_channel("side", "channel", &[]).await;
    let m1 = labs.post(&g.id, "first").await;
    labs.post_resp(&g.id, &json!({"text": "reply", "thread_root": m1.ts}))
        .await
        .expect(201);
    labs.react(&g.id, m1.ts, ":tada:").await.expect(204);
    labs.pin(&g.id, m1.ts).await.expect(204);
    // Files: bytes only Labs holds, and bytes the main workspace holds too.
    let own = labs
        .upload(
            "own.txt",
            "text/plain",
            b"only labs has these bytes".to_vec(),
        )
        .await;
    let shared_l = labs
        .upload(
            "s.txt",
            "text/plain",
            b"both workspaces hold these".to_vec(),
        )
        .await;
    let shared_m = a
        .upload(
            "s.txt",
            "text/plain",
            b"both workspaces hold these".to_vec(),
        )
        .await;
    labs.post_with_files(&side.id, "files", &[&own.id, &shared_l.id])
        .await
        .expect(201);
    labs.post_json(
        &labs.wpath("/webhooks"),
        &json!({"conversation": g.id, "name": "Hook"}),
    )
    .await
    .expect(201);
    labs.wpost(
        "/user-groups",
        &json!({"handle": "writers", "name": "Writers", "member_ids": [c.user_id]}),
    )
    .await
    .expect(201);
    labs.sched_new(
        &g.id,
        "later",
        common::convs_people::T0 + 3 * DAY * common::convs_people::SEC,
    )
    .await
    .expect(201);
    let (_, _bot) = full_bot(&srv, &labs, "watcher", Some(&g.id)).await;

    // An unattached file would be discarded as an orphan by then.
    let main_g = a.conversation("general").await;
    a.post_with_files(&main_g.id, "kept", &[&shared_m.id])
        .await
        .expect(201);
    let st = srv.storage();
    let (own_sha, shared_sha) = {
        let fs = parla_server::store::files_of(&*st).unwrap();
        (
            fs.file_blob(&labs.ws, &a.user_id, &own.id).unwrap().sha256,
            fs.file_blob(&labs.ws, &a.user_id, &shared_l.id)
                .unwrap()
                .sha256,
        )
    };
    let blobs = parla_server::store::files_of(&*st)
        .unwrap()
        .blobs()
        .unwrap();
    assert!(blobs.exists(&own_sha).unwrap());

    delete_ws(&a, &labs.ws, GOOD_PASSWORD).await.expect(200);
    srv.advance(&clk, 7 * DAY + 5);
    let mut done = false;
    for _ in 0..400 {
        let all = a.get("/v1/admin/workspaces").await.expect(200).json();
        if listed(&all, &labs.ws).is_none() {
            done = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(done, "the purge job did not run");

    // The bytes only Labs held are gone; the shared ones and main stay.
    // The rows go in one write and the bytes right after it, so the list
    // can show the workspace gone a moment before its bytes are.
    for _ in 0..400 {
        if !blobs.exists(&own_sha).unwrap() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(!blobs.exists(&own_sha).unwrap());
    assert!(blobs.exists(&shared_sha).unwrap());
    assert_eq!(
        a.content_resp(&shared_m.id, "", &[]).await.body,
        b"both workspaces hold these"
    );
    a.get(&a.wpath("/bootstrap")).await.expect(200);

    let (ws, convs) = (labs.ws.clone(), vec![g.id.clone(), side.id.clone()]);
    let left = on_thread(move || {
        let mut p = Probe::open(&srv);
        let mut left: Vec<String> = vec![];
        assert!(
            p.tables_with("workspace").len() > 30,
            "the schema was not read"
        );
        // Every table with a `workspace` column, from the schema.
        for t in p.tables_with("workspace") {
            let n = p.count(&t, "workspace", &ws);
            if n > 0 {
                left.push(format!("{t}.workspace: {n}"));
            }
        }
        if p.count("workspaces", "id", &ws) > 0 {
            left.push("workspaces.id".into());
        }
        // Every table keyed by a conversation of the workspace.
        for t in p.tables_with("conversation") {
            for conv in &convs {
                let n = p.count(&t, "conversation", conv);
                if n > 0 {
                    left.push(format!("{t}.conversation: {n}"));
                }
            }
        }
        // Jobs that name the workspace.
        let n = p.count_like("jobs", "payload_json", &ws);
        if n > 0 {
            left.push(format!("jobs: {n}"));
        }
        left
    });
    assert!(left.is_empty(), "rows left behind: {left:?}");
}

#[test]
fn the_purge_knows_every_table_that_carries_a_workspace() {
    // The tables the purge handles are a public list: a table added later
    // that carries a workspace and is not in it fails here.
    let known: std::collections::BTreeSet<&str> = parla_server::store::WORKSPACE_TABLES
        .iter()
        .copied()
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    drop(
        parla_server::store::SqlStorage::open(&path, parla_server::store::OpenOptions::default())
            .unwrap(),
    );
    let c = rusqlite::Connection::open(&path).unwrap();
    let tables: Vec<String> = c
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut missing = vec![];
    for t in tables {
        let has = c
            .prepare(&format!("SELECT name FROM pragma_table_info('{t}')"))
            .unwrap()
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .any(|n| n.unwrap() == "workspace");
        if has && !known.contains(t.as_str()) && t != "workspaces" {
            missing.push(t);
        }
    }
    assert!(missing.is_empty(), "the purge does not handle: {missing:?}");
}

#[test]
fn the_command_line_deletes_and_restores_a_workspace() {
    use parla_server::store::{OpenOptions, SqlStorage, sql};
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let pw = d.path().join("pw");
    std::fs::write(&pw, "correct horse battery staple\n").unwrap();
    let (code, err) = run_cli(
        &data,
        &[
            "admin",
            "create-owner",
            "--handle",
            "owner",
            "--email",
            "owner@example.org",
            "--password-file",
            pw.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{err}");
    let (owner, main, labs) = {
        let st = SqlStorage::open(data.join("org.db"), OpenOptions::default()).unwrap();
        let owner = sql(&st).find_user_by_login("owner").unwrap().unwrap();
        let main = parla_server::store::Storage::list_workspaces(&st).unwrap()[0]
            .id
            .clone();
        let labs = sql(&st)
            .create_workspace_as(&owner.id, "Labs")
            .unwrap()
            .value
            .0
            .id;
        (owner.id, main, labs)
    };
    let _ = owner;
    let (code, err) = run_cli(&data, &["admin", "delete-workspace", &labs]);
    assert_eq!(code, 0, "{err}");
    // Not twice, and never the last one.
    assert_ne!(run_cli(&data, &["admin", "delete-workspace", &labs]).0, 0);
    let (code, err) = run_cli(&data, &["admin", "delete-workspace", &main]);
    assert_ne!(code, 0);
    assert!(err.contains("last workspace"), "{err}");
    let (code, err) = run_cli(&data, &["admin", "restore-workspace", &labs]);
    assert_eq!(code, 0, "{err}");
    assert_ne!(run_cli(&data, &["admin", "restore-workspace", &labs]).0, 0);
}

#[tokio::test]
async fn an_export_leaves_a_deleted_workspace_out() {
    if common::pg::sqlite_only("it runs the command line on the SQLite data directory") {
        return;
    }
    let clk = common::convs_people::clock();
    let srv = common::auth::start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let labs = labs_with_bob_only(&srv, &a, &b, &c).await;
    delete_ws(&a, &labs.ws, GOOD_PASSWORD).await.expect(200);
    let work = tempfile::tempdir().unwrap();
    let archive = work.path().join("a");
    let (code, err) = run_cli(srv.dir.path(), &["export", archive.to_str().unwrap()]);
    assert_eq!(code, 0, "{err}");
    let ws = std::fs::read_to_string(archive.join("workspaces.jsonl")).unwrap();
    assert!(!ws.contains(&labs.ws), "{ws}");
    assert!(ws.contains(&a.ws));
}

async fn delete_ws_with_owner_password(c: &Client, ws: &str) -> common::http::Resp {
    c.send(
        reqwest::Method::DELETE,
        &format!("/v1/admin/workspaces/{ws}"),
        Some(serde_json::to_vec(&json!({ "password": GOOD_PASSWORD })).unwrap()),
    )
    .await
}

/// Labs, a second workspace of alice's.
async fn labs_of(a: &Client) -> Client {
    let r = a
        .post_json("/v1/admin/workspaces", &json!({ "name": "Labs" }))
        .await;
    r.expect(201);
    a.on(r.json()["id"].as_str().unwrap())
}

/// A link invite of `ws` and its token.
async fn invite_token(ws: &Client) -> String {
    let r = ws
        .post_json(&ws.wpath("/admin/invites"), &json!({ "role": "member" }))
        .await;
    r.expect(201);
    r.json()["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned()
}

async fn member_ids(ws: &Client) -> Vec<String> {
    let v = ws.get(&ws.wpath("/admin/members")).await.expect(200).json();
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap_or_default().to_owned())
        .collect()
}

/// Every insert into `memberships`, and why it cannot reach a deleted
/// workspace:
/// `ops::add_workspace_member_with` (all invites, admin adds, bots: refuses a
/// deleted workspace), `ws_delete::restore_workspace` (copies back rows of the
/// deleted workspace itself, now tolerant of an existing row), the archive and
/// channel import paths (they create the workspace they fill in the same
/// transaction), and the migration tests (test data).
#[tokio::test]
async fn nobody_joins_a_deleted_workspace_and_restore_still_works() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let labs_of = labs_of(&a).await;
    srv.storage()
        .add_workspace_member(&labs_of.ws, &c.user_id, "member")
        .unwrap();
    let for_bob = invite_token(&labs_of).await;
    let for_carol = invite_token(&labs_of).await;
    let for_new = invite_token(&labs_of).await;
    delete_ws_with_owner_password(&a, &labs_of.ws)
        .await
        .expect(200);

    // A holder of the link: refused, and nothing is created.
    let r = b
        .post_json("/v1/invites/accept", &json!({ "token": for_bob }))
        .await;
    assert!(matches!(r.status, 404 | 410), "{} {:?}", r.status, r.body);
    // A former member holding a link: the same.
    let r = c
        .post_json("/v1/invites/accept", &json!({ "token": for_carol }))
        .await;
    assert!(matches!(r.status, 404 | 410), "{} {:?}", r.status, r.body);
    // A new account from a link: refused whole (no account is made).
    let hash = parla_server::auth::tokens::sha256_hex(&for_new);
    let made = sql(&*srv.storage()).accept_invite(
        &hash,
        NewUser {
            handle: "newcomer".into(),
            email: None,
            display_name: "Newcomer".into(),
            real_name: None,
            is_bot: false,
            org_role: String::new(),
        },
        "hash",
    );
    assert!(made.is_err());
    // The direct add of the operator and the admin paths.
    assert!(
        srv.storage()
            .add_workspace_member(&labs_of.ws, &b.user_id, "member")
            .is_err()
    );

    // The grace period is still open: the restore works and brings back the
    // people who were in, only them.
    restore_ws(&a, &labs_of.ws).await.expect(200);
    let ids = member_ids(&labs_of).await;
    assert!(
        ids.contains(&a.user_id) && ids.contains(&c.user_id),
        "{ids:?}"
    );
    assert!(!ids.contains(&b.user_id), "{ids:?}");
}

#[tokio::test]
async fn the_primary_owner_restores_a_workspace_they_deleted() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let labs_of = labs_of(&a).await;
    srv.storage()
        .add_workspace_member(&labs_of.ws, &c.user_id, "member")
        .unwrap();
    // Carol becomes the primary owner; she is not an organisation owner.
    labs_of
        .post_json(
            &labs_of.wpath("/admin/transfer-ownership"),
            &json!({ "user_id": c.user_id }),
        )
        .await
        .expect(204);
    sql(&*srv.storage())
        .delete_workspace(&labs_of.ws, Some(&c.user_id))
        .expect("the primary owner deletes");
    sql(&*srv.storage())
        .restore_workspace(&labs_of.ws, Some(&c.user_id))
        .expect("and restores");
}

#[tokio::test]
async fn jobs_that_point_at_rows_leave_with_their_workspace() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let labs_of = labs_of(&a).await;
    let lg = labs_of.conversation("general").await;
    let mg = a.conversation("general").await;
    labs_of
        .sched_new(&lg.id, "labs later", T0 + 2 * DAY * SEC)
        .await
        .expect(201);
    a.sched_new(&mg.id, "main much later", T0 + 30 * DAY * SEC)
        .await
        .expect(201);
    assert_eq!(
        sql(&*srv.storage()).jobs_of_kind("scheduled_send").unwrap(),
        2
    );
    delete_ws_with_owner_password(&a, &labs_of.ws)
        .await
        .expect(200);
    srv.advance(&clk, 7 * DAY + 5);
    let mut gone = false;
    for _ in 0..200 {
        let all = a.get("/v1/admin/workspaces").await.expect(200).json();
        if !all["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"] == labs_of.ws.as_str())
        {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(gone, "the purge job did not run");
    assert_eq!(
        sql(&*srv.storage()).jobs_of_kind("scheduled_send").unwrap(),
        1,
        "the labs job went with it, the main one stayed"
    );
}
