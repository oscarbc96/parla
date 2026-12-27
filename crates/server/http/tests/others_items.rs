//! What belongs to another member (bots, their tokens, commands and steps,
//! workflows, webhooks, invite requests, posting addresses, user groups) is
//! administered with the role and the `admin` scope. Without the scope (a
//! browser, a token that lacks it) an administrator counts as a member: sees
//! and changes only their own. Moderating content needs the role alone.

use test_support as common;

use common::adm::pat_client;
use common::auth::{chat_session, start, start_with};
use common::auto::{Answer, Receiver, allow_receiver, bot_client, make_bot, start_receiver};
use common::convs_people::{collect_events, has, of};
use common::docs::doc_shared_with;
use common::http::{Client, Opts, Resp, TestServer};
use common::wf::{manual, wf_make, wf_publish};
use protocol::{Event, Policies};
use reqwest::Method;
use serde_json::{Value, json};
use server_http::inbound_mail::InboundMailConfig;

/// Alice administers the workspace: `a` with the `admin` scope, `chat` from a
/// browser, `pat` with a token of every other scope. Bob and Carol are members.
struct Cast {
    srv: TestServer,
    a: Client,
    chat: Client,
    pat: Client,
    b: Client,
    c: Client,
}

impl Cast {
    async fn new() -> Self {
        Self::on(start().await).await
    }

    async fn on(srv: TestServer) -> Self {
        let (a, b, c) = (
            srv.client("alice").await,
            srv.client("bob").await,
            srv.client("carol").await,
        );
        for key in ["create_bots", "create_workflows", "create_webhooks"] {
            a.set_perm(key, "members").await;
        }
        let chat = chat_session(&srv, "alice").await;
        assert_eq!(chat.user_id, a.user_id, "the same administrator");
        let (pat, _) = pat_client(&srv, &a, &protocol::scopes::NAMED).await;
        Self {
            srv,
            a,
            chat,
            pat,
            b,
            c,
        }
    }

    /// The administrator without the scope, both ways.
    fn unscoped(&self) -> [(&'static str, &Client); 2] {
        [("chat session", &self.chat), ("token", &self.pat)]
    }

    /// Without the scope the call on another member's item answers an
    /// administrator what it answers a member who does not own it (a refusal);
    /// with the scope it answers `status`.
    async fn counts_as_a_member(&self, method: &str, rest: &str, body: Value, status: u16) {
        let want = answer(&self.c, method, rest, &body).await;
        assert!(
            matches!(want.0, 403 | 404),
            "a member is refused {method} {rest}: {want:?}"
        );
        let mut wrong = vec![];
        for (who, c) in self.unscoped() {
            let got = answer(c, method, rest, &body).await;
            if got != want {
                wrong.push(format!("{who}: {got:?} instead of {want:?}"));
            }
        }
        assert!(wrong.is_empty(), "{method} {rest}: {wrong:#?}");
        let r = request(&self.a, method, rest, &body).await;
        assert_eq!(r.status, status, "with the scope: {}", shown(&r));
    }

    /// The list at `rest` shows an administrator without the scope their own
    /// items (`own`) and never `other`, which the scope shows.
    async fn lists_only_their_own(&self, rest: &str, own: Option<&str>, other: &str) {
        let mut wrong = vec![];
        for (who, c) in self.unscoped() {
            let got = ids(c, rest).await;
            if got != own.into_iter().collect::<Vec<_>>() {
                wrong.push(format!("{who}: {got:?}"));
            }
        }
        assert!(wrong.is_empty(), "GET {rest}, not only {own:?}: {wrong:#?}");
        let all = ids(&self.a, rest).await;
        assert!(all.iter().any(|x| x == other), "with the scope: {all:?}");
    }
}

fn shown(r: &Resp) -> String {
    format!("{} {}", r.status, String::from_utf8_lossy(&r.body))
}

async fn request(c: &Client, method: &str, rest: &str, body: &Value) -> Resp {
    let body = (!body.is_null()).then(|| body.to_string().into_bytes());
    let method = Method::from_bytes(method.as_bytes()).unwrap();
    c.send(method, &c.wpath(rest), body).await
}

/// The status and, for an error, its code.
async fn answer(c: &Client, method: &str, rest: &str, body: &Value) -> (u16, String) {
    let r = request(c, method, rest, body).await;
    let code = if r.status < 400 {
        String::new()
    } else {
        r.json()["error"]["code"]
            .as_str()
            .unwrap_or("none")
            .to_owned()
    };
    (r.status, code)
}

async fn ids(c: &Client, rest: &str) -> Vec<String> {
    let r = c.wget(rest).await;
    r.expect(200);
    r.json()["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|x| x["id"].as_str().expect("id").to_owned())
        .collect()
}

fn id_of(r: &Resp) -> String {
    r.expect(201);
    r.json()["id"].as_str().expect("id").to_owned()
}

// ---------------------------------------------------------------- bots

#[tokio::test]
async fn listing_bots_shows_only_their_own() {
    let k = Cast::new().await;
    let theirs = make_bot(&k.b, "helper").await;
    let own = make_bot(&k.a, "deployer").await;
    k.lists_only_their_own("/bots", Some(&own), &theirs).await;
}

#[tokio::test]
async fn reading_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    k.counts_as_a_member("GET", &format!("/bots/{bot}"), Value::Null, 200)
        .await;
}

#[tokio::test]
async fn changing_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    let body = json!({ "display_name": "Renamed" });
    k.counts_as_a_member("PATCH", &format!("/bots/{bot}"), body, 200)
        .await;
}

#[tokio::test]
async fn narrowing_the_scopes_of_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    bot_token(&k.b, &bot).await;
    let body = json!({ "scopes": ["chat_write"] });
    k.counts_as_a_member("PATCH", &format!("/bots/{bot}"), body, 200)
        .await;
}

#[tokio::test]
async fn deleting_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    k.counts_as_a_member("DELETE", &format!("/bots/{bot}"), Value::Null, 204)
        .await;
}

/// The id of a new token of `bot`, made by its owner.
async fn bot_token(owner: &Client, bot: &str) -> String {
    let body = json!({ "name": "t", "scopes": ["chat_write", "users_read"] });
    let rest = format!("/bots/{bot}/tokens");
    id_of(&owner.wpost(&rest, &body).await)
}

#[tokio::test]
async fn listing_the_tokens_of_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    k.counts_as_a_member("GET", &format!("/bots/{bot}/tokens"), Value::Null, 200)
        .await;
}

#[tokio::test]
async fn making_a_token_for_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    let body = json!({ "name": "mine", "scopes": ["chat_write"] });
    // Not with the scope either: an administrator takes the bot over first.
    k.counts_as_a_member("POST", &format!("/bots/{bot}/tokens"), body, 403)
        .await;
}

#[tokio::test]
async fn revoking_a_token_of_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    let token = bot_token(&k.b, &bot).await;
    let rest = format!("/bots/{bot}/tokens/{token}");
    k.counts_as_a_member("DELETE", &rest, Value::Null, 204)
        .await;
}

#[tokio::test]
async fn rotating_a_token_of_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    let token = bot_token(&k.b, &bot).await;
    let rest = format!("/bots/{bot}/tokens/{token}/rotate");
    k.counts_as_a_member("POST", &rest, json!({}), 403).await;
}

#[tokio::test]
async fn setting_the_home_view_of_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    let body = json!({ "content": { "blocks": [common::blocks::para("welcome")] } });
    k.counts_as_a_member("PUT", &format!("/bots/{bot}/home"), body.clone(), 204)
        .await;
    let rest = format!("/bots/{bot}/home/{}", k.c.user_id);
    k.counts_as_a_member("PUT", &rest, body, 204).await;
}

#[tokio::test]
async fn setting_the_link_domains_of_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    let body = json!({ "domains": ["cards.example.com"] });
    k.counts_as_a_member("PUT", &format!("/bots/{bot}/link-domains"), body, 200)
        .await;
}

#[tokio::test]
async fn listing_the_link_domains_of_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    let rest = format!("/bots/{bot}/link-domains");
    k.counts_as_a_member("GET", &rest, Value::Null, 200).await;
}

#[tokio::test]
async fn an_admin_manages_their_own_bot_from_a_browser() {
    let k = Cast::new().await;
    for (who, c) in k.unscoped() {
        let handle = if who == "token" { "links" } else { "cards" };
        let bot = make_bot(c, handle).await;
        c.wpatch(&format!("/bots/{bot}"), &json!({ "description": "own" }))
            .await
            .expect(200);
        let token = bot_token(c, &bot).await;
        c.wdelete(&format!("/bots/{bot}/tokens/{token}"))
            .await
            .expect(204);
        let command = json!({ "name": handle, "description": "d", "bot": bot });
        c.wpost("/commands", &command).await.expect(201);
        c.wdelete(&format!("/commands/{handle}")).await.expect(204);
        c.wdelete(&format!("/bots/{bot}")).await.expect(204);
    }
}

// ---------------------------------------------------------------- event subscriptions

/// A subscription of Bob's bot and one of the administrator's. A chat session
/// never reaches these calls; a personal token does with `subscriptions`.
struct Subs {
    /// Keeps the server running.
    _k: Cast,
    rx: Receiver,
    their_bot: String,
    theirs: String,
    own_bot: String,
    own: String,
    /// The administrator's token with `subscriptions` and no `admin`.
    narrow: Client,
    /// The same with `admin`.
    full: Client,
}

impl Subs {
    async fn new() -> Self {
        let rx = start_receiver(|_| Answer::ok()).await;
        let k = Cast::on(start_with(allow_receiver(&rx)).await).await;
        let (their_bot, theirs) = subscribed_bot(&k, &k.b, "helper", &rx).await;
        let (own_bot, own) = subscribed_bot(&k, &k.a, "deployer", &rx).await;
        let (narrow, _) = pat_client(&k.srv, &k.a, &["subscriptions", "history_read"]).await;
        k.a.patch_json("/v1/admin/org", &json!({ "allow_admin_tokens": true }))
            .await
            .expect(200);
        let (full, _) = pat_client(&k.srv, &k.a, &["subscriptions", "admin"]).await;
        Self {
            _k: k,
            rx,
            their_bot,
            theirs,
            own_bot,
            own,
            narrow,
            full,
        }
    }

    /// Without the scope the call on another member's subscription (at
    /// `rest` after its id) answers as it does for one that does not exist.
    async fn is_unknown(&self, method: &str, rest: &str, body: Value) {
        let of = |id: &str| format!("/subscriptions/{id}{rest}");
        let want = answer(&self.narrow, method, &of("sub_unknown"), &body).await;
        assert_eq!(want, (404, "not_found".to_owned()));
        let got = answer(&self.narrow, method, &of(&self.theirs), &body).await;
        assert_eq!(got, want, "{method} {rest} {body}");
    }

    /// The state of Bob's subscription, `None` once it is gone.
    async fn their_state(&self) -> Option<String> {
        let r = self.full.wget("/subscriptions").await;
        r.expect(200);
        let v = r.json();
        let row = v["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|x| x["id"] == self.theirs.as_str())?;
        Some(row["state"].as_str().expect("state").to_owned())
    }
}

/// A bot of `owner` with one subscription: the ids of both.
async fn subscribed_bot(k: &Cast, owner: &Client, name: &str, rx: &Receiver) -> (String, String) {
    let bot = make_bot(owner, name).await;
    let c = bot_client(&k.srv, owner, &bot, &["subscriptions", "history_read"]).await;
    let body = json!({ "url": rx.url("/in"), "events": ["message_posted"] });
    let id = id_of(&c.wpost("/subscriptions", &body).await);
    (bot, id)
}

#[tokio::test]
async fn listing_subscriptions_shows_only_those_of_their_own_bots() {
    let s = Subs::new().await;
    assert_eq!(ids(&s.narrow, "/subscriptions").await, [s.own.as_str()]);
    let all = ids(&s.full, "/subscriptions").await;
    assert!(
        all.contains(&s.own) && all.contains(&s.theirs),
        "with the scope: {all:?}"
    );
}

#[tokio::test]
async fn switching_off_a_subscription_of_another_members_bot() {
    let s = Subs::new().await;
    let off = json!({ "enabled": false });
    s.is_unknown("PATCH", "", off.clone()).await;
    assert_eq!(s.their_state().await.as_deref(), Some("active"));
    let r = s
        .full
        .wpatch(&format!("/subscriptions/{}", s.theirs), &off)
        .await;
    r.expect(200);
    assert_eq!(s.their_state().await.as_deref(), Some("disabled"));
}

#[tokio::test]
async fn deleting_a_subscription_of_another_members_bot() {
    let s = Subs::new().await;
    s.is_unknown("DELETE", "", Value::Null).await;
    assert_eq!(s.their_state().await.as_deref(), Some("active"));
    s.full
        .wdelete(&format!("/subscriptions/{}", s.theirs))
        .await
        .expect(204);
    assert_eq!(s.their_state().await, None);
}

#[tokio::test]
async fn changing_a_subscription_of_another_members_bot() {
    let s = Subs::new().await;
    // These stay with the bot's owner, whatever the scope.
    for (method, rest, body) in [
        ("PATCH", "", json!({ "enabled": true })),
        ("PATCH", "", json!({ "events": ["message_updated"] })),
        ("POST", "/rotate", Value::Null),
    ] {
        let path = format!("/subscriptions/{}{rest}", s.theirs);
        let got = answer(&s.full, method, &path, &body).await;
        assert_eq!(got.0, 403, "with the scope: {method} {rest} {body}");
        s.is_unknown(method, rest, body).await;
    }
}

#[tokio::test]
async fn subscribing_for_another_members_bot() {
    let s = Subs::new().await;
    let body =
        |bot: &str| json!({ "url": s.rx.url("/in"), "events": ["message_posted"], "bot": bot });
    let want = answer(&s.narrow, "POST", "/subscriptions", &body("u_unknown")).await;
    assert_eq!(want.0, 400);
    let got = answer(&s.narrow, "POST", "/subscriptions", &body(&s.their_bot)).await;
    assert_eq!(got, want);
}

#[tokio::test]
async fn an_admin_manages_the_subscriptions_of_their_own_bot_without_the_scope() {
    let s = Subs::new().await;
    let c = &s.narrow;
    let body = json!({ "url": s.rx.url("/in"), "events": ["message_posted"], "bot": s.own_bot });
    id_of(&c.wpost("/subscriptions", &body).await);
    let path = format!("/subscriptions/{}", s.own);
    for body in [
        json!({ "enabled": false }),
        json!({ "enabled": true }),
        json!({ "events": ["message_updated"] }),
    ] {
        c.wpatch(&path, &body).await.expect(200);
    }
    c.wpost(&format!("{path}/rotate"), &Value::Null)
        .await
        .expect(200);
    c.wdelete(&path).await.expect(204);
}

// ---------------------------------------------------------------- commands, shortcuts, steps

#[tokio::test]
async fn registering_a_command_for_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    let body = json!({ "name": "ticket", "description": "files a ticket", "bot": bot });
    k.counts_as_a_member("POST", "/commands", body, 201).await;
}

#[tokio::test]
async fn removing_a_command_of_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    let body = json!({ "name": "ticket", "description": "files a ticket", "bot": bot });
    k.b.wpost("/commands", &body).await.expect(201);
    k.counts_as_a_member("DELETE", "/commands/ticket", Value::Null, 204)
        .await;
}

fn shortcut(bot: &str) -> Value {
    json!({ "id": "file", "kind": "global", "name": "File", "description": "d", "bot": bot })
}

#[tokio::test]
async fn registering_a_shortcut_for_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    k.counts_as_a_member("POST", "/shortcuts", shortcut(&bot), 201)
        .await;
}

#[tokio::test]
async fn removing_a_shortcut_of_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    k.b.wpost("/shortcuts", &shortcut(&bot)).await.expect(201);
    k.counts_as_a_member(
        "DELETE",
        &format!("/shortcuts/{bot}/file"),
        Value::Null,
        204,
    )
    .await;
}

fn step(bot: &str) -> Value {
    json!({ "name": "file", "description": "d", "inputs": [], "outputs": [], "bot": bot })
}

#[tokio::test]
async fn registering_a_workflow_step_for_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    k.counts_as_a_member("POST", "/workflow-steps", step(&bot), 201)
        .await;
}

#[tokio::test]
async fn removing_a_workflow_step_of_another_members_bot() {
    let k = Cast::new().await;
    let bot = make_bot(&k.b, "helper").await;
    k.b.wpost("/workflow-steps", &step(&bot)).await.expect(201);
    let rest = format!("/workflow-steps/{bot}/file");
    k.counts_as_a_member("DELETE", &rest, Value::Null, 204)
        .await;
}

// ---------------------------------------------------------------- workflows

/// A workflow of `owner` that posts in `general`.
async fn workflow(owner: &Client, trigger: Value) -> String {
    let g = owner.conversation("general").await;
    let steps = json!([{ "type": "send_message", "to": { "conversation": g.id }, "text": "hi" }]);
    wf_make(owner, trigger, steps).await
}

#[tokio::test]
async fn listing_workflows_shows_only_their_own() {
    let k = Cast::new().await;
    let theirs = workflow(&k.b, manual()).await;
    let own = workflow(&k.a, manual()).await;
    k.lists_only_their_own("/workflows", Some(&own), &theirs)
        .await;
}

#[tokio::test]
async fn reading_another_members_workflow() {
    let k = Cast::new().await;
    let wf = workflow(&k.b, manual()).await;
    k.counts_as_a_member("GET", &format!("/workflows/{wf}"), Value::Null, 200)
        .await;
}

#[tokio::test]
async fn renaming_another_members_workflow() {
    let k = Cast::new().await;
    let wf = workflow(&k.b, manual()).await;
    let body = json!({ "name": "renamed" });
    k.counts_as_a_member("PATCH", &format!("/workflows/{wf}"), body, 200)
        .await;
}

#[tokio::test]
async fn deleting_another_members_workflow() {
    let k = Cast::new().await;
    let wf = workflow(&k.b, manual()).await;
    k.counts_as_a_member("DELETE", &format!("/workflows/{wf}"), Value::Null, 204)
        .await;
}

#[tokio::test]
async fn publishing_another_members_workflow() {
    let k = Cast::new().await;
    let wf = workflow(&k.b, manual()).await;
    // Not with the scope either: only the owner publishes, and an
    // administrator takes the workflow over first.
    k.counts_as_a_member("POST", &format!("/workflows/{wf}/publish"), json!({}), 403)
        .await;
}

#[tokio::test]
async fn unpublishing_another_members_workflow() {
    let k = Cast::new().await;
    let wf = workflow(&k.b, manual()).await;
    wf_publish(&k.b, &wf).await.expect(200);
    let rest = format!("/workflows/{wf}/unpublish");
    k.counts_as_a_member("POST", &rest, json!({}), 200).await;
}

#[tokio::test]
async fn rotating_the_webhook_of_another_members_workflow() {
    let k = Cast::new().await;
    let wf = workflow(&k.b, json!({ "kind": "webhook", "variables": [] })).await;
    let rest = format!("/workflows/{wf}/webhook/rotate");
    k.counts_as_a_member("POST", &rest, json!({}), 403).await;
}

#[tokio::test]
async fn reading_the_versions_of_another_members_workflow() {
    let k = Cast::new().await;
    let wf = workflow(&k.b, manual()).await;
    let rest = format!("/workflows/{wf}/versions");
    k.counts_as_a_member("GET", &rest, Value::Null, 200).await;
}

#[tokio::test]
async fn reading_the_runs_of_another_members_workflow() {
    let k = Cast::new().await;
    let wf = workflow(&k.b, manual()).await;
    wf_publish(&k.b, &wf).await.expect(200);
    let g = k.b.conversation("general").await;
    let r =
        k.b.wpost(
            &format!("/workflows/{wf}/run"),
            &json!({ "conversation": g.id }),
        )
        .await;
    r.expect(202);
    let run = r.json()["run"].as_str().unwrap().to_owned();
    let rest = format!("/workflows/{wf}/runs");
    k.counts_as_a_member("GET", &format!("{rest}/{run}"), Value::Null, 200)
        .await;
    k.counts_as_a_member("GET", &rest, Value::Null, 200).await;
}

// ---------------------------------------------------------------- lists of the workspace

#[tokio::test]
async fn listing_webhooks_shows_only_their_own() {
    let k = Cast::new().await;
    let g = k.a.conversation("general").await;
    let hook = |name: &str| json!({ "conversation": g.id, "name": name });
    let theirs = id_of(&k.b.wpost("/webhooks", &hook("theirs")).await);
    let own = id_of(&k.a.wpost("/webhooks", &hook("own")).await);
    k.lists_only_their_own("/webhooks", Some(&own), &theirs)
        .await;
}

#[tokio::test]
async fn listing_invite_requests_shows_only_their_own() {
    let k = Cast::new().await;
    let ask = json!({ "email": "friend@example.org", "reason": "joins" });
    let theirs = id_of(&k.b.wpost("/invite-requests", &ask).await);
    k.lists_only_their_own("/invite-requests", None, &theirs)
        .await;
}

async fn cast_with_mail() -> Cast {
    let srv = start_with(|c| {
        c.inbound_mail = Some(InboundMailConfig {
            domain: "mail.example.org".into(),
            secret: "relay-hand-off-".repeat(3),
            max_message_bytes: 1 << 20,
        });
    })
    .await;
    Cast::on(srv).await
}

async fn posting_address(c: &Client) -> String {
    let g = c.conversation("general").await;
    let body = json!({ "conversation": g.id });
    id_of(&c.wpost("/email-addresses", &body).await)
}

#[tokio::test]
async fn listing_posting_addresses_shows_only_their_own() {
    let k = cast_with_mail().await;
    let theirs = posting_address(&k.b).await;
    let own = posting_address(&k.a).await;
    k.lists_only_their_own("/email-addresses", Some(&own), &theirs)
        .await;
}

#[tokio::test]
async fn revoking_another_members_posting_address() {
    let k = cast_with_mail().await;
    let id = posting_address(&k.b).await;
    let rest = format!("/email-addresses/{id}");
    k.counts_as_a_member("DELETE", &rest, Value::Null, 204)
        .await;
}

// ---------------------------------------------------------------- user groups

/// A group that Alice made, with Bob in it.
async fn group(k: &Cast) -> String {
    let body = json!({ "handle": "writers", "name": "Writers", "member_ids": [k.b.user_id] });
    id_of(&k.a.wpost("/user-groups", &body).await)
}

#[tokio::test]
async fn making_a_user_group_where_only_admins_do() {
    let k = Cast::new().await;
    let body = json!({ "handle": "writers", "name": "Writers" });
    k.counts_as_a_member("POST", "/user-groups", body, 201)
        .await;
}

#[tokio::test]
async fn changing_a_user_group_where_only_admins_do() {
    let k = Cast::new().await;
    let g = group(&k).await;
    let body = json!({ "name": "Editors" });
    k.counts_as_a_member("PATCH", &format!("/user-groups/{g}"), body, 200)
        .await;
}

#[tokio::test]
async fn adding_to_a_user_group_where_only_admins_do() {
    let k = Cast::new().await;
    let g = group(&k).await;
    let body = json!({ "user_ids": [k.c.user_id] });
    k.counts_as_a_member("POST", &format!("/user-groups/{g}/members"), body, 200)
        .await;
}

#[tokio::test]
async fn removing_from_a_user_group_where_only_admins_do() {
    let k = Cast::new().await;
    let g = group(&k).await;
    let rest = format!("/user-groups/{g}/members/{}", k.b.user_id);
    k.counts_as_a_member("DELETE", &rest, Value::Null, 200)
        .await;
}

#[tokio::test]
async fn deleting_a_user_group_where_only_admins_do() {
    let k = Cast::new().await;
    let g = group(&k).await;
    k.counts_as_a_member("DELETE", &format!("/user-groups/{g}"), Value::Null, 204)
        .await;
}

#[tokio::test]
async fn where_members_manage_user_groups_so_does_a_browser() {
    let k = Cast::new().await;
    k.a.set_perm("manage_user_groups", "members").await;
    let g = group(&k).await;
    for (_, c) in k.unscoped() {
        c.wpatch(&format!("/user-groups/{g}"), &json!({ "name": "Editors" }))
            .await
            .expect(200);
        let members = format!("/user-groups/{g}/members");
        c.wpost(&members, &json!({ "user_ids": [k.c.user_id] }))
            .await
            .expect(200);
        c.wdelete(&format!("{members}/{}", k.c.user_id))
            .await
            .expect(200);
    }
    k.chat
        .wdelete(&format!("/user-groups/{g}"))
        .await
        .expect(204);
}

// ---------------------------------------------------------------- `policies.can`

/// The permissions whose call takes the scope into account.
const SCOPED: [&str; 3] = [
    "set_conversation_retention",
    "create_webhooks",
    "manage_user_groups",
];

/// Which of [`SCOPED`] `p` allows. What stays by role is asserted here.
fn scoped(p: &Policies) -> Vec<&'static str> {
    for key in ["delete_any", "create_bots", "create_channel"] {
        assert!(p.can(key), "{key} stays by role");
    }
    SCOPED.into_iter().filter(|k| p.can(k)).collect()
}

#[tokio::test]
async fn policies_say_what_the_calls_do_without_the_scope() {
    let k = Cast::new().await;
    k.a.set_perm("create_webhooks", "admins").await;
    let mut wrong = vec![];
    for (who, c) in k.unscoped() {
        let got = scoped(&c.bootstrap().await.policies);
        if !got.is_empty() {
            wrong.push(format!("{who}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "allowed without the scope: {wrong:#?}");
    assert_eq!(scoped(&k.a.bootstrap().await.policies), SCOPED);
    // What members may do, an administrator may without the scope.
    k.a.set_perm("create_webhooks", "members").await;
    assert_eq!(
        scoped(&k.chat.bootstrap().await.policies),
        ["create_webhooks"]
    );
}

#[tokio::test]
async fn a_live_policy_change_says_what_the_calls_do_without_the_scope() {
    let k = Cast::new().await;
    let start = k.a.bootstrap().await.seq;
    let (mut with, mut without) = (k.a.live().await, k.chat.live().await);
    k.a.set_perm("create_webhooks", "admins").await;
    let changed = |e: &[protocol::DurableEvent]| has(e, "policies_changed");
    let seen = collect_events(&mut without, changed).await;
    let Event::PoliciesChanged { policies } = of(&seen, "policies_changed")[0] else {
        unreachable!()
    };
    assert_eq!(scoped(policies), [""; 0], "live, without the scope");
    let seen = collect_events(&mut with, changed).await;
    let Event::PoliciesChanged { policies } = of(&seen, "policies_changed")[0] else {
        unreachable!()
    };
    assert_eq!(scoped(policies), SCOPED, "live, with the scope");
    // The same after a reconnect that replays it.
    let mut again = k.chat.events(Some(start), None).await;
    again.hello().await;
    let seen = collect_events(&mut again, changed).await;
    let Event::PoliciesChanged { policies } = of(&seen, "policies_changed")[0] else {
        unreachable!()
    };
    assert_eq!(scoped(policies), [""; 0], "replayed, without the scope");
}

/// Inviting and managing the workspace: a token also needs the `admin` scope,
/// a browser session is told what the role allows.
const BY_TOKEN: [&str; 2] = ["invite_workspace", "manage_workspace"];

fn by_token(p: &Policies) -> Vec<&'static str> {
    BY_TOKEN.into_iter().filter(|k| p.can(k)).collect()
}

#[tokio::test]
async fn a_token_without_the_scope_is_not_told_it_may_invite_or_manage() {
    let k = Cast::new().await;
    assert_eq!(by_token(&k.pat.bootstrap().await.policies), [""; 0]);
    assert_eq!(by_token(&k.chat.bootstrap().await.policies), BY_TOKEN);
    assert_eq!(by_token(&k.a.bootstrap().await.policies), BY_TOKEN);
    k.a.patch_json("/v1/admin/org", &json!({ "allow_admin_tokens": true }))
        .await
        .expect(200);
    let (admin_pat, _) = pat_client(&k.srv, &k.a, &["admin"]).await;
    assert_eq!(by_token(&admin_pat.bootstrap().await.policies), BY_TOKEN);
    // Nor a member's token where members may invite: the call refuses it too.
    k.a.set_perm("invite_workspace", "members").await;
    let (bob_pat, _) = pat_client(&k.srv, &k.b, &protocol::scopes::NAMED).await;
    assert_eq!(by_token(&bob_pat.bootstrap().await.policies), [""; 0]);
    assert_eq!(
        by_token(&k.b.bootstrap().await.policies),
        ["invite_workspace"]
    );
}

#[tokio::test]
async fn a_live_policy_change_tells_a_token_and_a_browser_apart() {
    let k = Cast::new().await;
    let start = k.a.bootstrap().await.seq;
    let (mut token, mut browser) = (k.pat.live().await, k.chat.live().await);
    k.a.set_perm("create_webhooks", "admins").await;
    let changed = |e: &[protocol::DurableEvent]| has(e, "policies_changed");
    for (who, socket, want) in [
        ("token", &mut token, &[][..]),
        ("browser", &mut browser, &BY_TOKEN[..]),
    ] {
        let seen = collect_events(socket, changed).await;
        let Event::PoliciesChanged { policies } = of(&seen, "policies_changed")[0] else {
            unreachable!()
        };
        assert_eq!(by_token(policies), want, "live, {who}");
    }
    let mut again = k.pat.events(Some(start), None).await;
    again.hello().await;
    let seen = collect_events(&mut again, changed).await;
    let Event::PoliciesChanged { policies } = of(&seen, "policies_changed")[0] else {
        unreachable!()
    };
    assert_eq!(by_token(policies), [""; 0], "replayed, token");
}

// ---------------------------------------------------------------- moderation needs the role alone

#[tokio::test]
async fn an_admin_moderates_messages_and_link_previews_from_a_browser() {
    let k = Cast::new().await;
    let g = k.b.conversation("general").await;
    for (_, c) in k.unscoped() {
        let m = k.b.post(&g.id, "look at https://example.com").await;
        let message = format!("/conversations/{}/messages/{}", g.id, m.ts);
        c.wdelete(&format!("{message}/previews")).await.expect(204);
        let r = c.delete_message(&g.id, m.ts).await;
        assert!(r.status < 300, "{}", shown(&r));
    }
}

#[tokio::test]
async fn an_admin_moderates_files_and_public_links_from_a_browser() {
    let k = Cast::new().await;
    k.a.patch_settings(&json!({ "public_links": true }))
        .await
        .expect(200);
    let g = k.b.conversation("general").await;
    for (_, c) in k.unscoped() {
        let f = k.b.upload("n.txt", "text/plain", b"words".to_vec()).await;
        let post = json!({ "text": "a file", "files": [f.id], "client_msg_id": f.id });
        let rest = format!("/conversations/{}/messages", g.id);
        k.b.wpost(&rest, &post).await.expect(201);
        let link = format!("/files/{}/public-link", f.id);
        c.wput(&link, &json!({})).await.expect(201);
        c.wget(&link).await.expect(200);
        c.wdelete(&link).await.expect(204);
        c.wpatch(&format!("/files/{}", f.id), &json!({ "title": "renamed" }))
            .await
            .expect(200);
        c.delete_file(&f.id).await.expect(204);
    }
}

#[tokio::test]
async fn an_admin_moderates_documents_from_a_browser() {
    let k = Cast::new().await;
    for (_, c) in k.unscoped() {
        let (doc, _) = doc_shared_with(&k.b, &[&k.a]).await;
        c.wget(&format!("/documents/{doc}/shares"))
            .await
            .expect(200);
        c.wdelete(&format!("/documents/{doc}")).await.expect(204);
    }
}

#[tokio::test]
async fn an_admin_removes_somebody_from_a_call_from_a_browser() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|cfg| cfg.relay = Some(server_http::media::RelayConfig::default())),
        ..Opts::default()
    })
    .await;
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    let chat = chat_session(&srv, "alice").await;
    let g = b.conversation("general").await;
    let r = b.call_start(&g.id, &json!({})).await;
    r.expect(201);
    let call = r.json()["call"]["id"].as_str().unwrap().to_owned();
    c.call_action(&call, "join").await.expect(200);
    chat.wdelete(&format!("/calls/{call}/participants/{}", c.user_id))
        .await
        .expect(204);
}
