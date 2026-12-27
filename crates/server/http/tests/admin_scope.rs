//! Administration needs the role and the `admin` scope: an administrator's
//! session with the `chat` scope (a browser) is refused every administration
//! call, keeps what any member may do, and the same calls pass with the scope.

use test_support as common;

use common::adm::pat_client;
use common::auth::{chat_session, start, start_with};
use common::auto::make_bot;
use common::http::{Client, Resp};
use protocol::ErrorCode;
use reqwest::Method;
use serde_json::{Value, json};
use server_http::auth::scopes::TABLE;

/// Rows of the table that say `admin` where a member may do it for what is
/// theirs: without the scope an administrator counts as a member there. Adding
/// one is a security decision: its handler has to narrow the caller itself.
const MEMBERS_OWN: &[(&str, &str)] = &[
    ("POST", "v1/admin/workspaces"),
    ("POST", "v1/admin/invites/{id}/resend"),
    ("POST", "w/admin/invites"),
    ("DELETE", "w/app-grants/{id}"),
    ("GET", "w/integrations"),
    ("DELETE", "w/integrations/{id}"),
    ("GET", "w/integrations/requests"),
    ("POST", "w/integrations/requests"),
    ("POST", "w/webhooks"),
    ("PATCH", "w/webhooks/{id}"),
    ("DELETE", "w/webhooks/{id}"),
    ("POST", "w/webhooks/{id}/rotate"),
];

/// Rows whose scope is a token's own (a bot manages its subscriptions), where
/// a person is always an administrator.
const PEOPLE_ARE_ADMINS: &[&str] = &[
    "w/subscriptions",
    "w/subscriptions/{id}",
    "w/subscriptions/{id}/rotate",
];

/// The scope a refusal names (`error.detail.scope`), if any.
fn refused_scope(r: &Resp) -> Option<String> {
    if r.status != 403 {
        return None;
    }
    r.json()["error"]["detail"]["scope"]
        .as_str()
        .map(str::to_owned)
}

fn needs_admin(r: &Resp) -> bool {
    refused_scope(r).as_deref() == Some("admin")
}

fn shown(r: &Resp) -> String {
    format!("{} {}", r.status, String::from_utf8_lossy(&r.body))
}

/// The path of a table pattern in workspace `ws`, `None` for a page or probe.
fn concrete(pattern: &str, ws: &str) -> Option<String> {
    let rest = match pattern.strip_prefix("w/") {
        Some(r) => format!("v1/workspaces/{ws}/{r}"),
        None if pattern.starts_with("v1/") => pattern.to_owned(),
        None => return None,
    };
    Some(rest.split('/').fold(String::new(), |out, seg| {
        out + "/" + if seg.starts_with('{') { "x" } else { seg }
    }))
}

async fn call(c: &Client, method: &str, path: &str) -> Resp {
    let body = (method != "GET").then(|| b"{}".to_vec());
    c.send(Method::from_bytes(method.as_bytes()).unwrap(), path, body)
        .await
}

/// Every one of `calls` is refused to an administrator's `chat` session with
/// the scope named, and gets past the scope check with the `admin` scope.
async fn only_with_the_admin_scope(calls: &[(&str, &str)]) {
    let srv = start().await;
    let a = srv.client("alice").await;
    let chat = chat_session(&srv, "alice").await;
    assert_eq!(chat.user_id, a.user_id, "the same administrator");
    let mut bad = vec![];
    for (method, pattern) in calls {
        let path = concrete(pattern, &a.ws).unwrap();
        let r = call(&chat, method, &path).await;
        if !needs_admin(&r) {
            bad.push(format!("{method} {pattern} without admin: {}", shown(&r)));
        }
        let r = call(&a, method, &path).await;
        if refused_scope(&r).is_some() || matches!(r.status, 401 | 405) {
            bad.push(format!("{method} {pattern} with admin: {}", shown(&r)));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[tokio::test]
async fn deciding_invite_requests_needs_the_admin_scope() {
    only_with_the_admin_scope(&[
        ("POST", "w/invite-requests/{id}/approve"),
        ("POST", "w/invite-requests/{id}/deny"),
    ])
    .await;
}

#[tokio::test]
async fn managing_apps_needs_the_admin_scope() {
    only_with_the_admin_scope(&[
        ("GET", "w/integrations/clients"),
        ("POST", "w/integrations/clients"),
        ("PATCH", "w/integrations/clients/{id}"),
        ("DELETE", "w/integrations/clients/{id}"),
        ("POST", "w/integrations/clients/{id}/rotate"),
        ("PUT", "w/integrations/clients/{id}/approval"),
        ("POST", "w/integrations/requests/{id}/approve"),
        ("POST", "w/integrations/requests/{id}/deny"),
        ("GET", "w/app-grants"),
    ])
    .await;
}

#[tokio::test]
async fn reading_the_access_logs_needs_the_admin_scope() {
    only_with_the_admin_scope(&[
        ("GET", "w/integration-log"),
        ("GET", "w/members/{u}/sign-ins"),
    ])
    .await;
    // One's own sign-ins are not administration.
    let srv = start().await;
    let chat = chat_session(&srv, "alice").await;
    chat.wget(&format!("/members/{}/sign-ins", chat.user_id))
        .await
        .expect(200);
}

#[tokio::test]
async fn link_preview_and_link_domain_rules_need_the_admin_scope() {
    only_with_the_admin_scope(&[
        ("GET", "w/admin/link-previews"),
        ("PUT", "w/admin/link-previews"),
        ("GET", "w/link-domains"),
        ("POST", "w/bots/{id}/link-domains/{d}/approve"),
    ])
    .await;
}

#[tokio::test]
async fn groups_and_deleting_a_conversation_need_the_admin_scope() {
    only_with_the_admin_scope(&[
        ("POST", "w/groups"),
        ("PATCH", "w/groups/{g}"),
        ("DELETE", "w/groups/{g}"),
        ("DELETE", "w/conversations/{c}"),
    ])
    .await;
    // The refusal comes before the change.
    let srv = start().await;
    let a = srv.client("alice").await;
    let chat = chat_session(&srv, "alice").await;
    let ch = a.create_channel("doomed", "channel", &[]).await;
    let path = format!("/conversations/{}", ch.id);
    assert!(needs_admin(&chat.wdelete(&path).await));
    a.wget(&path).await.expect(200);
    let r = a.wdelete(&path).await;
    assert!(matches!(r.status, 200 | 204), "{}", shown(&r));
}

#[tokio::test]
async fn taking_over_a_bot_or_a_workflow_needs_the_admin_scope() {
    only_with_the_admin_scope(&[
        ("POST", "w/bots/{id}/takeover"),
        ("POST", "w/workflows/{id}/takeover"),
    ])
    .await;
}

#[tokio::test]
async fn automatic_replies_and_storage_need_the_admin_scope() {
    only_with_the_admin_scope(&[
        ("POST", "w/auto-replies"),
        ("PATCH", "w/auto-replies/{id}"),
        ("DELETE", "w/auto-replies/{id}"),
        ("GET", "w/storage"),
    ])
    .await;
    // Reading the automatic replies stays open to members.
    let srv = start().await;
    let chat = chat_session(&srv, "alice").await;
    chat.wget("/auto-replies").await.expect(200);
}

#[tokio::test]
async fn managing_subscriptions_as_a_person_needs_the_admin_scope() {
    only_with_the_admin_scope(&[
        ("GET", "w/subscriptions"),
        ("POST", "w/subscriptions"),
        ("PATCH", "w/subscriptions/{id}"),
        ("DELETE", "w/subscriptions/{id}"),
        ("POST", "w/subscriptions/{id}/rotate"),
    ])
    .await;
    // A personal token says it with the scope of its own.
    let srv = start().await;
    let a = srv.client("alice").await;
    let (tok, _) = pat_client(&srv, &a, &["subscriptions"]).await;
    tok.wget("/subscriptions").await.expect(200);
}

#[tokio::test]
async fn a_personal_token_without_admin_does_not_administer_either() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (tok, _) = pat_client(
        &srv,
        &a,
        &["chat_write", "files_read", "users_read", "workflow_steps"],
    )
    .await;
    let mut bad = vec![];
    for (method, pattern) in [
        ("POST", "w/bots/{id}/takeover"),
        ("POST", "w/workflows/{id}/takeover"),
        ("POST", "w/auto-replies"),
        ("DELETE", "w/auto-replies/{id}"),
        ("GET", "w/link-domains"),
        ("POST", "w/bots/{id}/link-domains/{d}/approve"),
        ("GET", "w/storage"),
        ("GET", "w/members/{u}/sign-ins"),
    ] {
        let r = call(&tok, method, &concrete(pattern, &a.ws).unwrap()).await;
        if !needs_admin(&r) {
            bad.push(format!("{method} {pattern}: {}", shown(&r)));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The guard: the scope table decides for sessions too, so a route added to
/// it as `admin` is refused without the scope whatever its handler does, and
/// every other row keeps working for a browser.
#[tokio::test]
async fn a_chat_session_is_refused_exactly_the_administration_rows_of_the_table() {
    const WRITES: [&str; 4] = ["POST", "PUT", "PATCH", "DELETE"];
    let srv = start_with(|cfg| cfg.rate_limits.enabled = false).await;
    let chat = chat_session(&srv, "alice").await;
    let (mut refused, mut open, mut bad) = (0, 0, vec![]);
    for (pattern, read, write) in TABLE {
        let Some(path) = concrete(pattern, &chat.ws) else {
            continue;
        };
        if [*read, *write].contains(&"public") {
            continue;
        }
        for (cell, methods) in [(*read, &["GET"][..]), (*write, &WRITES[..])] {
            // Writes to the caller's own account may end this very session.
            let own = pattern.starts_with("v1/me/")
                || pattern.starts_with("v1/devices")
                || pattern.ends_with("/leave");
            if own && cell != "-" && methods.len() > 1 {
                continue;
            }
            let mut answered = 0;
            for method in methods {
                let r = call(&chat, method, &path).await;
                assert_ne!(r.status, 429, "{method} {pattern}");
                if r.status == 405 {
                    continue;
                }
                answered += 1;
                let ctx = format!("{method} {pattern} ({cell}): {}", shown(&r));
                let own = MEMBERS_OWN.contains(&(*method, *pattern));
                let admin = PEOPLE_ARE_ADMINS.contains(pattern)
                    || (*method, *pattern) == ("DELETE", "w/conversations/{c}")
                    // Of another person, as `x` is.
                    || *pattern == "w/members/{u}/sign-ins"
                    || (cell == "admin" && !own);
                match (admin, needs_admin(&r)) {
                    (true, true) => refused += 1,
                    // A member's own calls have tests of their own below.
                    (false, refusal) if r.status != 401 && (own || !refusal) => open += 1,
                    _ => bad.push(ctx),
                }
            }
            // The table names a method class if and only if the route has it.
            if (answered == 0) != (cell == "-") {
                bad.push(format!("{pattern} {methods:?}: table says {cell}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}:\n{}", bad.len(), bad.join("\n"));
    assert!(refused > 50 && open > 150, "{refused} refused, {open} open");
}

fn ids(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn without_the_scope_an_admin_manages_webhooks_as_a_member() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let chat = chat_session(&srv, "alice").await;
    let g = a.conversation("general").await;
    let new = |name: &str| json!({ "conversation": g.id, "name": name });
    // The workspace lets only admins make them: the role alone is not enough.
    let e = chat
        .wpost("/webhooks", &new("CI"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "create_webhooks");
    a.set_perm("create_webhooks", "members").await;
    let id_of = |r: Resp| r.json()["id"].as_str().unwrap().to_owned();
    let bobs = b.wpost("/webhooks", &new("Bobs")).await;
    bobs.expect(201);
    let bobs = id_of(bobs);
    // Somebody else's webhook is out of reach.
    let path = format!("/webhooks/{bobs}");
    chat.wpatch(&path, &json!({ "name": "Taken" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    chat.wpost(&format!("{path}/rotate"), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    chat.wdelete(&path)
        .await
        .expect_error(404, ErrorCode::NotFound);
    // One's own is not, as for any member, without @channel mentions.
    let mine = chat.wpost("/webhooks", &new("Mine")).await;
    mine.expect(201);
    let mine = format!("/webhooks/{}", id_of(mine));
    chat.wpatch(&mine, &json!({ "name": "Still mine" }))
        .await
        .expect(200);
    chat.wpost(&format!("{mine}/rotate"), &json!({}))
        .await
        .expect(200);
    chat.wdelete(&mine).await.expect(204);
    let mut loud = new("Loud");
    loud["can_broadcast"] = json!(true);
    chat.wpost("/webhooks", &loud)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // With the scope the admin manages all of them.
    a.wpost("/webhooks", &loud).await.expect(201);
    a.wpatch(&path, &json!({ "name": "Renamed" }))
        .await
        .expect(200);
    a.wpost(&format!("{path}/rotate"), &json!({}))
        .await
        .expect(200);
    a.wdelete(&path).await.expect(204);
}

#[tokio::test]
async fn without_the_scope_an_admin_sees_only_their_own_app_requests() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let chat = chat_session(&srv, "alice").await;
    let c = a
        .wpost(
            "/integrations/clients",
            &json!({ "name": "Ticketer", "redirect_uris": [common::apps::CB],
                     "scopes": ["history_read"] }),
        )
        .await;
    c.expect(201);
    let r = b
        .wpost(
            "/integrations/requests",
            &json!({ "client": c.json()["id"], "reason": "tickets" }),
        )
        .await;
    r.expect(201);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let list = |c: Client| async move {
        let r = c.wget("/integrations/requests").await;
        r.expect(200);
        ids(&r.json())
    };
    assert!(list(chat).await.is_empty(), "another member's request");
    assert_eq!(list(b).await, std::slice::from_ref(&id));
    assert_eq!(list(a).await, [id]);
}

#[tokio::test]
async fn a_member_invites_from_a_browser_where_the_policy_says_so() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.set_perm("invite_workspace", "members").await;
    let invite = json!({ "role": "member" });
    let bob = chat_session(&srv, "bob").await;
    let r = bob.wpost("/admin/invites", &invite).await;
    r.expect(201);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    let resend = format!("/v1/admin/invites/{id}/resend");
    let r = bob.post_json(&resend, &json!({})).await;
    assert!(refused_scope(&r).is_none(), "{}", shown(&r));
    // The administrator's browser session has the role and not the scope.
    let chat = chat_session(&srv, "alice").await;
    assert!(needs_admin(&chat.wpost("/admin/invites", &invite).await));
    assert!(needs_admin(&chat.post_json(&resend, &json!({})).await));
}

#[tokio::test]
async fn without_the_scope_an_owner_creates_workspaces_as_a_member() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let chat = chat_session(&srv, "alice").await;
    let new = |name: &str| json!({ "name": name });
    let e = chat
        .post_json("/v1/admin/workspaces", &new("Browser"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "create_workspace");
    a.post_json("/v1/admin/workspaces", &new("Desktop"))
        .await
        .expect(201);
    // Where members may, so may a browser.
    a.patch_json(
        "/v1/admin/org",
        &json!({ "members_create_workspaces": true }),
    )
    .await
    .expect(200);
    chat.post_json("/v1/admin/workspaces", &new("Browser"))
        .await
        .expect(201);
}

/// The state of each link domain in a reply, as `(domain, state)`.
fn link_states(v: &Value) -> Vec<(String, String)> {
    v["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|d| {
            let s = |k: &str| d[k].as_str().expect(k).to_owned();
            (s("domain"), s("state"))
        })
        .collect()
}

#[tokio::test]
async fn an_admin_approves_link_domains_only_with_the_admin_scope() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let chat = chat_session(&srv, "alice").await;
    let (pat, _) = pat_client(&srv, &a, &["chat_write"]).await;
    // Both bots of the administrator's own, so the caller manages each.
    let mut wrong = Vec::new();
    for (who, handle, c) in [
        ("chat session", "cards", &chat),
        ("chat_write token", "links", &pat),
    ] {
        let bot = make_bot(&a, handle).await;
        let path = format!("/bots/{bot}/link-domains");
        let set = |c: &Client, domains: &[&str]| {
            let (c, path, body) = (c.clone(), path.clone(), json!({ "domains": domains }));
            async move {
                let r = c.wput(&path, &body).await;
                r.expect(200);
                link_states(&r.json())
            }
        };
        let pair = |d: &str, s: &str| (d.to_owned(), s.to_owned());
        let got = set(c, &["one.example.com"]).await;
        if got != [pair("one.example.com", "pending")] {
            wrong.push(format!("{who}, a new domain: {got:?}"));
        }
        // With the scope a new domain is approved at once.
        set(&a, &[]).await;
        let got = set(&a, &["one.example.com"]).await;
        assert_eq!(got, [pair("one.example.com", "approved")], "{who}");
        // An approved domain that stays in the list keeps its state.
        let got = set(c, &["one.example.com", "two.example.com"]).await;
        let want = [
            pair("one.example.com", "approved"),
            pair("two.example.com", "pending"),
        ];
        if got != want {
            wrong.push(format!("{who}, beside an approved one: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "approved without the scope: {wrong:#?}");
}

#[tokio::test]
async fn without_the_scope_an_admin_sets_retention_as_a_member() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let chat = chat_session(&srv, "alice").await;
    let (pat, _) = pat_client(&srv, &a, &["channels_manage"]).await;
    let ch = a.create_channel("notes", "channel", &[]).await;
    let days = |n: u32| json!({ "retention_days": n });
    let mut wrong = Vec::new();
    for (who, c) in [("chat session", &chat), ("channels_manage token", &pat)] {
        let r = c.patch_conv(&ch.id, &days(7)).await;
        let policy = (r.status == 403).then(|| r.json()["error"]["detail"]["policy"].clone());
        if policy != Some(json!("set_conversation_retention")) {
            wrong.push(format!("{who}: {}", shown(&r)));
        }
    }
    assert!(wrong.is_empty(), "set without the scope: {wrong:#?}");
    a.patch_conv(&ch.id, &days(7)).await.expect(200);
    // Where members may, so may a browser.
    a.set_perm("set_conversation_retention", "members").await;
    chat.patch_conv(&ch.id, &days(30)).await.expect(200);
}

#[tokio::test]
async fn an_admin_in_a_channel_moderates_it_from_a_browser() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let ch = b
        .create_channel("plans", "channel", &[&a.user_id, &c.user_id])
        .await;
    let chat = chat_session(&srv, "alice").await;
    chat.wdelete(&format!("/conversations/{}/members/{}", ch.id, c.user_id))
        .await
        .expect(204);
}

#[tokio::test]
async fn a_session_without_the_scope_cannot_make_an_admin_token() {
    let srv = start().await;
    let a = srv.client("alice").await;
    a.patch_json("/v1/admin/org", &json!({ "allow_admin_tokens": true }))
        .await
        .expect(200);
    let chat = chat_session(&srv, "alice").await;
    let r = chat.make_pat(&["admin"]).await;
    assert!(needs_admin(&r), "{}", r.status);
    // Any other token is a member's own business, and the scope makes the rest.
    chat.make_pat(&["chat_write"]).await.expect(201);
    a.make_pat(&["admin"]).await.expect(201);
}
