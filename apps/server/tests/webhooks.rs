//! Incoming webhooks (protocol 5.5): posting, threads, metadata for apps and
//! the posting rule of their creator.

use crate::common;

use common::adm::*;
use common::apps::{hook_path, raw_message};
use common::auth::{clock, start, start_clocked, start_with};
use common::auto::{Answer, Receiver, allow_receiver, full_bot, start_receiver};
use common::blocks::meta;
use common::convs_people::of;
use common::http::{Client, Resp, broadcast_inline, rich};
use common::waits::sleep_ms;
use parla_protocol::{ErrorCode, Event, Message, MessageKind};
use parla_server::ratelimit::Tier;
use serde_json::{Value, json};

async fn hook(c: &Client, conv: &str, name: &str) -> (String, String, Value) {
    let r = c
        .post_json(
            &c.wpath("/webhooks"),
            &json!({ "conversation": conv, "name": name }),
        )
        .await;
    r.expect(201);
    let body = r.json();
    let url = body["url"].as_str().unwrap().to_owned();
    (body["id"].as_str().unwrap().to_owned(), url, body)
}

async fn post_to(c: &Client, url: &str, body: &Value) -> Resp {
    let path = url.strip_prefix(&c.base).unwrap().to_owned();
    // No bearer token: the URL is the credential.
    c.without_token().post_json(&path, body).await
}

#[tokio::test]
async fn a_post_is_authored_by_the_webhook_and_needs_no_token() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (id, url, created) = hook(&a, &g.id, "Deploys").await;
    assert!(url.starts_with(&format!("{}/v1/hooks/{id}/", srv.base)));
    assert_eq!(created["conversation"], json!(g.id));
    assert_eq!(created["name"], "Deploys");

    let mut ev = b.live().await;
    let r = post_to(&a, &url, &json!({ "text": "build 12 passed" })).await;
    r.expect(201);
    let ts = r.json()["ts"].as_u64().unwrap();

    let m: Message = b.message(&g.id, ts).await;
    assert_eq!(m.kind, MessageKind::Webhook);
    assert_eq!(m.author, None, "never a user as author");
    assert_eq!(m.text, "build 12 passed");
    let w = m.webhook.expect("webhook author");
    assert_eq!((w.id.as_str(), w.name.as_str()), (id.as_str(), "Deploys"));
    let evs = ev.settle().await;
    let posted = of(&evs, "message_posted");
    assert_eq!(posted.len(), 1);
    let Event::MessagePosted { message } = posted[0] else {
        unreachable!()
    };
    assert_eq!(message.kind, MessageKind::Webhook);
    // It is unread for people who were not caught up.
    let counts = b.counts().await;
    assert!(counts.iter().any(|c| c.conversation == g.id && c.unread));
    // The list never shows the URL.
    let list = a.get(&a.wpath("/webhooks")).await;
    list.expect(200);
    assert!(!String::from_utf8_lossy(&list.body).contains("/v1/hooks/"));
    assert_eq!(list.json()["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn the_secret_may_travel_in_a_header() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (id, url, _) = hook(&a, &g.id, "Hdr").await;
    let secret = url.rsplit('/').next().unwrap().to_owned();
    let path = format!("/v1/hooks/{id}");
    let c = a.without_token();
    let send = |h: &str, v: String| {
        let c = c.clone();
        let path = path.clone();
        let h = h.to_owned();
        async move {
            let r = c
                .http
                .post(c.url(&path))
                .header(h, v)
                .json(&json!({ "text": "via header" }))
                .send()
                .await
                .unwrap();
            r.status().as_u16()
        }
    };
    assert_eq!(send("authorization", format!("Bearer {secret}")).await, 201);
    assert_eq!(send("x-parla-webhook-secret", secret.clone()).await, 201);
    assert_eq!(send("authorization", "Bearer wrong".into()).await, 404);
    c.post_json(&path, &json!({ "text": "no secret" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn wrong_revoked_and_rotated_secrets_are_not_found() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (id, url, _) = hook(&a, &g.id, "Rot").await;
    let bad = format!("{}x", url);
    post_to(&a, &bad, &json!({ "text": "x" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    post_to(
        &a,
        &format!("{}/v1/hooks/wh_missing/abc", srv.base),
        &json!({ "text": "x" }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);

    let r = a
        .post_json(&a.wpath(&format!("/webhooks/{id}/rotate")), &json!({}))
        .await;
    r.expect(200);
    let new_url = r.json()["url"].as_str().unwrap().to_owned();
    assert_ne!(new_url, url);
    post_to(&a, &url, &json!({ "text": "old" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let ok = post_to(&a, &new_url, &json!({ "text": "new" })).await;
    ok.expect(201);
    let ts = ok.json()["ts"].as_u64().unwrap();

    a.delete(&a.wpath(&format!("/webhooks/{id}")))
        .await
        .expect(204);
    post_to(&a, &new_url, &json!({ "text": "gone" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    assert!(
        a.get(&a.wpath("/webhooks")).await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // The old message keeps its author name.
    let m = a.message(&g.id, ts).await;
    assert_eq!(m.webhook.unwrap().name, "Rot");
    a.delete(&a.wpath(&format!("/webhooks/{id}")))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn body_size_is_capped() {
    let srv = start_with(|c| c.webhook_body_bytes = 1024).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, url, _) = hook(&a, &g.id, "Big").await;
    post_to(&a, &url, &json!({ "text": "x".repeat(2000) }))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    post_to(&a, &url, &json!({ "text": "fine" }))
        .await
        .expect(201);
    post_to(&a, &url, &json!({}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn each_webhook_has_its_own_rate_limit() {
    let c = clock();
    let srv = start_clocked(c.clone(), |cfg| {
        cfg.rate_limits.webhook = Tier::new(2, 1.0);
    })
    .await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, one, _) = hook(&a, &g.id, "One").await;
    let (_, two, _) = hook(&a, &g.id, "Two").await;
    for _ in 0..2 {
        post_to(&a, &one, &json!({ "text": "x" })).await.expect(201);
    }
    let r = post_to(&a, &one, &json!({ "text": "x" })).await;
    let e = r.expect_error(429, ErrorCode::RateLimited);
    assert_eq!(e.error.detail["class"], "webhook");
    assert_eq!(r.headers.get("retry-after").unwrap(), "1");
    post_to(&a, &two, &json!({ "text": "x" })).await.expect(201);
    srv.advance(&c, 1);
    post_to(&a, &one, &json!({ "text": "x" })).await.expect(201);
}

#[tokio::test]
async fn an_archived_conversation_answers_409() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let ch = a.create_channel("ops", "channel", &[]).await;
    let (_, url, _) = hook(&a, &ch.id, "Ops").await;
    post_to(&a, &url, &json!({ "text": "x" })).await.expect(201);
    a.patch_conv(&ch.id, &json!({ "is_archived": true }))
        .await
        .expect(200);
    post_to(&a, &url, &json!({ "text": "x" }))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // Creating one for an archived conversation is refused too.
    a.post_json(
        &a.wpath("/webhooks"),
        &json!({ "conversation": ch.id, "name": "again" }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
}

#[tokio::test]
async fn members_create_webhooks_only_when_the_workspace_allows() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let e = b
        .post_json(
            &b.wpath("/webhooks"),
            &json!({ "conversation": g.id, "name": "Mine" }),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "create_webhooks");
    a.set_perm("create_webhooks", "members").await;
    assert!(b.bootstrap().await.policies.can("create_webhooks"));
    let (id, _, _) = hook(&b, &g.id, "Mine").await;
    // A member may not allow @channel mentions.
    b.post_json(
        &b.wpath("/webhooks"),
        &json!({ "conversation": g.id, "name": "Loud", "can_broadcast": true }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    // Each sees their own; an admin sees all.
    let (aid, _, _) = hook(&a, &g.id, "Admins").await;
    let mine = b.get(&b.wpath("/webhooks")).await.json();
    assert_eq!(mine["items"].as_array().unwrap().len(), 1);
    assert_eq!(mine["items"][0]["id"], json!(id));
    assert_eq!(
        a.get(&a.wpath("/webhooks")).await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    // Not another member's webhook, but an admin may remove theirs.
    b.delete(&b.wpath(&format!("/webhooks/{aid}")))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.delete(&a.wpath(&format!("/webhooks/{id}")))
        .await
        .expect(204);
}

#[tokio::test]
async fn a_private_conversation_is_not_visible_to_a_non_member() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    a.set_perm("create_webhooks", "members").await;
    let leads = a.conversation("leads").await;
    b.post_json(
        &b.wpath("/webhooks"),
        &json!({ "conversation": leads.id, "name": "ok" }),
    )
    .await
    .expect(201);
    c.post_json(
        &c.wpath("/webhooks"),
        &json!({ "conversation": leads.id, "name": "no" }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    // Direct conversations take none.
    let dm = a.direct(&[&uid(&srv, "bob")]).await.json();
    a.post_json(
        &a.wpath("/webhooks"),
        &json!({ "conversation": dm["id"], "name": "dm" }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn broadcast_mentions_are_dropped_unless_the_webhook_may_use_them() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (_, plain, _) = hook(&a, &g.id, "Plain").await;
    let loud = a
        .post_json(
            &a.wpath("/webhooks"),
            &json!({ "conversation": g.id, "name": "Loud", "can_broadcast": true }),
        )
        .await;
    loud.expect(201);
    let loud_url = loud.json()["url"].as_str().unwrap().to_owned();

    let body = rich(json!([broadcast_inline("channel")]));
    let r = post_to(&a, &plain, &body).await;
    r.expect(201);
    let m = b.message(&g.id, r.json()["ts"].as_u64().unwrap()).await;
    assert!(
        !serde_json::to_string(&m.content)
            .unwrap()
            .contains("broadcast"),
        "the broadcast inline became text"
    );
    let before = b
        .counts()
        .await
        .iter()
        .find(|c| c.conversation == g.id)
        .unwrap()
        .mentions;
    assert_eq!(before, 0);
    post_to(&a, &loud_url, &body).await.expect(201);
    let after = b
        .counts()
        .await
        .iter()
        .find(|c| c.conversation == g.id)
        .unwrap()
        .mentions;
    assert_eq!(after, 1);
}

#[tokio::test]
async fn avatar_must_be_an_uploaded_file_of_the_creator() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    a.post_json(
        &a.wpath("/webhooks"),
        &json!({ "conversation": g.id, "name": "x", "avatar_file": "f_nope" }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let png = common::files_search::png(8, 8);
    let t: parla_protocol::UploadTicket = a
        .create_file_resp("hook.png", "image/png", png.len(), None)
        .await
        .expect(201)
        .typed();
    a.put_bytes(&t, png).await.expect(204);
    a.complete_resp(&t.file.id).await.expect(200);
    let r = a
        .post_json(
            &a.wpath("/webhooks"),
            &json!({ "conversation": g.id, "name": "pic", "avatar_file": t.file.id }),
        )
        .await;
    r.expect(201);
    assert!(
        r.json()["avatar_url"]
            .as_str()
            .unwrap()
            .contains("/content")
    );
    let url = r.json()["url"].as_str().unwrap().to_owned();
    let ok = post_to(&a, &url, &json!({ "text": "hi" })).await;
    let m = a.message(&g.id, ok.json()["ts"].as_u64().unwrap()).await;
    assert!(m.webhook.unwrap().icon_url.is_some());
}

async fn hook_url(c: &Client, conv: &str, name: &str) -> String {
    let r = c
        .post_json(
            &c.wpath("/webhooks"),
            &json!({ "conversation": conv, "name": name }),
        )
        .await;
    r.expect(201);
    r.json()["url"].as_str().unwrap().to_owned()
}

async fn deliveries_of(rx: &Receiver, ty: &str) -> Vec<Value> {
    rx.deliveries()
        .iter()
        .map(|h| h.json())
        .filter(|j| j["type"] == ty)
        .map(|j| j["data"].clone())
        .collect()
}

#[tokio::test]
async fn a_webhook_post_may_carry_metadata_for_apps_only() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "reader", Some(&g.id)).await;
    bot.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/in"), "include_bots": true,
                 "events": ["message_metadata_posted"] }),
    )
    .await
    .expect(201);
    let url = hook_url(&a, &g.id, "Deploys").await;

    let r = post_to(&a, &url, &json!({ "text": "built", "metadata": meta() })).await;
    r.expect(201);
    let ts = r.json()["ts"].as_u64().unwrap();

    // An app reads the metadata back from the message and from history.
    let one = bot
        .wget(&format!("/conversations/{}/messages/{ts}", g.id))
        .await
        .json();
    assert_eq!(one["metadata"], meta(), "{one}");
    let page = bot
        .wget(&format!("/conversations/{}/messages?limit=5", g.id))
        .await
        .json();
    assert_eq!(page["messages"][0]["metadata"], meta(), "{page}");
    // A person never gets it.
    let person = a
        .wget(&format!("/conversations/{}/messages/{ts}", g.id))
        .await
        .json();
    assert!(person.get("metadata").is_none(), "{person}");

    // The subscription event carries the event type and the payload.
    let mut derived = vec![];
    for _ in 0..100 {
        derived = deliveries_of(&rx, "message_metadata_posted").await;
        if !derived.is_empty() {
            break;
        }
        sleep_ms(25).await;
    }
    assert_eq!(derived.len(), 1, "{derived:?}");
    assert_eq!(derived[0]["event_type"], "deploy.finished");
    assert_eq!(derived[0]["payload"]["build"], 42);
    assert_eq!(derived[0]["conversation"], g.id.as_str());

    // Oversized metadata is a bad request, like an app's.
    let big = json!({ "event_type": "x", "payload": { "k": "v".repeat(8192) } });
    let r = post_to(&a, &url, &json!({ "text": "m", "metadata": big })).await;
    r.expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn a_webhook_may_post_into_a_thread() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    let path = hook_path(&a, &g.id).await;
    let hook = a.without_token();
    let r = hook
        .post_json(
            &path,
            &json!({ "text": "in thread", "thread_root": root.ts }),
        )
        .await;
    r.expect(201);
    let ts = r.json()["ts"].as_u64().unwrap();
    let m = raw_message(&a, &g.id, ts).await;
    assert_eq!(m["thread_root"], root.ts);
    assert_eq!(m["kind"], "webhook");
    assert_eq!(a.message(&g.id, root.ts).await.reply_count, 1);
    assert_eq!(a.thread(&g.id, root.ts).await.messages.len(), 2);
    // Posting into a reply lands in the same thread.
    let r2 = hook
        .post_json(&path, &json!({ "text": "again", "thread_root": ts }))
        .await;
    r2.expect(201);
    let m2 = raw_message(&a, &g.id, r2.json()["ts"].as_u64().unwrap()).await;
    assert_eq!(m2["thread_root"], root.ts);
    // A root that does not exist is refused and nothing is stored.
    hook.post_json(&path, &json!({ "text": "x", "thread_root": 12345 }))
        .await
        .expect(404);
    assert_eq!(a.message(&g.id, root.ts).await.reply_count, 2);
}

#[tokio::test]
async fn a_webhook_obeys_the_posting_rule_as_its_creator() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_webhooks", "members").await;
    let ch = a.create_channel("hooks", "channel", &[&b.user_id]).await;
    let make = |c: Client| {
        let id = ch.id.clone();
        async move {
            let r = c
                .post_json(
                    &c.wpath("/webhooks"),
                    &json!({ "conversation": id, "name": "hook" }),
                )
                .await
                .expect(201)
                .json();
            r["url"]
                .as_str()
                .unwrap()
                .strip_prefix(&c.base)
                .unwrap()
                .to_owned()
        }
    };
    let (by_a, by_b) = (make(a.clone()).await, make(b.clone()).await);
    let go = |p: String| {
        let c = a.without_token();
        async move { c.post_json(&p, &json!({ "text": "x" })).await }
    };
    for rule in [
        json!({ "posting": "managers" }),
        json!({ "posting": "admins" }),
    ] {
        a.patch_conv(&ch.id, &rule).await.expect(200);
        go(by_b.clone())
            .await
            .expect_error(403, ErrorCode::Forbidden);
        go(by_a.clone()).await.expect(201);
    }
    a.patch_conv(&ch.id, &json!({ "posting": "everyone" }))
        .await
        .expect(200);
    go(by_b).await.expect(201);
}
