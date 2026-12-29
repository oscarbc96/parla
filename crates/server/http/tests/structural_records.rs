//! The records of what comes and goes in a workspace: workspaces,
//! conversations, guests, invites, apps, bots, tokens, webhooks and
//! subscriptions, and the same requests when they are refused.
//!
//! Every name, address and text these tests type holds the word `hush`.

use parla_server_ext::Actor;
use serde_json::{Value, json};
use server_http::store::sql;
use test_support as common;

use common::accounts::{grant_for, new_ws};
use common::adm::{pat_client, uid};
use common::apps::CB;
use common::auth::{
    Browser, GOOD_PASSWORD, clock, give_password, start, start_clocked, start_with,
};
use common::auto::{Answer, allow_receiver, bot_client, make_bot, start_receiver};
use common::convs_people::poll;
use common::http::{Client, Resp, TestServer};

use crate::admin_records::Log;
use crate::integrations::{install, install_code, register, server};
use crate::sign_in_records::{CLIENT, behind_proxy};

const DAY: u64 = 86_400;
/// A guest's last day, far enough for any clock.
const LAST_DAY: u64 = 4_102_444_800_000_000;

/// The lines since the last call. Each record came with a request, so it has
/// the caller's address, and none holds a typed word, a link or a secret.
fn lines(log: &mut Log) -> Vec<String> {
    let records = log.records();
    for r in &records {
        assert!(r.action.source_ip.is_some(), "no address: {r:?}");
    }
    let all = format!("{records:?}").to_lowercase();
    for hidden in ["hush", "://", "ics_", "whsec_", "4102444800"] {
        assert!(!all.contains(hidden), "{hidden} in {all}");
    }
    records.iter().map(|r| log.line(r)).collect()
}

fn id_of(r: &Resp, status: u16) -> String {
    r.expect(status);
    r.json()["id"].as_str().unwrap().to_owned()
}

async fn delete_ws(c: &Client, ws: &str) -> Resp {
    let body = json!({ "password": GOOD_PASSWORD }).to_string();
    let path = format!("/v1/admin/workspaces/{ws}");
    c.send(reqwest::Method::DELETE, &path, Some(body.into()))
        .await
}

#[tokio::test]
async fn a_workspace_is_recorded_from_its_creation_to_its_purge() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let mut log = Log::open(&srv, &a);
    let labs = new_ws(&a, "Hush labs").await;
    log.name(&labs.ws, "labs");
    log.name(&labs.conversation("general").await.id, "general");
    delete_ws(&a, &labs.ws).await.expect(200);
    let restore = format!("/v1/admin/workspaces/{}/restore", labs.ws);
    a.post_json(&restore, &json!({})).await.expect(200);
    delete_ws(&a, &labs.ws).await.expect(200);
    assert_eq!(
        lines(&mut log),
        [
            "workspace.created ok alice -> workspace:labs @labs",
            "member.joined ok alice -> member:alice @labs role=owner",
            "conversation.created ok alice -> conversation:general @labs kind=channel",
            "workspace.deleted ok alice -> workspace:labs @labs",
            "workspace.restored ok alice -> workspace:labs @labs",
            "workspace.deleted ok alice -> workspace:labs @labs",
        ]
    );
    // The clock purges it, not a request: that record has no address.
    srv.advance(&clk, 7 * DAY + 5);
    let purged = poll("the purge", || {
        let l = log.lines();
        async move { (!l.is_empty()).then_some(l) }
    })
    .await;
    assert_eq!(
        purged,
        ["workspace.purged ok system -> workspace:labs @labs"]
    );
}

#[tokio::test]
async fn a_conversation_is_recorded_from_its_creation_to_its_deletion() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (bob, carol) = (uid(&srv, "bob"), uid(&srv, "carol"));
    let mut log = Log::open(&srv, &a);
    // The creator manages the channel: the creation record names them.
    let conv = b.create_channel("hush-plans", "channel", &[&carol]).await;
    log.name(&conv.id, "plans");
    let path = format!("/conversations/{}", conv.id);
    // Doing the same again, and a topic, change nothing that is recorded.
    for change in [
        json!({ "name": "hush-goals" }),
        json!({ "name": "hush-goals", "topic": "hush topic", "is_archived": false }),
        json!({ "is_archived": true }),
        json!({ "is_archived": true }),
        json!({ "is_archived": false }),
        json!({ "kind": "private" }),
        json!({ "kind": "private" }),
    ] {
        b.wpatch(&path, &change).await.expect(200);
    }
    a.wdelete(&path).await.expect(204);
    let did = |what: &str| format!("conversation.{what}");
    assert_eq!(
        lines(&mut log),
        [
            did("created ok bob -> conversation:plans @ws kind=channel"),
            did("renamed ok bob -> conversation:plans @ws"),
            did("archived ok bob -> conversation:plans @ws"),
            did("unarchived ok bob -> conversation:plans @ws"),
            did("converted ok bob -> conversation:plans @ws new_kind=private old_kind=channel"),
            did("deleted ok alice -> conversation:plans @ws kind=private"),
        ]
    );

    // Direct and group messages leave no record until one becomes a channel.
    let r = a.direct(&[&bob, &carol]).await;
    assert!(r.status < 300, "{}", r.status);
    let group = r.json()["id"].as_str().unwrap().to_owned();
    log.name(&group, "group");
    assert_eq!(lines(&mut log), Vec::<String>::new());
    let body = json!({ "kind": "private", "name": "hush-group" });
    a.patch_conv(&group, &body).await.expect(200);
    assert_eq!(
        lines(&mut log),
        [did(
            "converted ok alice -> conversation:group @ws new_kind=private old_kind=group"
        )]
    );
}

#[tokio::test]
async fn a_guests_expiry_and_kind_are_recorded_without_the_date() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let labs = new_ws(&a, "Hush labs").await;
    let carol = uid(&srv, "carol");
    srv.storage()
        .add_workspace_member(&labs.ws, &carol, "guest")
        .unwrap();
    let mut log = Log::open(&srv, &a);
    log.name(&labs.ws, "labs");
    for change in [
        json!({ "guest_expires": LAST_DAY }),
        json!({ "guest_expires": LAST_DAY, "guest_kind": "multi" }),
        json!({ "guest_kind": "single" }),
        json!({ "guest_expires": null }),
    ] {
        labs.patch_member(&carol, &change).await.expect(200);
    }
    assert_eq!(
        lines(&mut log),
        [
            "member.guest_expiry_changed ok alice -> member:carol @labs",
            "member.guest_kind_changed ok alice -> member:carol @labs new_kind=single old_kind=multi",
            "member.guest_expiry_changed ok alice -> member:carol @labs",
        ]
    );
}

#[tokio::test]
async fn invites_and_the_decisions_on_requests_are_recorded() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let labs = new_ws(&a, "Hush labs").await;
    let mut log = Log::open(&srv, &a);
    log.name(&labs.ws, "labs");
    let body = json!({ "role": "member" });
    let inv = id_of(&labs.wpost("/admin/invites", &body).await, 201);
    let gone = id_of(&labs.wpost("/admin/invites", &body).await, 201);
    log.name(&inv, "first");
    log.name(&gone, "second");
    let resend = format!("/v1/admin/invites/{inv}/resend");
    let r = a.post_json(&resend, &json!({})).await;
    r.expect(200);
    let url = r.json()["url"].as_str().unwrap().to_owned();
    // Too soon for another: nothing happened.
    a.post_json(&resend, &json!({})).await.expect(429);
    let token = url.rsplit('/').next().unwrap();
    b.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect(200);
    let path = format!("/admin/invites/{gone}");
    labs.wdelete(&path).await.expect(204);
    labs.wdelete(&path).await.expect(404);
    let got = lines(&mut log);
    assert_eq!(
        got,
        [
            "invite.created ok alice -> invite:first @labs role=member",
            "invite.created ok alice -> invite:second @labs role=member",
            "invite.resent ok alice -> invite:first @labs",
            "member.joined ok bob -> member:bob @labs role=member",
            "invite.accepted ok bob -> invite:first @labs",
            "invite.revoked ok alice -> invite:second @labs",
        ]
    );
    assert!(!got.concat().contains(token));

    for (n, verb) in ["approve", "deny"].into_iter().enumerate() {
        let body = json!({ "email": format!("hush{n}@example.org"), "reason": "hush" });
        let req = id_of(&b.wpost("/invite-requests", &body).await, 201);
        log.name(&req, "ask");
        let path = format!("/invite-requests/{req}/{verb}");
        let r = a.wpost(&path, &json!({})).await;
        r.expect(200);
        if let Some(inv) = r.json()["invite_id"].as_str() {
            log.name(inv, "third");
        }
    }
    let mut got = lines(&mut log);
    // The id of the invite is the store's own; the answer need not show it.
    let made = got.remove(0);
    assert!(made.starts_with("invite.created ok alice -> invite:"));
    assert!(
        got[0].starts_with("invite_request.approved ok alice -> invite_request:ask @ws invite=")
    );
    assert_eq!(
        got[1..],
        ["invite_request.denied ok alice -> invite_request:ask @ws"]
    );
}

#[tokio::test]
async fn apps_their_installs_and_their_grants_are_recorded() {
    let srv = server().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let mut log = Log::open(&srv, &a);
    let (app, tok, bot) = install(&srv, &["users_read", "chat_write"], "users_read").await;
    let app = app["id"].as_str().unwrap().to_owned();
    log.name(&app, "app");
    log.name(&bot.user_id, "bot");
    let list = a.wget("/integrations").await.expect(200).json();
    log.name(list["items"][0]["id"].as_str().unwrap(), "install");
    let path = format!("/integrations/clients/{app}");
    a.wpost(&format!("{path}/rotate"), &json!({}))
        .await
        .expect(200);
    for approved in [true, true, false] {
        let r = a
            .wput(
                &format!("{path}/approval"),
                &json!({ "approved": approved }),
            )
            .await;
        assert!(r.status < 300, "{}", r.status);
    }
    for _ in 0..2 {
        a.wpatch(&path, &json!({ "scopes": ["users_read"] }))
            .await
            .expect(200);
    }
    let install = list["items"][0]["id"].as_str().unwrap();
    a.wdelete(&format!("/integrations/{install}"))
        .await
        .expect(204);
    a.wdelete(&path).await.expect(204);
    let got: Vec<_> = lines(&mut log)
        .into_iter()
        .filter(|l| l.starts_with("app."))
        .collect();
    assert_eq!(
        got,
        [
            "app.created ok alice -> app:app @ws",
            "app.installed ok alice -> app:app @ws bot=bot installation=install",
            "app.secret_rotated ok alice -> app:app @ws",
            "app.approved ok alice -> app:app @ws",
            "app.unapproved ok alice -> app:app @ws",
            "app.scopes_narrowed ok alice -> app:app @ws",
            "app.uninstalled ok alice -> app:app @ws bot=bot installation=install",
            "app.deleted ok alice -> app:app @ws",
        ]
    );
    assert!(!got.concat().contains(tok["access_token"].as_str().unwrap()));

    // Requests, and an app acting for a member.
    let app = register(&a, &["users_read"]).await["id"].clone();
    log.name(app.as_str().unwrap(), "app");
    for verb in ["deny", "approve"] {
        let body = json!({ "client": app, "reason": "hush" });
        let req = id_of(&b.wpost("/integrations/requests", &body).await, 201);
        log.name(&req, "ask");
        let path = format!("/integrations/requests/{req}/{verb}");
        a.wpost(&path, &json!({})).await.expect(200);
    }
    let got = lines(&mut log);
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!(
        got[..2],
        [
            "app.created ok alice -> app:app @ws",
            "app_request.denied ok alice -> app_request:ask @ws app=app",
        ]
    );
    assert!(got[2].starts_with("app.installed ok alice -> app:app @ws bot="));
    assert_eq!(
        got[3],
        "app_request.approved ok alice -> app_request:ask @ws app=app"
    );

    let grant = grant_for(&srv, &a, &uid(&srv, "bob")).await;
    log.name(&grant, "grant");
    let path = format!("/v1/me/app-grants/{grant}");
    b.delete(&path).await.expect(204);
    let got = log.lines();
    assert_eq!(got.len(), 3, "{got:?}");
    for (line, what) in got[1..].iter().zip(["granted", "revoked"]) {
        assert!(line.starts_with(&format!("app.access_{what} ok bob -> app:ic_")));
        assert!(line.ends_with(" @ws account=bob grant=grant"), "{line}");
    }
}

#[tokio::test]
async fn bots_and_their_tokens_are_recorded() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_bots", "members").await;
    let mut log = Log::open(&srv, &a);
    let bot = make_bot(&b, "hushbot").await;
    log.name(&bot, "bot");
    let path = format!("/bots/{bot}");
    for _ in 0..2 {
        b.wpatch(&path, &json!({ "display_name": "Hush two" }))
            .await
            .expect(200);
    }
    let tokens = format!("{path}/tokens");
    let body = json!({ "name": "hush", "scopes": ["users_read", "chat_write"] });
    let t1 = id_of(&b.wpost(&tokens, &body).await, 201);
    log.name(&t1, "t1");
    let r = b.wpost(&format!("{tokens}/{t1}/rotate"), &json!({})).await;
    assert!(r.status < 300, "{}", r.status);
    let t2 = r.json()["id"].as_str().unwrap().to_owned();
    log.name(&t2, "t2");
    b.wpatch(&path, &json!({ "scopes": ["users_read"] }))
        .await
        .expect(200);
    b.wdelete(&format!("{tokens}/{t2}")).await.expect(204);
    a.wpost(&format!("{path}/takeover"), &json!({}))
        .await
        .expect(200);
    a.wdelete(&path).await.expect(204);
    assert_eq!(
        lines(&mut log),
        [
            "bot.created ok bob -> bot:bot @ws",
            "bot.updated ok bob -> bot:bot @ws",
            "token.created ok bob -> token:t1 @ws account=bot",
            "token.revoked ok bob -> token:t1 @ws account=bot",
            "token.created ok bob -> token:t2 @ws account=bot",
            "bot.scopes_narrowed ok bob -> bot:bot @ws",
            "token.revoked ok bob -> token:t2 @ws account=bot",
            "bot.taken_over ok alice -> bot:bot @ws",
            "bot.deleted ok alice -> bot:bot @ws",
        ]
    );
}

#[tokio::test]
async fn webhooks_and_subscriptions_are_recorded_without_their_urls() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let a = srv.client("alice").await;
    let conv = a.create_channel("hush-plans", "channel", &[]).await;
    let bot = make_bot(&a, "hushbot").await;
    let c = bot_client(&srv, &a, &bot, &["subscriptions", "history_read"]).await;
    let mut log = Log::open(&srv, &a);
    log.name(&conv.id, "plans");
    log.name(&bot, "bot");
    let body = json!({ "conversation": conv.id, "name": "hush hook" });
    let hook = id_of(&a.wpost("/webhooks", &body).await, 201);
    log.name(&hook, "hook");
    let path = format!("/webhooks/{hook}");
    for _ in 0..2 {
        a.wpatch(&path, &json!({ "name": "hush two" }))
            .await
            .expect(200);
    }
    a.wpost(&format!("{path}/rotate"), &json!({}))
        .await
        .expect(200);
    a.wdelete(&path).await.expect(204);
    assert_eq!(
        lines(&mut log),
        [
            "webhook.created ok alice -> webhook:hook @ws conversation=plans",
            "webhook.renamed ok alice -> webhook:hook @ws",
            "webhook.secret_rotated ok alice -> webhook:hook @ws",
            "webhook.revoked ok alice -> webhook:hook @ws",
        ]
    );

    let body = json!({ "url": rx.url("/hush"), "events": ["message_posted"] });
    let sub = id_of(&c.wpost("/subscriptions", &body).await, 201);
    log.name(&sub, "sub");
    let path = format!("/subscriptions/{sub}");
    for _ in 0..2 {
        a.wpatch(&path, &json!({ "enabled": false }))
            .await
            .expect(200);
    }
    c.wpost(&format!("{path}/rotate"), &json!({}))
        .await
        .expect(200);
    c.wdelete(&path).await.expect(204);
    assert_eq!(
        lines(&mut log),
        [
            "subscription.created ok app:bot -> subscription:sub @ws bot=bot",
            "subscription.changed ok alice -> subscription:sub @ws bot=bot",
            "subscription.secret_rotated ok app:bot -> subscription:sub @ws bot=bot",
            "subscription.deleted ok app:bot -> subscription:sub @ws bot=bot",
        ]
    );
}

#[tokio::test]
async fn the_records_of_requests_carry_the_clients_address_behind_a_proxy() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let allow = allow_receiver(&rx);
    let srv = start_with(|c| {
        behind_proxy(c);
        allow(c);
    })
    .await;
    let a = srv.client("alice").await;
    let mut log = Log::open(&srv, &a);
    let send_as = |token: String, path: String, body: Value| {
        let post = reqwest::Client::new().post(a.url(&path));
        let post = post.bearer_auth(token).body(body.to_string());
        post.header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.9")
            .send()
    };
    let send = |path: String, body: Value| send_as(a.token.clone(), path, body);
    let created = send(a.wpath("/admin/invites"), json!({ "role": "member" }));
    assert_eq!(created.await.unwrap().status(), 201);
    let bob = format!("/v1/admin/accounts/{}/deactivate", uid(&srv, "bob"));
    assert_eq!(send(bob, json!({})).await.unwrap().status(), 204);
    let app = json!({ "name": "hush", "redirect_uris": [CB], "scopes": ["users_read"] });
    let r = send(a.wpath("/integrations/clients"), app).await.unwrap();
    assert_eq!(r.status(), 201);
    let bot = json!({ "handle": "hushbot", "display_name": "hush" });
    let r = send(a.wpath("/bots"), bot).await.unwrap();
    assert_eq!(r.status(), 201);
    let bot: Value = serde_json::from_str(&r.text().await.unwrap()).unwrap();
    let tokens = format!("/bots/{}/tokens", bot["id"].as_str().unwrap());
    let body = json!({ "name": "hush", "scopes": ["subscriptions", "history_read"] });
    let r = send(a.wpath(&tokens), body).await.unwrap();
    assert_eq!(r.status(), 201);
    let token: Value = serde_json::from_str(&r.text().await.unwrap()).unwrap();
    let hook = json!({ "conversation": a.conversation("general").await.id, "name": "hush" });
    let r = send(a.wpath("/webhooks"), hook).await.unwrap();
    assert_eq!(r.status(), 201);
    let sub = json!({ "url": rx.url("/hush"), "events": ["message_posted"] });
    let token = token["token"].as_str().unwrap().to_owned();
    let r = send_as(token, a.wpath("/subscriptions"), sub);
    assert_eq!(r.await.unwrap().status(), 201);
    let records = log.records();
    let names: Vec<_> = records.iter().map(|r| r.action.action.as_str()).collect();
    assert_eq!(
        names,
        [
            "invite.created",
            "member.deactivated",
            "app.created",
            "bot.created",
            "token.created",
            "webhook.created",
            "subscription.created",
        ]
    );
    for r in records {
        let ip = r.action.source_ip.map(|ip| ip.to_string());
        assert_eq!(ip.as_deref(), Some("203.0.113.9"), "{}", r.action.action);
    }
}

#[tokio::test]
async fn an_approved_request_records_the_install_by_the_approver_with_their_device_and_address() {
    let srv = start_with(behind_proxy).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let app = register(&a, &["users_read"]).await["id"].clone();
    let ask = json!({ "client": app, "reason": "hush" });
    let ask = id_of(&b.wpost("/integrations/requests", &ask).await, 201);
    let mut log = Log::open(&srv, &a);
    let path = a.wpath(&format!("/integrations/requests/{ask}/approve"));
    let r = reqwest::Client::new()
        .post(a.url(&path))
        .bearer_auth(&a.token)
        .header("content-type", "application/json")
        .header("x-forwarded-for", CLIENT)
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let records = log.records();
    let names: Vec<_> = records.iter().map(|r| r.action.action.as_str()).collect();
    assert_eq!(names, ["app.installed", "app_request.approved"]);
    let device = records[1].action.device.clone();
    assert!(device.is_some(), "{:?}", records[1]);
    for r in &records {
        let r = &r.action;
        let ip = r.source_ip.map(|ip| ip.to_string());
        assert_eq!(
            (&r.actor, &r.device, ip.as_deref()),
            (&Actor::User(uid(&srv, "alice")), &device, Some(CLIENT)),
            "{}",
            r.action
        );
    }
    // The installation is still the requester's.
    let list = a.wget("/integrations").await.expect(200).json();
    assert_eq!(list["items"][0]["installed_by"], uid(&srv, "bob"));
}

#[tokio::test]
async fn a_direct_install_is_recorded_by_the_installer_with_the_address_of_the_app() {
    let srv = start_with(behind_proxy).await;
    give_password(&srv, "alice", GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let fields = install_code(&srv, "alice", &["users_read"], &[]).await;
    let mut log = Log::open(&srv, &a);
    // The app's server sends the code, so there is no device of a person.
    let r = reqwest::Client::new()
        .post(a.url("/oauth/token"))
        .header("x-forwarded-for", CLIENT)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(serde_urlencoded::to_string(fields).unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let records = log.records();
    let made = records.iter().find(|r| r.action.action == "app.installed");
    let made = &made.expect("the install is recorded").action;
    let ip = made.source_ip.map(|ip| ip.to_string());
    assert_eq!(
        (&made.actor, &made.device, ip.as_deref()),
        (&Actor::User(uid(&srv, "alice")), &None, Some(CLIENT))
    );
}

#[tokio::test]
async fn what_ends_with_an_expired_guest_has_nothing_of_the_admin_who_looked() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bob = uid(&srv, "bob");
    grant_for(&srv, &a, &bob).await;
    let mut log = Log::open(&srv, &a);
    // An end date with no job: the next look at the members acts on it.
    sql(&*srv.storage())
        .write(move |t| {
            let sql = "UPDATE memberships SET role = 'guest', expires = 1 WHERE user = ?1";
            t.conn.execute(sql, [bob.as_str()])?;
            Ok(())
        })
        .unwrap();
    a.wget("/admin/members").await.expect(200);
    let records = log.records();
    let names: Vec<_> = records.iter().map(|r| r.action.action.as_str()).collect();
    assert_eq!(names, ["member.expired", "app.access_revoked"]);
    for r in &records {
        let r = &r.action;
        assert_eq!(
            (&r.actor, &r.device, r.source_ip),
            (&Actor::System, &None, None),
            "{}",
            r.action
        );
    }
}

/// What every refusal below is about.
struct Things {
    conv: String,
    invite: String,
    bot: String,
    token: String,
    hook: String,
    app: String,
    install: String,
    invite_ask: String,
    app_ask: String,
}

async fn things(srv: &TestServer, a: &Client, log: &mut Log<'_>) -> Things {
    let b = srv.client("bob").await;
    let made = |r: Resp| id_of(&r, 201);
    let conv = a.create_channel("hush-plans", "channel", &[]).await.id;
    let bot = make_bot(a, "hushbot").await;
    let app = register(a, &["users_read"]).await["id"].clone();
    let ask = json!({ "client": app, "reason": "hush" });
    let first = made(b.wpost("/integrations/requests", &ask).await);
    a.wpost(
        &format!("/integrations/requests/{first}/approve"),
        &json!({}),
    )
    .await
    .expect(200);
    let other = register(a, &["users_read"]).await["id"].clone();
    let ask = json!({ "client": other, "reason": "hush" });
    let list = a.wget("/integrations").await.expect(200).json();
    let t = Things {
        invite: made(
            a.wpost("/admin/invites", &json!({ "role": "member" }))
                .await,
        ),
        token: made(
            a.wpost(
                &format!("/bots/{bot}/tokens"),
                &json!({ "name": "hush", "scopes": ["users_read"] }),
            )
            .await,
        ),
        hook: made(
            a.wpost(
                "/webhooks",
                &json!({ "conversation": conv, "name": "hush" }),
            )
            .await,
        ),
        install: list["items"][0]["id"].as_str().unwrap().to_owned(),
        invite_ask: made(
            b.wpost("/invite-requests", &json!({ "email": "hush@example.org" }))
                .await,
        ),
        app_ask: made(b.wpost("/integrations/requests", &ask).await),
        app: app.as_str().unwrap().to_owned(),
        conv,
        bot,
    };
    for (id, name) in [
        (&t.conv, "conv"),
        (&t.invite, "invite"),
        (&t.bot, "bot"),
        (&t.token, "token"),
        (&t.hook, "hook"),
        (&t.app, "app"),
        (&t.install, "install"),
        (&t.invite_ask, "invite_ask"),
        (&t.app_ask, "app_ask"),
    ] {
        log.name(id, name);
    }
    t
}

#[tokio::test]
async fn a_request_the_token_may_not_make_is_recorded_as_denied() {
    let srv = server().await;
    let a = srv.client("alice").await;
    let mut log = Log::open(&srv, &a);
    let t = things(&srv, &a, &mut log).await;
    let (weak, _) = pat_client(&srv, &a, &["users_read"]).await;
    lines(&mut log);
    let w = format!("/v1/workspaces/{}", a.ws);
    let clients = format!("{w}/integrations/clients");
    let none = json!({});
    let new_app = json!({ "name": "hush", "redirect_uris": [CB], "scopes": ["users_read"] });
    let new_bot = json!({ "handle": "hush2", "display_name": "hush" });
    let new_hook = json!({ "conversation": t.conv, "name": "hush" });
    let new_token = json!({ "name": "hush", "scopes": ["users_read"] });
    let new_sub = json!({ "url": "https://hush.example.org/in", "events": ["message_posted"] });
    #[rustfmt::skip]
    let refused: Vec<(&str, String, Value, &str)> = vec![
        ("POST", format!("{w}/conversations"), json!({ "name": "hush2" }), "conversation.created conversation:unknown @ws kind=channel"),
        ("PATCH", format!("{w}/conversations/{}", t.conv), json!({ "name": "hush2" }), "conversation.renamed conversation:conv @ws"),
        ("PATCH", format!("{w}/conversations/{}", t.conv), json!({ "is_archived": true }), "conversation.archived conversation:conv @ws"),
        ("PATCH", format!("{w}/conversations/{}", t.conv), json!({ "kind": "private" }), "conversation.converted conversation:conv @ws new_kind=private old_kind=channel"),
        ("DELETE", format!("{w}/conversations/{}", t.conv), none.clone(), "conversation.deleted conversation:conv @ws kind=channel"),
        ("POST", format!("{w}/admin/invites"), json!({ "role": "member" }), "invite.created invite:unknown @ws role=member"),
        ("POST", format!("/v1/admin/invites/{}/resend", t.invite), none.clone(), "invite.resent invite:invite @ws"),
        ("DELETE", format!("{w}/admin/invites/{}", t.invite), none.clone(), "invite.revoked invite:invite @ws"),
        ("POST", format!("{w}/invite-requests/{}/approve", t.invite_ask), none.clone(), "invite_request.approved invite_request:invite_ask @ws"),
        ("POST", format!("{w}/invite-requests/{}/deny", t.invite_ask), none.clone(), "invite_request.denied invite_request:invite_ask @ws"),
        ("POST", format!("{w}/integrations/requests/{}/approve", t.app_ask), none.clone(), "app_request.approved app_request:app_ask @ws"),
        ("POST", format!("{w}/integrations/requests/{}/deny", t.app_ask), none.clone(), "app_request.denied app_request:app_ask @ws"),
        ("POST", clients.clone(), new_app, "app.created app:unknown @ws"),
        ("PATCH", format!("{clients}/{}", t.app), json!({ "scopes": [] }), "app.scopes_narrowed app:app @ws"),
        ("POST", format!("{clients}/{}/rotate", t.app), none.clone(), "app.secret_rotated app:app @ws"),
        ("PUT", format!("{clients}/{}/approval", t.app), json!({ "approved": true }), "app.approved app:app @ws"),
        ("DELETE", format!("{clients}/{}", t.app), none.clone(), "app.deleted app:app @ws"),
        ("DELETE", format!("{w}/integrations/{}", t.install), none.clone(), "app.uninstalled app:app @ws installation=install"),
        ("POST", format!("{w}/bots"), new_bot, "bot.created bot:unknown @ws"),
        ("PATCH", format!("{w}/bots/{}", t.bot), json!({ "description": "hush" }), "bot.updated bot:bot @ws"),
        ("PATCH", format!("{w}/bots/{}", t.bot), json!({ "scopes": [] }), "bot.scopes_narrowed bot:bot @ws"),
        ("POST", format!("{w}/bots/{}/takeover", t.bot), none.clone(), "bot.taken_over bot:bot @ws"),
        ("POST", format!("{w}/bots/{}/tokens", t.bot), new_token, "token.created token:unknown @ws account=bot"),
        ("POST", format!("{w}/bots/{}/tokens/{}/rotate", t.bot, t.token), none.clone(), "token.revoked token:token @ws account=bot"),
        ("DELETE", format!("{w}/bots/{}/tokens/{}", t.bot, t.token), none.clone(), "token.revoked token:token @ws account=bot"),
        ("DELETE", format!("{w}/bots/{}", t.bot), none.clone(), "bot.deleted bot:bot @ws"),
        ("POST", format!("{w}/webhooks"), new_hook, "webhook.created webhook:unknown @ws conversation=conv"),
        ("PATCH", format!("{w}/webhooks/{}", t.hook), json!({ "name": "hush2" }), "webhook.renamed webhook:hook @ws"),
        ("POST", format!("{w}/webhooks/{}/rotate", t.hook), none.clone(), "webhook.secret_rotated webhook:hook @ws"),
        ("DELETE", format!("{w}/webhooks/{}", t.hook), none.clone(), "webhook.revoked webhook:hook @ws"),
        ("POST", format!("{w}/subscriptions"), new_sub, "subscription.created subscription:unknown @ws"),
        ("DELETE", format!("{w}/subscriptions/hush"), none.clone(), "subscription.deleted subscription:unknown @ws"),
        ("DELETE", format!("/v1/admin/workspaces/{}", a.ws), none.clone(), "workspace.deleted workspace:ws @ws"),
        ("POST", "/v1/admin/workspaces".into(), json!({ "name": "hush" }), "workspace.created workspace:unknown"),
        // An id of another kind, or one nobody made, is no target.
        ("DELETE", format!("{w}/bots/{}", t.hook), none.clone(), "bot.deleted bot:unknown @ws"),
        ("DELETE", format!("{w}/webhooks/hush"), none.clone(), "webhook.revoked webhook:unknown @ws"),
    ];
    for (method, path, body, want) in refused {
        let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let r = weak.send(m, &path, Some(body.to_string().into())).await;
        assert_eq!(r.status, 403, "{method} {path}");
        log.settle().await;
        let (action, target) = want.split_once(' ').unwrap();
        let want = format!("{action} denied alice -> {target}");
        assert_eq!(lines(&mut log), [want], "{method} {path}");
    }

    // The same requests that would change nothing, or are only a topic, are
    // no attempt at an administrative change.
    let conv = format!("{w}/conversations/{}", t.conv);
    for body in [
        json!({ "name": "hush-plans" }),
        json!({ "is_archived": false, "kind": "channel" }),
        json!({ "topic": "hush" }),
    ] {
        log.refused(weak.patch_json(&conv, &body).await).await;
    }
    assert_eq!(lines(&mut log), Vec::<String>::new());
}

#[tokio::test]
async fn a_member_who_lacks_the_role_is_recorded_as_denied() {
    let srv = server().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let mut log = Log::open(&srv, &a);
    let t = things(&srv, &a, &mut log).await;
    let labs = new_ws(&a, "Hush labs").await;
    delete_ws(&a, &labs.ws).await.expect(200);
    let restore = format!("/v1/admin/workspaces/{}/restore", labs.ws);
    let carol = uid(&srv, "carol");
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    lines(&mut log);
    log.refused(b.wdelete(&format!("/conversations/{}", t.conv)).await)
        .await;
    log.refused(b.wdelete(&format!("/admin/invites/{}", t.invite)).await)
        .await;
    log.refused(
        b.wpost(&format!("/bots/{}/takeover", t.bot), &json!({}))
            .await,
    )
    .await;
    // Bob is nobody there, so the record does not say which one he tried.
    log.refused(b.post_json(&restore, &json!({})).await).await;
    log.refused(
        b.patch_member(
            &carol,
            &json!({ "guest_expires": LAST_DAY, "guest_kind": "single" }),
        )
        .await,
    )
    .await;
    assert_eq!(
        lines(&mut log),
        [
            "conversation.deleted denied bob -> conversation:conv @ws kind=channel",
            "invite.revoked denied bob -> invite:invite @ws",
            "bot.taken_over denied bob -> bot:bot @ws",
            "workspace.restored denied bob -> workspace:unknown",
            "member.guest_expiry_changed denied bob -> member:carol @ws",
        ]
    );
}

/// Runs a built-in command in `conv`, with a text that no record may hold.
async fn command(c: &Client, name: &str, conv: &str) -> Resp {
    let body = json!({ "conversation": conv, "text": "#hush-goals" });
    c.wpost(&format!("/commands/{name}/invoke"), &body).await
}

/// The line of what the command `name` left when alice, who manages the
/// channel, ran it. It has her device.
async fn command_done(name: &str) -> Vec<String> {
    let srv = start().await;
    let a = srv.client("alice").await;
    let mut log = Log::open(&srv, &a);
    let conv = a.create_channel("hush-plans", "channel", &[]).await.id;
    log.name(&conv, "conv");
    lines(&mut log);
    command(&a, name, &conv).await.expect(200);
    let records = log.records();
    for r in &records {
        let a = &r.action;
        assert!(a.source_ip.is_some() && a.device.is_some(), "{r:?}");
        assert!(!format!("{r:?}").contains("hush"), "{r:?}");
    }
    records.iter().map(|r| log.line(r)).collect()
}

/// The lines of the command `name` when bob, who only is in the channel, and
/// a token of alice that may only read ask for it.
async fn command_refused(name: &str) -> Vec<String> {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let bob = uid(&srv, "bob");
    let (weak, _) = pat_client(&srv, &a, &["users_read"]).await;
    let mut log = Log::open(&srv, &a);
    let conv = a.create_channel("hush-plans", "channel", &[&bob]).await.id;
    log.name(&conv, "conv");
    lines(&mut log);
    log.refused(command(&b, name, &conv).await).await;
    // The name of a command may be typed in any case.
    let shouted = name.to_uppercase();
    log.refused(command(&weak, &shouted, &conv).await).await;
    // These change nothing that is recorded.
    log.refused(command(&weak, "topic", &conv).await).await;
    log.refused(command(&weak, "me", &conv).await).await;
    lines(&mut log)
}

#[tokio::test]
async fn the_rename_command_is_recorded_with_its_address_and_device() {
    assert_eq!(
        command_done("rename").await,
        ["conversation.renamed ok alice -> conversation:conv @ws"]
    );
}

#[tokio::test]
async fn the_archive_command_is_recorded_with_its_address_and_device() {
    assert_eq!(
        command_done("archive").await,
        ["conversation.archived ok alice -> conversation:conv @ws"]
    );
}

#[tokio::test]
async fn a_refused_rename_command_is_recorded_as_denied() {
    assert_eq!(
        command_refused("rename").await,
        [
            "conversation.renamed denied bob -> conversation:conv @ws",
            "conversation.renamed denied alice -> conversation:conv @ws",
        ]
    );
}

#[tokio::test]
async fn a_refused_archive_command_is_recorded_as_denied() {
    assert_eq!(
        command_refused("archive").await,
        [
            "conversation.archived denied bob -> conversation:conv @ws",
            "conversation.archived denied alice -> conversation:conv @ws",
        ]
    );
}

#[tokio::test]
async fn an_open_sign_up_is_recorded_as_joining_with_its_address() {
    let srv = start_with(behind_proxy).await;
    let a = srv.client("alice").await;
    let mailer = srv.mailer();
    sql(&*srv.storage())
        .set_auth_setting("signup", "open")
        .unwrap();
    let mut log = Log::open(&srv, &a);
    let mut b = Browser::new(&srv);
    b.with_headers(&[("x-forwarded-for", CLIENT)]);
    let csrf = b.get("/signup").await.csrf();
    let email = ("email", "hush@example.org");
    b.post("/signup", &[("csrf", &csrf), email]).await;
    let sent = mailer.take();
    let mut words = sent[0].body.split(|c: char| !c.is_ascii_digit());
    let form = [
        ("csrf", &*csrf),
        email,
        ("handle", "hush"),
        ("display_name", "Hush"),
        ("password", GOOD_PASSWORD),
        ("code", words.find(|w| w.len() == 6).unwrap()),
    ];
    let page = b.post("/signup", &form).await;
    assert_eq!(page.status, 200, "{}", page.body);
    log.name(&uid(&srv, "hush"), "new");
    let mut records = log.records();
    records.retain(|r| r.action.action == "member.joined");
    let made: Vec<_> = records.iter().map(|r| log.line(r)).collect();
    assert_eq!(made, ["member.joined ok new -> member:new @ws role=member"]);
    let ip = records[0].action.source_ip.map(|ip| ip.to_string());
    assert_eq!(ip.as_deref(), Some(CLIENT));
}

/// Old app ids are shorter than the server's other ids; they still name the
/// app in a record.
#[tokio::test]
async fn an_app_with_an_id_of_the_old_form_is_still_named() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let new = register(&a, &["users_read"]).await["id"].clone();
    let (old, new) = ("ic_AbCdEfGh-_012345", new.as_str().unwrap().to_owned());
    sql(&*srv.storage())
        .write(move |t| {
            let sql = "UPDATE integration_clients SET id = ?2 WHERE id = ?1";
            t.conn.execute(sql, [new.as_str(), old])?;
            Ok(())
        })
        .unwrap();
    let mut log = Log::open(&srv, &a);
    let path = format!("/integrations/clients/{old}");
    a.wdelete(&path).await.expect(204);
    assert_eq!(
        lines(&mut log),
        [format!("app.deleted ok alice -> app:{old} @ws")]
    );
}

/// Ids of any other form, as an import may keep one, never stop a change.
#[tokio::test]
async fn an_app_with_an_id_of_another_form_is_unknown_in_its_record() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let new = register(&a, &["users_read"]).await["id"].clone();
    let new = new.as_str().unwrap().to_owned();
    sql(&*srv.storage())
        .write(move |t| {
            let sql = "UPDATE integration_clients SET id = 'ic_Hush.app' WHERE id = ?1";
            t.conn.execute(sql, [new.as_str()])?;
            Ok(())
        })
        .unwrap();
    let mut log = Log::open(&srv, &a);
    a.wdelete("/integrations/clients/ic_Hush.app")
        .await
        .expect(204);
    assert_eq!(lines(&mut log), ["app.deleted ok alice -> app:unknown @ws"]);
}

#[tokio::test]
async fn what_a_bot_changes_is_recorded_as_the_app_with_its_token() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bot = make_bot(&a, "hushbot").await;
    let body = json!({ "name": "hush", "scopes": ["channels_read", "channels_manage"] });
    let r = a.wpost(&format!("/bots/{bot}/tokens"), &body).await;
    let token = id_of(&r, 201);
    let c = Client::new(&srv.base, r.json()["token"].as_str().unwrap()).await;
    let mut log = Log::open(&srv, &a);
    log.name(&bot, "bot");
    let conv = c.create_channel("hush-plans", "channel", &[]).await.id;
    log.name(&conv, "conv");
    let records = log.records();
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(
        log.line(&records[0]),
        "conversation.created ok app:bot -> conversation:conv @ws kind=channel"
    );
    assert_eq!(records[0].action.device.as_deref(), Some(token.as_str()));
    assert!(records[0].action.source_ip.is_some());
}

/// Taking an avatar away is a change only when there is one.
#[tokio::test]
async fn a_refused_change_of_a_bots_avatar_is_recorded_when_it_would_change() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bot = make_bot(&a, "hushbot").await;
    let (weak, _) = pat_client(&srv, &a, &["users_read"]).await;
    let mut log = Log::open(&srv, &a);
    log.name(&bot, "bot");
    let path = format!("/bots/{bot}");
    let none = json!({ "avatar_file": null });
    log.refused(weak.wpatch(&path, &none).await).await;
    assert_eq!(lines(&mut log), Vec::<String>::new());
    sql(&*srv.storage())
        .write(move |t| {
            let sql = "UPDATE bots SET avatar_file = 'f_x' WHERE id = ?1";
            t.conn.execute(sql, [bot.as_str()])?;
            Ok(())
        })
        .unwrap();
    log.refused(weak.wpatch(&path, &none).await).await;
    assert_eq!(lines(&mut log), ["bot.updated denied alice -> bot:bot @ws"]);
}

/// Neither request has a bearer token of the server's own.
#[tokio::test]
async fn what_ends_a_token_of_an_app_is_recorded_with_its_address() {
    let srv = start_with(behind_proxy).await;
    for who in ["alice", "bob"] {
        give_password(&srv, who, GOOD_PASSWORD);
    }
    let a = srv.client("alice").await;
    let send = |path: &str, fields: Vec<(&str, String)>| {
        reqwest::Client::new()
            .post(format!("{}{path}", srv.base))
            .header("x-forwarded-for", CLIENT)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(serde_urlencoded::to_string(fields).unwrap())
            .send()
    };
    let mut log = Log::open(&srv, &a);

    // A code sent again ends the token it gave, of a bot or of a member.
    let bot = install_code(&srv, "alice", &["users_read"], &[]).await;
    let member = install_code(&srv, "bob", &[], &["status_write"]).await;
    for (fields, want) in [
        (&bot, "token.revoked ok alice -> token:"),
        (&member, "app.access_revoked ok bob -> app:"),
    ] {
        let r = send("/oauth/token", fields.clone()).await.unwrap();
        assert_eq!(r.status(), 200);
        log.records();
        let r = send("/oauth/token", fields.clone()).await.unwrap();
        assert_eq!(r.status(), 400);
        ended(&mut log, want);
    }

    // The app gives its own token back.
    let fields = install_code(&srv, "bob", &[], &["status_write"]).await;
    let r = send("/oauth/token", fields).await.unwrap();
    let body: Value = serde_json::from_str(&r.text().await.unwrap()).unwrap();
    log.records();
    let token = body["access_token"].as_str().unwrap().to_owned();
    let r = send("/oauth/revoke", vec![("token", token)]).await.unwrap();
    assert_eq!(r.status(), 200);
    ended(&mut log, "app.access_revoked ok bob -> app:");
}

/// One record since the last call starts with `want`; all have the address.
fn ended(log: &mut Log, want: &str) {
    let records = log.records();
    let lines: Vec<_> = records.iter().map(|r| log.line(r)).collect();
    let hits = lines.iter().filter(|l| l.starts_with(want)).count();
    assert_eq!(hits, 1, "{want}: {lines:?}");
    for r in &records {
        let ip = r.action.source_ip.map(|ip| ip.to_string());
        assert_eq!(ip.as_deref(), Some(CLIENT), "{}", r.action.action);
    }
}

/// A member's own way to end all access also ends what apps hold for them.
#[tokio::test]
async fn an_app_access_that_ends_with_a_sign_out_has_the_address() {
    let srv = server().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let mut log = Log::open(&srv, &a);
    let grant = grant_for(&srv, &a, &uid(&srv, "bob")).await;
    log.name(&grant, "grant");
    log.records();
    b.delete("/v1/me/sessions").await.expect(204);
    let got = lines(&mut log);
    let hits = got
        .iter()
        .filter(|l| l.starts_with("app.access_revoked ok bob"));
    assert_eq!(hits.count(), 1, "{got:?}");
}

#[tokio::test]
async fn a_refused_change_of_a_bots_scopes_is_recorded_when_it_would_change() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bot = make_bot(&a, "hushbot").await;
    bot_client(&srv, &a, &bot, &["users_read", "chat_write"]).await;
    bot_client(&srv, &a, &bot, &["users_read", "history_read"]).await;
    let (weak, _) = pat_client(&srv, &a, &["users_read"]).await;
    let mut log = Log::open(&srv, &a);
    log.name(&bot, "bot");
    let path = format!("/bots/{bot}");
    // Together its tokens hold these three, in whatever order they are asked.
    let all = json!({ "scopes": ["history_read", "chat_write", "users_read", "users_read"] });
    log.refused(weak.wpatch(&path, &all).await).await;
    assert_eq!(lines(&mut log), Vec::<String>::new());
    let narrower = json!({ "scopes": ["users_read", "chat_write"] });
    log.refused(weak.wpatch(&path, &narrower).await).await;
    let narrowed = "bot.scopes_narrowed denied alice -> bot:bot @ws";
    assert_eq!(lines(&mut log), [narrowed]);
    // One request can ask for both changes: each has its record.
    let both = json!({ "scopes": ["users_read"], "description": "hush" });
    log.refused(weak.wpatch(&path, &both).await).await;
    let updated = "bot.updated denied alice -> bot:bot @ws";
    assert_eq!(lines(&mut log), [narrowed, updated]);
}
