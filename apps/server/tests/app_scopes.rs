//! Named scopes of tokens: bot and app tokens hold named
//! scopes only, every route of the router needs its scope, narrowing removes
//! scopes at once and closes what they opened, the old names keep working, and
//! admin-only actions need the `admin` scope.

use crate::common;

use common::adm::pat_client;
use common::apps::{CB, Flow, flow};
use common::auth::*;
use common::auto::*;
use common::convs_people::types;
use common::db::sql_one;
use common::http::{Client, Resp, TestServer};
use parla_protocol::scopes::{NAMED, READ_SET};
use parla_server::auth::scopes::{self, Need, TABLE};
use reqwest::Method;
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn set_of(v: &Value) -> BTreeSet<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_owned())
        .collect()
}

fn names(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

/// The scope a refusal names (`error.detail.scope`), if any.
fn refused_scope(r: &Resp) -> Option<String> {
    (r.status == 403)
        .then(|| {
            r.json()["error"]["detail"]["scope"]
                .as_str()
                .map(str::to_owned)
        })
        .flatten()
}

async fn token_of(admin: &Client, bot: &str, scopes: &[&str]) -> Value {
    let r = admin
        .wpost(
            &format!("/bots/{bot}/tokens"),
            &json!({ "name": "t", "scopes": scopes }),
        )
        .await;
    r.expect(201);
    r.json()
}

#[tokio::test]
async fn a_token_holds_named_scopes_only() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bot = make_bot(&a, "expander").await;
    // Named scopes stand alone, in a fixed order, once each.
    let one = token_of(&a, &bot, &["pins_write", "history_read", "pins_write"]).await;
    assert_eq!(one["scopes"], json!(["history_read", "pins_write"]));
    // Without `scopes` a bot token gets the reads and the plain writes.
    let r = a
        .wpost(&format!("/bots/{bot}/tokens"), &json!({ "name": "t" }))
        .await;
    r.expect(201);
    let want: BTreeSet<String> =
        crate::common::sc::owned(&[crate::common::sc::READS, crate::common::sc::WRITES])
            .into_iter()
            .collect();
    assert_eq!(set_of(&r.json()["scopes"]), want);
    // The coarse names of earlier drafts are unknown scopes.
    for bad in ["read", "write", "files", "chat", "no_such_scope"] {
        a.wpost(
            &format!("/bots/{bot}/tokens"),
            &json!({ "name": "t", "scopes": [bad] }),
        )
        .await
        .expect(400);
    }
    // A bot token is never an admin token.
    a.wpost(
        &format!("/bots/{bot}/tokens"),
        &json!({ "name": "t", "scopes": ["admin"] }),
    )
    .await
    .expect(400);
}

#[tokio::test]
async fn a_client_registers_with_named_scopes_only() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let make = |scopes: Value| {
        let a = a.clone();
        async move {
            a.wpost(
                "/integrations/clients",
                &json!({ "name": "App", "redirect_uris": [CB], "scopes": scopes }),
            )
            .await
        }
    };
    let r = make(json!(crate::common::sc::of(&[
        crate::common::sc::READS,
        &["commands"]
    ])))
    .await;
    r.expect(201);
    let want: BTreeSet<String> = names(&READ_SET)
        .into_iter()
        .chain(["commands".to_owned()])
        .collect();
    assert_eq!(set_of(&r.json()["scopes"]), want);
    make(json!(["chat_write", "users_email_read"]))
        .await
        .expect(201);
    make(json!(["admin"])).await.expect(400);
    make(json!(["nope"])).await.expect(400);
    for old in ["read", "write", "files", "chat"] {
        make(json!([old])).await.expect(400);
    }
}

/// The path of a table pattern for workspace `ws`, `None` for a page or a probe.
fn concrete(pattern: &str, ws: &str) -> Option<String> {
    let rest = if let Some(r) = pattern.strip_prefix("w/") {
        format!("/v1/workspaces/{ws}/{r}")
    } else if pattern.starts_with("v1/") {
        format!("/{pattern}")
    } else {
        return None;
    };
    let mut out = String::new();
    for seg in rest.split('/').filter(|s| !s.is_empty()) {
        out.push('/');
        out.push_str(if seg.starts_with('{') { "x" } else { seg });
    }
    Some(out)
}

/// Routes whose writes change the caller's own credentials.
fn own_state(path: &str) -> bool {
    path.starts_with("/v1/me/") || path.starts_with("/v1/devices") || path.ends_with("/leave")
}

/// Sends `class` (read: `GET`; write: the first of `POST`, `PUT`, `PATCH`,
/// `DELETE` the route has) and returns the answer.
async fn probe(c: &Client, path: &str, read: bool) -> Resp {
    if read {
        return c.get(path).await;
    }
    for m in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
        let r = c.send(m, path, Some(b"{}".to_vec())).await;
        if r.status != 405 {
            return r;
        }
    }
    c.send(Method::POST, path, Some(b"{}".to_vec())).await
}

#[tokio::test]
async fn every_route_needs_its_named_scope_and_a_token_without_it_is_refused() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bot = make_bot(&a, "walker").await;
    let ws = a.ws.clone();
    // One token per named scope, one with all of them, one for the rest.
    // (A bot holds at most ten live tokens: one bot for each.)
    let mut only: std::collections::HashMap<&str, Client> = Default::default();
    for (i, s) in NAMED.iter().enumerate() {
        let b = make_bot(&a, &format!("walker{i}")).await;
        only.insert(s, bot_client(&srv, &a, &b, &[s]).await);
    }
    let everything = bot_client(&srv, &a, &bot, &NAMED).await;
    let mut checked = 0;
    let mut bad: Vec<String> = vec![];
    for (pattern, r, w) in TABLE {
        let Some(path) = concrete(pattern, &ws) else {
            continue;
        };
        // Another member's sign-ins also need `admin`; the
        // table cell is what reading one's own through this route needs.
        if *pattern == "w/members/{u}/sign-ins" {
            continue;
        }
        for (spec, read) in [(*r, true), (*w, false)] {
            let ctx = format!("{pattern} {}", if read { "GET" } else { "write" });
            let body = |r: &Resp| format!("{} {}", r.status, String::from_utf8_lossy(&r.body));
            match spec {
                "-" | "public" => continue,
                "admin" => {
                    let res = probe(&everything, &path, read).await;
                    if res.status != 403 || refused_scope(&res).as_deref() != Some("admin") {
                        bad.push(format!("{ctx}: admin route answered {}", body(&res)));
                    }
                }
                "free" if !read && own_state(&path) => continue,
                "free" => {
                    let res = probe(&only["dnd_read"], &path, read).await;
                    if refused_scope(&res).is_some() || res.status == 401 {
                        bad.push(format!("{ctx}: free route answered {}", body(&res)));
                    }
                }
                need => {
                    assert!(NAMED.contains(&need), "{ctx}: {need}");
                    let other = if need == "emoji_read" {
                        "dnd_read"
                    } else {
                        "emoji_read"
                    };
                    let res = probe(&only[other], &path, read).await;
                    let named = refused_scope(&res).as_deref() == Some(need)
                        && res.json()["error"]["message"]
                            .as_str()
                            .is_some_and(|m| m.contains(need));
                    if res.status != 403 || !named {
                        bad.push(format!("{ctx}: without {need}: {}", body(&res)));
                    }
                    // A write to the caller's own sessions or tokens may end the
                    // token the walk shares; the refusal above is what counts.
                    if !read && own_state(&path) {
                        checked += 1;
                        continue;
                    }
                    let res = probe(&only[need], &path, read).await;
                    if refused_scope(&res).is_some() || res.status == 401 {
                        bad.push(format!("{ctx}: with {need}: {}", body(&res)));
                    }
                }
            }
            checked += 1;
        }
    }
    assert!(
        bad.is_empty(),
        "{} of {checked} checks failed:\n{}",
        bad.len(),
        bad.join("\n")
    );
    assert!(checked > 300, "the table was walked: {checked}");
}

/// Every route of the real router is in the table, with a scope for each
/// method class it answers. A new route cannot ship unscoped.
#[tokio::test]
async fn every_route_of_the_router_is_in_the_table() {
    let srv = start().await;
    let router = parla_server::app(srv.state.clone());
    let dump = format!("{router:?}");
    // The router lists its paths: `"/v1/..."` strings between quotes.
    let mut paths = BTreeSet::new();
    for part in dump.split('"') {
        if part.starts_with('/')
            && part != "/"
            && !part.contains("axum_fallback")
            && !part.contains(' ')
        {
            paths.insert(part.to_owned());
        }
    }
    assert!(
        paths.len() > 150,
        "the router lists its paths: {}",
        paths.len()
    );
    let mut missing = vec![];
    for p in &paths {
        // The same path with every `{x}` filled in.
        let mut path = String::new();
        for seg in p.split('/').filter(|s| !s.is_empty()) {
            path.push('/');
            path.push_str(if seg.starts_with('{') { "x" } else { seg });
        }
        if path.is_empty() {
            path.push('/');
        }
        if scopes::row_for(&path).is_none() {
            missing.push(p.clone());
        }
    }
    assert!(
        missing.is_empty(),
        "routes missing from the scope table: {missing:#?}"
    );
    // And the table names no route that does not exist.
    for (pattern, _, _) in TABLE {
        // The relay socket exists only when `media.relay` is on.
        if *pattern == "v1/media/{call}" {
            continue;
        }
        let Some(path) = concrete(pattern, "w_x") else {
            continue;
        };
        let want: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        assert!(
            paths.iter().any(|p| {
                let got: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
                got.len() == want.len()
                    && got
                        .iter()
                        .zip(&want)
                        .all(|(g, w)| g.starts_with('{') || g == w || *w == "x")
            }),
            "the table names {pattern}, which the router does not serve"
        );
    }
}

#[test]
fn a_route_missing_from_the_table_needs_admin() {
    assert_eq!(
        scopes::need(&Method::GET, "/v1/workspaces/w_1/nothing-like-it"),
        Need::Admin
    );
    assert_eq!(
        scopes::need(
            &Method::GET,
            "/v1/workspaces/w_1/conversations/c_1/messages"
        ),
        Need::Scope("history_read")
    );
    assert_eq!(
        scopes::need(
            &Method::POST,
            "/api/v1/workspaces/w_1/conversations/c_1/messages"
        ),
        Need::Scope("chat_write"),
        "a path prefix does not matter"
    );
}

/// A new bot in `conv` with a token of `scopes` (a bot holds ten tokens at most).
async fn fresh(srv: &TestServer, a: &Client, conv: &str, n: &mut u32, scopes: &[&str]) -> Client {
    *n += 1;
    let bot = make_bot(a, &format!("fresh{n}")).await;
    in_conv(a, conv, &bot).await;
    bot_client(srv, a, &bot, scopes).await
}

async fn in_conv(a: &Client, conv: &str, bot: &str) {
    a.post_json(
        &a.wpath(&format!("/conversations/{conv}/members")),
        &json!({ "user_ids": [bot] }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn each_scope_opens_only_its_routes() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let bot = make_bot(&a, "narrow").await;
    in_conv(&a, &g.id, &bot).await;
    let mut n = 0;
    let m = a.post(&g.id, "hello").await;
    let msgs = format!("/conversations/{}/messages", g.id);

    let history = fresh(&srv, &a, &g.id, &mut n, &["history_read"]).await;
    history.wget(&msgs).await.expect(200);
    let r = history.wget("/conversations").await;
    r.expect(403);
    assert_eq!(refused_scope(&r).as_deref(), Some("channels_read"));
    let r = history.wpost(&msgs, &json!({ "text": "no" })).await;
    r.expect(403);
    assert_eq!(refused_scope(&r).as_deref(), Some("chat_write"));

    let channels = fresh(&srv, &a, &g.id, &mut n, &["channels_read"]).await;
    channels.wget("/conversations").await.expect(200);
    let r = channels.wget(&msgs).await;
    assert_eq!(refused_scope(&r).as_deref(), Some("history_read"));

    let chat = fresh(&srv, &a, &g.id, &mut n, &["chat_write"]).await;
    let posted = chat.post(&g.id, "from the bot").await;
    chat.delete_message(&g.id, posted.ts).await.expect(204);
    let r = chat.react(&g.id, m.ts, ":tada:").await;
    assert_eq!(refused_scope(&r).as_deref(), Some("reactions_write"));

    let react = fresh(&srv, &a, &g.id, &mut n, &["reactions_write"]).await;
    react.react(&g.id, m.ts, ":tada:").await.expect(204);
    let pins = fresh(&srv, &a, &g.id, &mut n, &["pins_read"]).await;
    pins.pins(&g.id, "").await.expect(200);
    let r = pins.pin(&g.id, m.ts).await;
    assert_eq!(refused_scope(&r).as_deref(), Some("pins_write"));
    let pw = fresh(&srv, &a, &g.id, &mut n, &["pins_write"]).await;
    pw.pin(&g.id, m.ts).await.expect(204);

    // Reads of the directory and of groups are their own scopes.
    let users = fresh(&srv, &a, &g.id, &mut n, &["users_read"]).await;
    users.wget("/members").await.expect(200);
    let r = users.wget("/user-groups").await;
    assert_eq!(refused_scope(&r).as_deref(), Some("usergroups_read"));
    let groups = fresh(&srv, &a, &g.id, &mut n, &["usergroups_read"]).await;
    groups.wget("/user-groups").await.expect(200);
    let r = groups
        .wpost("/user-groups", &json!({ "handle": "g", "name": "G" }))
        .await;
    assert_eq!(refused_scope(&r).as_deref(), Some("usergroups_write"));

    // Reminders, emoji and do not disturb.
    let rem = fresh(
        &srv,
        &a,
        &g.id,
        &mut n,
        &["history_read", "reminders_write"],
    )
    .await;
    rem.wget("/reminders").await.expect(200);
    let emoji = fresh(&srv, &a, &g.id, &mut n, &["emoji_read"]).await;
    emoji.wget("/emoji").await.expect(200);
    let r = emoji.wget("/reminders").await;
    assert_eq!(refused_scope(&r).as_deref(), Some("history_read"));
    let dnd = fresh(&srv, &a, &g.id, &mut n, &["dnd_read"]).await;
    dnd.wget(&format!("/dnd?users={bot}")).await.expect(200);
}

#[tokio::test]
async fn a_token_with_the_old_names_keeps_every_route_it_had() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let bot = make_bot(&a, "oldschool").await;
    in_conv(&a, &g.id, &bot).await;
    let m = a.post(&g.id, "hello").await;
    let c = bot_client(
        &srv,
        &a,
        &bot,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    c.wget("/conversations").await.expect(200);
    c.wget(&format!("/conversations/{}/messages", g.id))
        .await
        .expect(200);
    c.post(&g.id, "hi").await;
    c.react(&g.id, m.ts, ":tada:").await.expect(204);
    c.pin(&g.id, m.ts).await.expect(204);
    c.wget("/members").await.expect(200);
    c.wget("/user-groups").await.expect(200);
    c.wget("/emoji").await.expect(200);
    c.wget(&format!("/dnd?users={bot}")).await.expect(200);
    c.wget("/lists").await.expect(200);
    // Not what `read write` never gave: commands and subscriptions.
    let r = c.wget("/subscriptions").await;
    assert_eq!(refused_scope(&r).as_deref(), Some("subscriptions"));
}

#[tokio::test]
async fn emails_reach_a_token_only_with_the_email_scope() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let bot = make_bot(&a, "mailer").await;
    let path = format!("/members/{}/profile", b.user_id);
    // The people see it (the workspace does not hide addresses).
    let own = a.wget(&path).await.expect(200).json();
    assert!(own["email"].as_str().is_some(), "{own}");
    // `read` is every read scope but the email one.
    let read = bot_client(
        &srv,
        &a,
        &bot,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let p = read.wget(&path).await.expect(200).json();
    assert!(p.get("email").is_none(), "{p}");
    assert_eq!(p["handle"], own["handle"]);
    let users = bot_client(&srv, &a, &bot, &["users_read"]).await;
    assert!(
        users
            .wget(&path)
            .await
            .expect(200)
            .json()
            .get("email")
            .is_none()
    );
    let mail = bot_client(&srv, &a, &bot, &["users_read", "users_email_read"]).await;
    let p = mail.wget(&path).await.expect(200).json();
    assert_eq!(p["email"], own["email"]);
    // The scope alone does not read profiles.
    let only = bot_client(&srv, &a, &bot, &["users_email_read"]).await;
    let r = only.wget(&path).await;
    assert_eq!(refused_scope(&r).as_deref(), Some("users_read"));
    // A personal token of a person is a token too.
    let (pat, _) = common::adm::pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    assert!(
        pat.wget(&path)
            .await
            .expect(200)
            .json()
            .get("email")
            .is_none()
    );
}

#[tokio::test]
async fn a_subscription_needs_the_scope_that_covers_its_events() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bot = make_bot(&a, "listener").await;
    let c = bot_client(&srv, &a, &bot, &["subscriptions", "history_read"]).await;
    let sub = |events: Value| {
        let c = c.clone();
        async move {
            c.wpost(
                "/subscriptions",
                &json!({ "url": "https://example.org/hook", "events": events }),
            )
            .await
        }
    };
    let r = sub(json!(["pin_added"])).await;
    r.expect(403);
    assert_eq!(refused_scope(&r).as_deref(), Some("pins_read"));
    let r = sub(json!(["file_shared"])).await;
    assert_eq!(refused_scope(&r).as_deref(), Some("files_write"));
    let r = sub(json!(["user_group_changed"])).await;
    assert_eq!(refused_scope(&r).as_deref(), Some("usergroups_read"));
    // The events of its own scopes pass the check (the address is then refused
    // for being unreachable, which is a different answer).
    let r = sub(json!(["message_posted"])).await;
    assert_eq!(refused_scope(&r), None);
    let wide = bot_client(
        &srv,
        &a,
        &bot,
        &crate::common::sc::of(&[&["subscriptions"], crate::common::sc::READS]),
    )
    .await;
    let r = wide
        .wpost(
            "/subscriptions",
            &json!({ "url": "https://example.org/hook", "events": ["pin_added", "emoji_changed"] }),
        )
        .await;
    assert_eq!(refused_scope(&r), None);
}

#[tokio::test]
async fn a_narrowed_subscription_stops_hearing_what_it_lost() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let bot = make_bot(&a, "narrowing").await;
    in_conv(&a, &g.id, &bot).await;
    let c = bot_client(
        &srv,
        &a,
        &bot,
        &crate::common::sc::of(&[crate::common::sc::READS, &["subscriptions"]]),
    )
    .await;
    c.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/hook"), "events": ["pin_added", "message_posted"] }),
    )
    .await
    .expect(201);
    let first = a.post(&g.id, "one").await;
    a.pin(&g.id, first.ts).await.expect(204);
    let kinds = |hits: &[Hit]| -> BTreeSet<String> {
        hits.iter()
            .map(|h| h.json()["data"]["type"].as_str().unwrap_or("").to_owned())
            .collect()
    };
    let hits = rx.wait_deliveries(2).await;
    assert!(kinds(&hits).contains("pin_added") && kinds(&hits).contains("message_posted"));
    // Narrow: the pins go, the messages stay.
    a.patch_json(
        &a.wpath(&format!("/bots/{bot}")),
        &json!({ "scopes": ["history_read", "subscriptions"] }),
    )
    .await
    .expect(200);
    let second = a.post(&g.id, "two").await;
    a.pin(&g.id, second.ts).await.expect(204);
    let third = a.post(&g.id, "three").await;
    let _ = third;
    // Two more messages arrive; the pin of `second` was before the third post,
    // so had it been queued it would be among them.
    let hits = rx.wait_deliveries(4).await;
    let pins = hits
        .iter()
        .filter(|h| h.json()["data"]["type"] == "pin_added")
        .count();
    assert_eq!(pins, 1, "only the pin from before the narrowing");
}

#[tokio::test]
async fn narrowing_a_bot_removes_scopes_at_once_and_adding_is_refused() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let bot = make_bot(&a, "shrink").await;
    in_conv(&a, &g.id, &bot).await;
    let t1 = bot_client(&srv, &a, &bot, &["history_read", "chat_write", "pins_read"]).await;
    let t2 = bot_client(&srv, &a, &bot, &["chat_write"]).await;
    let t3 = bot_client(&srv, &a, &bot, &["pins_read"]).await;
    t1.post(&g.id, "before").await;
    let r = a
        .patch_json(
            &a.wpath(&format!("/bots/{bot}")),
            &json!({ "scopes": ["history_read", "pins_read"] }),
        )
        .await;
    r.expect(200);
    // Every token lost chat_write at once.
    let r = t1.post_resp(&g.id, &json!({ "text": "after" })).await;
    assert_eq!(refused_scope(&r).as_deref(), Some("chat_write"));
    t1.wget(&format!("/conversations/{}/messages", g.id))
        .await
        .expect(200);
    t1.pins(&g.id, "").await.expect(200);
    // A token left with nothing is revoked.
    t2.wget(&format!("/conversations/{}/messages", g.id))
        .await
        .expect(401);
    t3.pins(&g.id, "").await.expect(200);
    let list = a.wget(&format!("/bots/{bot}/tokens")).await.json();
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    // Adding a scope needs a new token or install approval.
    let r = a
        .patch_json(
            &a.wpath(&format!("/bots/{bot}")),
            &json!({ "scopes": ["history_read", "chat_write"] }),
        )
        .await;
    r.expect(400);
    a.patch_json(&a.wpath(&format!("/bots/{bot}")), &json!({ "scopes": [] }))
        .await
        .expect(400);
}

fn authorize(client: &str, scope: &str, f: &Flow) -> String {
    let q = serde_urlencoded::to_string([
        ("response_type", "code"),
        ("client_id", client),
        ("redirect_uri", CB),
        ("state", f.state.as_str()),
        ("code_challenge", f.pkce.challenge.as_str()),
        ("code_challenge_method", "S256"),
        ("scope", scope),
    ])
    .unwrap();
    format!("/oauth/authorize?{q}")
}

async fn consent(srv: &TestServer, path: &str, lang: Option<&str>) -> (Browser, Page) {
    let mut b = Browser::new(srv);
    if let Some(l) = lang {
        b.accept_language(l);
    }
    let p = b.get(path).await;
    assert_eq!(p.status, 200, "{}", p.body);
    let p = b
        .post(
            "/signin",
            &[
                ("csrf", &p.csrf()),
                ("identifier", "alice"),
                ("password", common::auth::GOOD_PASSWORD),
            ],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let p = b.follow(&p.location()).await;
    assert_eq!(p.status, 200, "{}", p.body);
    (b, p)
}

async fn install(srv: &TestServer, client: &Value, ask: &str) -> (Value, Client) {
    let f = flow();
    let id = client["id"].as_str().unwrap();
    let (mut b, page) = consent(srv, &authorize(id, ask, &f), None).await;
    let p = b
        .post(
            "/oauth/continue",
            &[("csrf", &page.csrf()), ("action", "allow")],
        )
        .await;
    assert_eq!(p.status, 303, "{}", p.body);
    let q = query_of(&p.location());
    let r = common::auth::form_post(
        srv,
        "/oauth/token",
        &[
            ("grant_type", "authorization_code"),
            ("client_id", id),
            ("client_secret", client["client_secret"].as_str().unwrap()),
            ("code", &q["code"]),
            ("code_verifier", f.pkce.verifier.as_str()),
            ("redirect_uri", CB),
        ],
    )
    .await;
    r.expect(200);
    let tok = r.json();
    let bot = Client::new(&srv.base, tok["access_token"].as_str().unwrap()).await;
    (tok, bot)
}

async fn register(a: &Client, scopes: &[&str]) -> Value {
    let r = a
        .wpost(
            "/integrations/clients",
            &json!({ "name": "Ticketer", "redirect_uris": [CB], "scopes": scopes }),
        )
        .await;
    r.expect(201);
    r.json()
}

#[tokio::test]
async fn an_installed_app_gets_the_expanded_scopes_it_asked_for_by_alias() {
    let srv = start().await;
    give_password(&srv, "alice", common::auth::GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let c = register(
        &a,
        &crate::common::sc::of(&[
            crate::common::sc::READS,
            crate::common::sc::WRITES,
            &["commands"],
        ]),
    )
    .await;
    // Asking `read` is asking for every read scope the client holds.
    let (tok, bot) = install(&srv, &c, crate::common::sc::READ_SCOPE).await;
    let granted: BTreeSet<String> = tok["scope"]
        .as_str()
        .unwrap()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    assert_eq!(granted, names(&READ_SET));
    bot.wget("/conversations").await.expect(200);
    let r = bot
        .wpost("/user-groups", &json!({ "handle": "g", "name": "G" }))
        .await;
    assert_eq!(refused_scope(&r).as_deref(), Some("usergroups_write"));
    // Nothing asked: all the client has.
    let (tok, _) = install(&srv, &c, "").await;
    assert!(tok["scope"].as_str().unwrap().contains("commands"));
    // A scope the client does not hold is refused at the consent step.
    let f = flow();
    let mut b = Browser::new(&srv);
    let p = b
        .get(&authorize(
            c["id"].as_str().unwrap(),
            "users_email_read",
            &f,
        ))
        .await;
    assert!(
        p.status == 302 || p.status == 303 || p.status == 400,
        "{}",
        p.body
    );
    assert!(
        !p.body.contains("<form"),
        "no consent for a scope the client lacks"
    );
}

#[tokio::test]
async fn narrowing_a_client_narrows_its_installations_and_never_adds() {
    let srv = start().await;
    give_password(&srv, "alice", common::auth::GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let c = register(
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    let (tok, bot) = install(&srv, &c, "").await;
    in_conv(&a, &g.id, tok["bot"].as_str().unwrap()).await;
    bot.post(&g.id, "installed").await;
    let id = c["id"].as_str().unwrap();
    let r = a
        .wpatch(
            &format!("/integrations/clients/{id}"),
            &json!({ "scopes": ["history_read", "channels_read"] }),
        )
        .await;
    r.expect(200);
    assert_eq!(
        set_of(&r.json()["scopes"]),
        names(&["history_read", "channels_read"])
    );
    let r = bot.post_resp(&g.id, &json!({ "text": "again" })).await;
    assert_eq!(refused_scope(&r).as_deref(), Some("chat_write"));
    bot.wget("/conversations").await.expect(200);
    let list = a.wget("/integrations").await.json();
    assert_eq!(
        set_of(&list["items"][0]["scopes"]),
        names(&["history_read", "channels_read"])
    );
    // Adding is not done here.
    a.wpatch(
        &format!("/integrations/clients/{id}"),
        &json!({ "scopes": ["history_read", "chat_write"] }),
    )
    .await
    .expect(400);
    a.wpatch(
        &format!("/integrations/clients/{id}"),
        &json!({ "scopes": [] }),
    )
    .await
    .expect(400);
}

#[tokio::test]
async fn the_consent_page_and_the_app_list_describe_each_scope_in_three_languages() {
    let srv = start().await;
    give_password(&srv, "alice", common::auth::GOOD_PASSWORD);
    let a = srv.client("alice").await;
    let c = register(&a, &["history_read", "chat_write", "pins_write"]).await;
    let id = c["id"].as_str().unwrap();
    let f = flow();
    let (_, en) = consent(&srv, &authorize(id, "", &f), None).await;
    assert!(en.body.contains("history_read"), "{}", en.body);
    assert!(en.body.contains("Read messages and threads"), "{}", en.body);
    assert!(en.body.contains("Pin and unpin messages"));
    let (_, es) = consent(&srv, &authorize(id, "", &f), Some("es")).await;
    assert!(es.body.contains("Leer mensajes e hilos"), "{}", es.body);
    let (_, ca) = consent(&srv, &authorize(id, "", &f), Some("ca")).await;
    assert!(ca.body.contains("Llegir missatges i fils"), "{}", ca.body);
    // The admin list carries the same lines.
    let list = a.wget("/integrations/clients").await.json();
    let d = &list["items"][0]["scope_descriptions"];
    for s in ["history_read", "chat_write", "pins_write"] {
        for l in ["en", "es", "ca"] {
            assert!(!d[s][l].as_str().unwrap().is_empty(), "{s} {l}");
        }
    }
    assert!(
        d["history_read"]["es"]
            .as_str()
            .unwrap()
            .starts_with("Leer")
    );
}

#[test]
fn every_named_scope_has_a_line_in_each_language_and_they_differ() {
    use parla_server::lang::{Lang, text};
    let mut seen = BTreeSet::new();
    for s in NAMED {
        let key = format!("scope.{s}");
        let (en, es, ca) = (
            text(Lang::En, &key),
            text(Lang::Es, &key),
            text(Lang::Ca, &key),
        );
        assert_ne!(en, key, "{s} has an English line");
        assert!(!es.is_empty() && !ca.is_empty());
        assert_ne!(en, es, "{s}");
        assert_ne!(en, ca, "{s}");
        assert!(seen.insert(en.to_owned()), "{s}: lines are unique");
        assert!(!en.contains('\u{2014}'), "{s}");
    }
}

#[test]
fn app_user_tokens_keep_their_own_scopes() {
    use parla_server::auth::user_token::needed;
    assert_eq!(needed(&Method::PUT, "/v1/me/status"), Some("status_write"));
    assert_eq!(
        needed(&Method::GET, "/v1/workspaces/w_1/conversations"),
        Some("conversations_read")
    );
    assert_eq!(
        needed(
            &Method::POST,
            "/v1/workspaces/w_1/conversations/c_1/messages"
        ),
        Some("post_as_user")
    );
    assert_eq!(needed(&Method::GET, "/v1/workspaces/w_1/members"), None);
}

#[tokio::test]
async fn integrations_and_invite_decisions_need_the_admin_scope() {
    use common::adm::pat_client;
    let srv = start().await;
    let a = srv.client("alice").await;
    a.patch_json("/v1/admin/org", &json!({ "allow_admin_tokens": true }))
        .await
        .expect(200);
    let (w, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    let (adm, _) = pat_client(&srv, &a, &["admin"]).await;
    for path in [
        "/invite-requests/ir_x/approve",
        "/invite-requests/ir_x/deny",
    ] {
        assert_eq!(w.wpost(path, &json!({})).await.status, 403, "{path}");
        assert_ne!(adm.wpost(path, &json!({})).await.status, 403, "{path}");
    }
    assert_eq!(w.wget("/integrations").await.status, 403);
    assert_eq!(w.wget("/integrations/clients").await.status, 403);
    assert_ne!(adm.wget("/integrations").await.status, 403);
    // Listing one's own requests stays a read.
    assert_ne!(w.wget("/invite-requests").await.status, 403);
}

#[tokio::test]
async fn analytics_need_the_admin_scope_and_never_list_private_conversations() {
    if common::pg::sqlite_only(
        "it reads the SQLite file or runs the command line on the data directory",
    ) {
        return;
    }
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let secret = b.create_channel("quiet-room", "private", &[]).await;
    b.post(&secret.id, "hello").await;
    let dm = b.dm_with(&a).await;
    b.post(&dm, "hi alice").await;
    let day = parla_server::store::sql(&*srv.storage()).analytics_today();
    let q = format!("/admin/analytics?from={day}&to={day}&granularity=day");
    let r = a.wget(&q).await.expect(200).json();
    let raw = r["top_conversations"].to_string();
    assert!(!raw.contains(&secret.id) && !raw.contains(&dm), "{raw}");
    let kinds: Vec<_> = r["top_conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap_or(""))
        .collect();
    assert!(
        kinds.contains(&"private") && kinds.contains(&"direct"),
        "{raw}"
    );
    // Turning member-level analytics off deletes the per-member rows.
    assert_ne!(sql_one(&srv, "SELECT COUNT(*) FROM analytics_members"), "0");
    a.patch_settings(&json!({ "member_analytics": false }))
        .await
        .expect(200);
    assert_eq!(sql_one(&srv, "SELECT COUNT(*) FROM analytics_members"), "0");

    // A session without the admin scope is refused, whatever its role.
    give_password(&srv, "alice", GOOD_PASSWORD);
    let mut req = auth_req();
    req.scope = "chat".into();
    let code = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    let s = Signed::from(&exchange(&srv, &code["code"], &req.pkce.verifier, &req.redirect).await);
    let narrow = s.client(&srv).await;
    assert_eq!(narrow.wget(&q).await.status, 403);
}

#[tokio::test]
async fn role_only_admin_overrides_need_the_admin_token_scope() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    give_password(&srv, "alice", GOOD_PASSWORD);
    let mut req = auth_req();
    req.scope = "chat".into();
    let code = browser_to_redirect(&srv, "alice", GOOD_PASSWORD, None, &req).await;
    let s = Signed::from(&exchange(&srv, &code["code"], &req.pkce.verifier, &req.redirect).await);
    let narrow = s.client(&srv).await;
    let l = b
        .wpost(
            "/lists",
            &json!({"title": "Mine", "columns": [{"name": "A", "type": "text"}]}),
        )
        .await;
    l.expect(201);
    let id = l.json()["id"].as_str().unwrap().to_owned();
    let r = narrow.wdelete(&format!("/lists/{id}")).await;
    assert!(matches!(r.status, 403 | 404), "list: {}", r.status);
    b.wget(&format!("/lists/{id}")).await.expect(200);
    let spec = json!({"title": "T", "blocks": []});
    let r = narrow
        .wpost(
            "/templates",
            &json!({"kind": "document", "name": "tpl", "spec": spec}),
        )
        .await;
    assert_eq!(
        r.status,
        403,
        "template: {}",
        String::from_utf8_lossy(&r.body)
    );
    // With the admin scope the override works.
    a.wpost(
        "/templates",
        &json!({"kind": "document", "name": "tpl", "spec": spec}),
    )
    .await
    .expect(201);
    a.wdelete(&format!("/lists/{id}")).await.expect(204);
}

/// A session of `handle` whose token lacks the `admin` scope.
async fn narrow(srv: &TestServer, handle: &str) -> Client {
    give_password(srv, handle, GOOD_PASSWORD);
    let mut req = auth_req();
    req.scope = "chat".into();
    let code = browser_to_redirect(srv, handle, GOOD_PASSWORD, None, &req).await;
    let s = Signed::from(&exchange(srv, &code["code"], &req.pkce.verifier, &req.redirect).await);
    s.client(srv).await
}

#[tokio::test]
async fn closing_someone_elses_poll_needs_the_admin_token_scope() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let narrow = narrow(&srv, "alice").await;
    let g = a.conversation("general").await;
    let r = b
        .wpost(
            &format!("/conversations/{}/polls", g.id),
            &json!({"question": "Lunch?", "options": ["pizza", "soup"]}),
        )
        .await;
    r.expect(201);
    let ts = r.json()["ts"].as_u64().unwrap();
    let close = format!("/conversations/{}/polls/{ts}/close", g.id);
    narrow.wpost(&close, &json!({})).await.expect(403);
    a.wpost(&close, &json!({})).await.expect(200);
}

#[tokio::test]
async fn list_shares_of_someone_elses_list_need_the_admin_token_scope() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let narrow = narrow(&srv, "alice").await;
    let l = b
        .wpost(
            "/lists",
            &json!({"title": "Mine", "columns": [{"name": "A", "type": "text"}]}),
        )
        .await;
    l.expect(201);
    let id = l.json()["id"].as_str().unwrap().to_owned();
    // Alice can read the list, so only her token scope is in question.
    b.wpost(
        &format!("/lists/{id}/shares"),
        &json!({"user": a.user_id, "permission": "read"}),
    )
    .await
    .expect(201);
    let shares = format!("/lists/{id}/shares");
    narrow.wget(&shares).await.expect(403);
    narrow
        .wpost(&shares, &json!({"user": c.user_id, "permission": "read"}))
        .await
        .expect(403);
    let r = a
        .wpost(&shares, &json!({"user": c.user_id, "permission": "read"}))
        .await;
    r.expect(201);
    let sid = r.json()["id"].as_str().unwrap().to_owned();
    assert_eq!(
        a.wget(&shares).await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    narrow.wdelete(&format!("{shares}/{sid}")).await.expect(403);
    a.wdelete(&format!("{shares}/{sid}")).await.expect(204);
}

fn refused(r: &Resp) -> Option<String> {
    (r.status == 403)
        .then(|| {
            r.json()["error"]["detail"]["scope"]
                .as_str()
                .map(str::to_owned)
        })
        .flatten()
}

#[tokio::test]
async fn an_export_needs_the_reads_it_carries() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    // The profile scope alone exports nothing.
    let (p, _) = pat_client(&srv, &a, &["profile_write"]).await;
    let r = p.post_json("/v1/me/export", &json!({})).await;
    assert_eq!(refused(&r).as_deref(), Some("history_read"));
    let (ph, _) = pat_client(&srv, &a, &["profile_write", "history_read"]).await;
    let r = ph.post_json("/v1/me/export", &json!({})).await;
    assert_eq!(refused(&r).as_deref(), Some("files_read"));
    // Without files the history is enough.
    ph.post_json("/v1/me/export", &json!({ "no_files": true }))
        .await
        .expect(202);
    // Both reads and the profile scope do it.
    let (pb, _) = pat_client(&srv, &b, &["profile_write", "history_read", "files_read"]).await;
    pb.post_json("/v1/me/export", &json!({})).await.expect(202);
    // The old `write` alias holds all of them: it still exports.
    let (pc, _) = pat_client(
        &srv,
        &c,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    pc.post_json("/v1/me/export", &json!({})).await.expect(202);
    // Nor can the narrow token ask for the download link of an export.
    let id = a.get("/v1/me/exports").await.expect(200).json()["exports"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let r = p
        .post_json(&format!("/v1/me/exports/{id}/link"), &json!({}))
        .await;
    assert_eq!(refused(&r).as_deref(), Some("history_read"));
}

#[tokio::test]
async fn activity_and_saved_items_need_history_read() {
    let srv = start().await;
    let a = srv.client("alice").await;
    for rest in ["/activity", "/saved"] {
        let (e, _) = pat_client(&srv, &a, &["emoji_read"]).await;
        let r = e.wget(rest).await;
        assert_eq!(refused(&r).as_deref(), Some("history_read"), "{rest}");
        let (h, _) = pat_client(&srv, &a, &["history_read"]).await;
        h.wget(rest).await.expect(200);
        // The old alias holds it.
        let (o, _) = pat_client(
            &srv,
            &a,
            &crate::common::sc::of(&[crate::common::sc::READS]),
        )
        .await;
        o.wget(rest).await.expect(200);
    }
    // Own drafts stay free.
    let (e, _) = pat_client(&srv, &a, &["emoji_read"]).await;
    e.wget("/drafts").await.expect(200);
}

#[tokio::test]
async fn a_token_mints_only_the_scopes_it_holds() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (p, _) = pat_client(&srv, &a, &["chat_write"]).await;
    let r = p
        .wpost("/bots", &json!({ "handle": "minted", "display_name": "m" }))
        .await;
    r.expect(201);
    let bot = r.json()["id"].as_str().unwrap().to_owned();
    let mint = |scopes: Value| {
        let p = p.clone();
        let path = format!("/bots/{bot}/tokens");
        async move {
            p.wpost(&path, &json!({ "name": "t", "scopes": scopes }))
                .await
        }
    };
    let r = mint(json!(["users_email_read"])).await;
    assert_eq!(refused(&r).as_deref(), Some("users_email_read"));
    // The default (`read write`) is more than this token holds.
    let r = p
        .wpost(&format!("/bots/{bot}/tokens"), &json!({ "name": "t" }))
        .await;
    assert_eq!(r.status, 403, "{}", String::from_utf8_lossy(&r.body));
    mint(json!(["chat_write"])).await.expect(201);
    // A person's session mints anything, and so does an admin token.
    a.wpost(
        &format!("/bots/{bot}/tokens"),
        &json!({ "name": "t", "scopes": ["users_email_read"] }),
    )
    .await
    .expect(201);
    a.patch_json("/v1/admin/org", &json!({ "allow_admin_tokens": true }))
        .await
        .expect(200);
    let (adm, _) = pat_client(&srv, &a, &["admin"]).await;
    adm.wpost(
        &format!("/bots/{bot}/tokens"),
        &json!({ "name": "t", "scopes": ["users_email_read"] }),
    )
    .await
    .expect(201);
    // An old alias still mints what it holds (read and write).
    let (w, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    w.wpost(&format!("/bots/{bot}/tokens"), &json!({ "name": "t" }))
        .await
        .expect(201);
}

#[tokio::test]
async fn narrowing_closes_the_open_socket_of_a_token_that_lives() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let bot = make_bot(&a, "shrinker").await;
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", g.id)),
        &json!({ "user_ids": [bot] }),
    )
    .await
    .expect(200);
    let t = bot_client(&srv, &a, &bot, &["history_read", "chat_write"]).await;
    let mut e = t.live().await;
    a.wpatch(
        &format!("/bots/{bot}"),
        &json!({ "scopes": ["chat_write"] }),
    )
    .await
    .expect(200);
    assert_eq!(
        e.close_code().await,
        Some(parla_protocol::CLOSE_GOING_AWAY),
        "the socket was opened under a scope the token no longer has"
    );
    assert!(
        t.try_events(None, None).await.is_err(),
        "it cannot open again"
    );
}

#[tokio::test]
async fn a_token_socket_hears_only_the_events_of_its_scopes() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (h, _) = pat_client(&srv, &a, &["history_read"]).await;
    let (hr, _) = pat_client(&srv, &a, &["history_read", "reactions_read"]).await;
    let (mut eh, mut ehr) = (h.live().await, hr.live().await);
    let m = a.post(&g.id, "hello").await;
    a.react(&g.id, m.ts, "👍").await.expect(204);
    let seen_h = types(&eh.settle().await);
    let seen_hr = types(&ehr.settle().await);
    assert!(seen_h.contains(&"message_posted".to_owned()), "{seen_h:?}");
    assert!(
        !seen_h.contains(&"reaction_changed".to_owned()),
        "history_read does not hear reactions: {seen_h:?}"
    );
    assert!(
        seen_hr.contains(&"reaction_changed".to_owned()),
        "{seen_hr:?}"
    );
}

#[tokio::test]
async fn replay_to_a_token_socket_is_filtered_too() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (h, _) = pat_client(&srv, &a, &["history_read"]).await;
    let (head, epoch) = h.events(None, None).await.hello().await;
    let m = a.post(&g.id, "hello").await;
    a.react(&g.id, m.ts, "👍").await.expect(204);
    let mut e = h.events(Some(head), Some(&epoch)).await;
    e.hello().await;
    let seen = types(&e.settle().await);
    assert!(seen.contains(&"message_posted".to_owned()), "{seen:?}");
    assert!(!seen.contains(&"reaction_changed".to_owned()), "{seen:?}");
}

#[tokio::test]
async fn invite_requests_show_emails_only_with_the_email_scope() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.patch_settings(&json!({"permissions": {"invite_workspace": "admins"}}))
        .await
        .expect(200);
    b.wpost("/invite-requests", &json!({"email": "friend@example.org"}))
        .await
        .expect(201);
    let email = |v: &Value| v["items"][0]["email"].clone();
    assert_eq!(
        email(&a.wget("/invite-requests").await.expect(200).json()),
        json!("friend@example.org")
    );
    let (e, _) = pat_client(&srv, &a, &["emoji_read"]).await;
    let v = e.wget("/invite-requests").await.expect(200).json();
    assert_eq!(v["items"].as_array().unwrap().len(), 1, "still listed");
    assert!(email(&v).is_null(), "{v}");
    let (m, _) = pat_client(&srv, &a, &["emoji_read", "users_email_read"]).await;
    assert_eq!(
        email(&m.wget("/invite-requests").await.expect(200).json()),
        json!("friend@example.org")
    );
}

#[tokio::test]
async fn another_members_sign_ins_need_the_admin_scope() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (p, _) = pat_client(&srv, &a, &["users_read"]).await;
    let r = p.wget(&format!("/members/{}/sign-ins", b.user_id)).await;
    assert_eq!(refused(&r).as_deref(), Some("admin"));
    p.wget(&format!("/members/{}/sign-ins", a.user_id))
        .await
        .expect(200);
    a.patch_json("/v1/admin/org", &json!({ "allow_admin_tokens": true }))
        .await
        .expect(200);
    let (adm, _) = pat_client(&srv, &a, &["admin"]).await;
    adm.wget(&format!("/members/{}/sign-ins", b.user_id))
        .await
        .expect(200);
    a.wget(&format!("/members/{}/sign-ins", b.user_id))
        .await
        .expect(200);
}
