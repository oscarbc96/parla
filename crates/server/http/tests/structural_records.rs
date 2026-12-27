//! The records of what comes and goes in a workspace: workspaces,
//! conversations, guests and invites, and the same requests when they are
//! refused.
//!
//! Every name, address and text these tests type holds the word `hush`.

use serde_json::{Value, json};
use server_http::store::sql;
use test_support as common;

use common::accounts::new_ws;
use common::adm::{pat_client, uid};
use common::auth::{
    Browser, GOOD_PASSWORD, clock, give_password, start, start_clocked, start_with,
};
use common::convs_people::poll;
use common::http::{Client, Resp, TestServer};

use crate::admin_records::Log;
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
async fn the_records_of_requests_carry_the_clients_address_behind_a_proxy() {
    let srv = start_with(behind_proxy).await;
    let a = srv.client("alice").await;
    let mut log = Log::open(&srv, &a);
    let send = |path: String, body: Value| {
        let post = reqwest::Client::new().post(a.url(&path));
        let post = post.bearer_auth(&a.token).body(body.to_string());
        post.header("content-type", "application/json")
            .header("x-forwarded-for", "203.0.113.9")
            .send()
    };
    let created = send(a.wpath("/admin/invites"), json!({ "role": "member" }));
    assert_eq!(created.await.unwrap().status(), 201);
    let bob = format!("/v1/admin/accounts/{}/deactivate", uid(&srv, "bob"));
    assert_eq!(send(bob, json!({})).await.unwrap().status(), 204);
    let records = log.records();
    assert_eq!(records.len(), 2);
    for r in records {
        let ip = r.action.source_ip.map(|ip| ip.to_string());
        assert_eq!(ip.as_deref(), Some("203.0.113.9"), "{}", r.action.action);
    }
}

/// What every refusal below is about.
struct Things {
    conv: String,
    invite: String,
    invite_ask: String,
}

async fn things(srv: &TestServer, a: &Client, log: &mut Log<'_>) -> Things {
    let b = srv.client("bob").await;
    let role = json!({ "role": "member" });
    let ask = json!({ "email": "hush@example.org" });
    let t = Things {
        conv: a.create_channel("hush-plans", "channel", &[]).await.id,
        invite: id_of(&a.wpost("/admin/invites", &role).await, 201),
        invite_ask: id_of(&b.wpost("/invite-requests", &ask).await, 201),
    };
    log.name(&t.conv, "conv");
    log.name(&t.invite, "invite");
    log.name(&t.invite_ask, "invite_ask");
    t
}

#[tokio::test]
async fn a_request_the_token_may_not_make_is_recorded_as_denied() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let mut log = Log::open(&srv, &a);
    let t = things(&srv, &a, &mut log).await;
    let (weak, _) = pat_client(&srv, &a, &["users_read"]).await;
    lines(&mut log);
    let w = format!("/v1/workspaces/{}", a.ws);
    let none = json!({});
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
        ("DELETE", format!("/v1/admin/workspaces/{}", a.ws), none.clone(), "workspace.deleted workspace:ws @ws"),
        ("POST", "/v1/admin/workspaces".into(), json!({ "name": "hush" }), "workspace.created workspace:unknown"),
        // An id of another kind, or one nobody made, is no target.
        ("DELETE", format!("{w}/admin/invites/{}", t.conv), none.clone(), "invite.revoked invite:unknown @ws"),
        ("DELETE", format!("{w}/admin/invites/hush"), none.clone(), "invite.revoked invite:unknown @ws"),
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
    let srv = start().await;
    give_password(&srv, "alice", GOOD_PASSWORD);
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
