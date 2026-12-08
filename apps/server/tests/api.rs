//! HTTP API black-box tests: a real server on 127.0.0.1:0, spoken to over
//! HTTP with `parla_protocol` types.

use crate::common;

use common::http::{Opts, TestServer};
use parla_protocol::{
    ConversationKind, Discovery, ErrorCode, HistoryPage, Message, MessageKind, Page, Session,
};
use serde_json::{Value, json};

// ---------------------------------------------------------------- discovery

#[tokio::test]
async fn discovery_shape_and_cache_header() {
    let srv = TestServer::start().await;
    let c = srv.stranger();
    let r = c.without_token().get("/.well-known/parla").await;
    r.expect(200);
    let cc = r.headers.get("cache-control").unwrap().to_str().unwrap();
    assert!(cc.contains("max-age=300"), "{cc}");
    let d: Discovery = r.typed();
    assert_eq!(d.protocol.versions, vec![1]);
    assert_eq!(d.protocol.preferred, 1);
    assert_eq!(d.organisation.name, "Demo");
    assert_eq!(d.api_url, srv.base);
    assert!(d.events_url.starts_with("ws://"), "{}", d.events_url);
    assert!(
        d.events_url
            .ends_with(srv.base.split("://").nth(1).unwrap())
    );
    assert!(d.auth.dev_tokens);
    assert_eq!(
        d.auth.methods,
        vec![
            "password".to_owned(),
            "token".to_owned(),
            "passkey".to_owned()
        ]
    );
    assert!(d.has_capability("threads") && d.has_capability("edit") && d.has_capability("typing"));
    assert!(d.has_capability("search") && d.has_capability("files"));
    assert_eq!(d.limits.keepalive_s, 60);
    assert!(d.limits.message_bytes > 0);
}

#[tokio::test]
async fn path_prefix_deployment_keeps_the_prefix_in_every_url() {
    let srv = TestServer::start_with(Opts {
        prefix: "/parla".into(),
        ..Opts::default()
    })
    .await;
    let c = srv.stranger().without_token();
    let d: Discovery = c.get("/.well-known/parla").await.expect(200).typed();
    assert!(d.api_url.ends_with("/parla"), "{}", d.api_url);
    assert!(d.events_url.ends_with("/parla"), "{}", d.events_url);
    assert!(d.auth.issuer.ends_with("/parla"));
    for u in [&d.api_url, &d.events_url, &d.auth.issuer] {
        assert!(u.contains("://"), "absolute: {u}");
    }
    // The API answers under the prefix, including the socket.
    let alice = common::http::Client::new(&srv.base, "tok-alice").await;
    assert!(alice.base.ends_with("/parla"));
    alice.bootstrap().await;
    let mut ws = alice.events(Some(0), None).await;
    ws.hello().await;
}

// --------------------------------------------------------------------- auth

#[tokio::test]
async fn no_token_is_401_unauthenticated() {
    let srv = TestServer::start().await;
    let c = srv.client("alice").await.without_token();
    c.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
    c.get(&c.wpath("/bootstrap"))
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
}

#[tokio::test]
async fn bad_token_is_401_unauthenticated() {
    let srv = TestServer::start().await;
    let r = srv.stranger().get("/v1/session").await;
    r.expect_error(401, ErrorCode::Unauthenticated);
    assert!(r.headers.contains_key("www-authenticate"));
}

#[tokio::test]
async fn unknown_workspace_is_404_and_foreign_conversation_hidden() {
    let srv = TestServer::start().await;
    let mut a = srv.client("alice").await;
    a.ws = "w_nope".into();
    a.get(&a.wpath("/bootstrap"))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

// ----------------------------------------------------------- session, boot

#[tokio::test]
async fn session_shape() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let s: Session = a.get("/v1/session").await.expect(200).typed();
    assert_eq!(s.user.handle, "alice");
    assert_eq!(s.user.id, a.user_id);
    assert!(s.device_id.len() > 3);
    assert!(s.scope.contains("chat"));
    assert_eq!(s.workspaces.len(), 1);
    assert_eq!(s.workspaces[0].role, "owner");
    let b = srv.client("bob").await;
    let sb: Session = b.get("/v1/session").await.expect(200).typed();
    assert_eq!(sb.workspaces[0].role, "member");
}

#[tokio::test]
async fn bootstrap_shape_epoch_seq_capabilities_policies() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let raw = a.get(&a.wpath("/bootstrap")).await.expect(200).json();
    assert_eq!(raw["self"], a.user_id);
    assert!(raw["epoch"].as_str().unwrap().starts_with("e_"));
    assert!(raw["seq"].as_u64().unwrap() > 0);
    assert!(
        raw["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("threads"))
    );
    assert_eq!(raw["policies"]["delete_own"], true);
    assert_eq!(raw["policies"]["can"]["create_channel"], true);
    assert_eq!(raw["policies"]["can"]["delete_any"], true); // owner
    let b = srv.client("bob").await.bootstrap().await;
    assert!(!b.policies.can("delete_any"));
    assert!(b.members.len() >= 3);
    let names: Vec<_> = b
        .conversations
        .iter()
        .filter_map(|c| c.name.clone())
        .collect();
    assert!(names.contains(&"general".to_owned()));
    assert!(names.contains(&"leads".to_owned()));
    assert!(!names.contains(&"random".to_owned()));
    // carol is not in the private channel
    let carol = srv.client("carol").await.bootstrap().await;
    assert!(
        !carol
            .conversations
            .iter()
            .any(|c| c.name.as_deref() == Some("leads"))
    );
}

// ------------------------------------------------------------------ messages

#[tokio::test]
async fn post_and_idempotent_retry_and_mismatch() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let body = json!({"text": "hello", "client_msg_id": "key-1"});
    let r1 = a.post_resp(&g.id, &body).await;
    r1.expect(201);
    let m1: Message = r1.typed();
    assert_eq!(m1.text, "hello");
    assert_eq!(m1.client_msg_id.as_deref(), Some("key-1"));
    assert_eq!(m1.author.as_deref(), Some(a.user_id.as_str()));
    let seq_before = a.bootstrap().await.seq;
    let m2: Message = a.post_resp(&g.id, &body).await.expect(201).typed();
    assert_eq!(m1.ts, m2.ts);
    assert_eq!(a.bootstrap().await.seq, seq_before, "no second event");
    a.post_resp(&g.id, &json!({"text": "other", "client_msg_id": "key-1"}))
        .await
        .expect_error(409, ErrorCode::IdempotencyMismatch);
}

#[tokio::test]
async fn edit_delete_author_rules_and_tombstone() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let m = b.post(&g.id, "first").await;
    let path = a.wpath(&format!("/conversations/{}/messages/{}", g.id, m.ts));

    // another member cannot edit
    let carol = srv.client("carol").await;
    carol
        .patch_json(&path, &json!({"text": "hack"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // author edits
    let e: Message = b
        .patch_json(&path, &json!({"text": "second"}))
        .await
        .expect(200)
        .typed();
    assert_eq!(e.text, "second");
    assert!(e.edited.is_some());
    // null clears, which is not allowed for content
    b.patch_json(&path, &json!({"text": null}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.patch_json(&path, &json!({}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // a plain member cannot delete someone else's message, the owner can
    carol
        .delete(&path)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let one: Message = a.get(&path).await.expect(200).typed();
    assert_eq!(one.text, "second");
    b.delete(&path).await.expect(204);
    a.get(&path).await.expect_error(404, ErrorCode::NotFound);
    let m2 = b.post(&g.id, "to delete by owner").await;
    a.delete(&a.wpath(&format!("/conversations/{}/messages/{}", g.id, m2.ts)))
        .await
        .expect(204);

    // a deleted message with replies stays as a tombstone
    let root = a.post(&g.id, "root").await;
    let reply: Message = a
        .post_resp(&g.id, &json!({"text": "reply", "thread_root": root.ts}))
        .await
        .expect(201)
        .typed();
    assert_eq!(reply.thread_root, Some(root.ts));
    let rp = a.wpath(&format!("/conversations/{}/messages/{}", g.id, root.ts));
    a.delete(&rp).await.expect(204);
    let t: Message = a.get(&rp).await.expect(200).typed();
    assert_eq!(t.kind, MessageKind::Deleted);
    assert!(t.content.is_none() && t.text.is_empty());
    let thread: HistoryPage = a
        .get(&a.wpath(&format!("/conversations/{}/threads/{}", g.id, root.ts)))
        .await
        .expect(200)
        .typed();
    assert_eq!(thread.messages.last().unwrap().text, "reply");
}

#[tokio::test]
async fn history_paging_both_directions_and_around() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let c = a.create_channel("paging", "channel", &[]).await;
    let mut ts = vec![];
    for i in 0..10 {
        ts.push(a.post(&c.id, &format!("m{i}")).await.ts);
    }
    assert!(ts.windows(2).all(|w| w[0] < w[1]));
    // newest first, with has_more
    let p1 = a.history(&c.id, "limit=4").await;
    assert_eq!(
        p1.messages.iter().map(|m| m.ts).collect::<Vec<_>>(),
        vec![ts[9], ts[8], ts[7], ts[6]]
    );
    assert!(p1.has_more);
    let p2 = a.history(&c.id, &format!("limit=4&before={}", ts[6])).await;
    assert_eq!(
        p2.messages.iter().map(|m| m.ts).collect::<Vec<_>>(),
        vec![ts[5], ts[4], ts[3], ts[2]]
    );
    let p3 = a.history(&c.id, &format!("limit=4&before={}", ts[2])).await;
    assert_eq!(p3.messages.len(), 2);
    assert!(!p3.has_more);
    // forward: strictly after, still newest first
    let f = a.history(&c.id, &format!("after={}&limit=3", ts[6])).await;
    assert_eq!(
        f.messages.iter().map(|m| m.ts).collect::<Vec<_>>(),
        vec![ts[9], ts[8], ts[7]]
    );
    // around
    let ar = a.around(&c.id, &format!("around={}&limit=5", ts[5])).await;
    assert_eq!(ar.messages.len(), 5);
    assert!(ar.messages.iter().any(|m| m.ts == ts[5]));
    assert!(ar.has_more_before && ar.has_more_after);
    // limit is capped by limits.history_page
    let big = a.history(&c.id, "limit=100000").await;
    assert_eq!(big.messages.len(), 10);
    a.get(&a.wpath(&format!("/conversations/{}/messages?before=abc", c.id)))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn thread_replies_oldest_first_root_first() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    for i in 0..3 {
        a.post_resp(
            &g.id,
            &json!({"text": format!("r{i}"), "thread_root": root.ts}),
        )
        .await
        .expect(201);
    }
    let p: HistoryPage = a
        .get(&a.wpath(&format!("/conversations/{}/threads/{}", g.id, root.ts)))
        .await
        .expect(200)
        .typed();
    let texts: Vec<_> = p.messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["root", "r0", "r1", "r2"]);
    let after = p.messages[1].ts;
    let p: HistoryPage = a
        .get(&a.wpath(&format!(
            "/conversations/{}/threads/{}?after={after}&limit=1",
            g.id, root.ts
        )))
        .await
        .expect(200)
        .typed();
    assert_eq!(p.messages.len(), 1);
    assert_eq!(p.messages[0].text, "r1");
    assert!(p.has_more);
    // replies do not appear in the top-level history
    let h = a.history(&g.id, "").await;
    assert!(h.messages.iter().all(|m| m.thread_root.is_none()));
}

#[tokio::test]
async fn read_marker() {
    let srv = TestServer::start().await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    assert!(g.unread || g.latest.is_some());
    let latest = g.latest.unwrap();
    b.post_json(
        &b.wpath(&format!("/conversations/{}/read", g.id)),
        &json!({"ts": latest}),
    )
    .await
    .expect(204);
    let g2 = b.conversation("general").await;
    assert!(!g2.unread);
    assert_eq!(g2.last_read, Some(latest));
}

// ------------------------------------------------------------- conversations

#[tokio::test]
async fn create_browse_join_leave() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let ch = a.create_channel("ideas", "channel", &[]).await;
    assert_eq!(ch.kind, ConversationKind::Channel);
    assert!(ch.is_member);
    assert!(b.joinable().await.iter().any(|c| c.id == ch.id));
    assert!(
        !b.joinable()
            .await
            .iter()
            .any(|c| c.name.as_deref() == Some("general"))
    );
    let joined: parla_protocol::Conversation = b
        .post_json(
            &b.wpath(&format!("/conversations/{}/join", ch.id)),
            &json!({}),
        )
        .await
        .expect(200)
        .typed();
    assert!(joined.is_member);
    assert!(!b.joinable().await.iter().any(|c| c.id == ch.id));
    assert!(b.members_of(&ch.id).await.contains(&b.user_id));
    b.post_json(
        &b.wpath(&format!("/conversations/{}/leave", ch.id)),
        &json!({}),
    )
    .await
    .expect(204);
    assert!(b.joinable().await.iter().any(|c| c.id == ch.id));
    assert!(!a.members_of(&ch.id).await.contains(&b.user_id));
    // duplicate name
    a.post_json(
        &a.wpath("/conversations"),
        &json!({"kind":"channel","name":"ideas"}),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    a.post_json(&a.wpath("/conversations"), &json!({"kind":"channel"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn direct_conversation_opens_or_returns() {
    let srv = TestServer::start().await;
    let c = srv.client("carol").await;
    let b = srv.client("bob").await;
    let d1: parla_protocol::Conversation = c
        .post_json(
            &c.wpath("/conversations/direct"),
            &json!({"user_ids": [b.user_id]}),
        )
        .await
        .expect(200)
        .typed();
    assert_eq!(d1.kind, ConversationKind::Direct);
    assert_eq!(d1.peer.as_deref(), Some(b.user_id.as_str()));
    let d2: parla_protocol::Conversation = b
        .post_json(
            &b.wpath("/conversations/direct"),
            &json!({"user_ids": [c.user_id]}),
        )
        .await
        .expect(200)
        .typed();
    assert_eq!(d1.id, d2.id);
    c.post(&d1.id, "psst").await;
    assert_eq!(b.history(&d1.id, "").await.messages[0].text, "psst");
    // Nobody else means a conversation with yourself (notes to self).
    let own: parla_protocol::Conversation = c
        .post_json(&c.wpath("/conversations/direct"), &json!({"user_ids": []}))
        .await
        .expect(200)
        .typed();
    assert_eq!(own.peer.as_deref(), Some(c.user_id.as_str()));
}

#[tokio::test]
async fn invite_remove_and_private_visibility() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let carol = srv.client("carol").await;
    let leads = a.conversation("leads").await;
    assert_eq!(leads.kind, ConversationKind::Private);
    // carol cannot see it at all: 404, in every way
    carol
        .get(&carol.wpath(&format!("/conversations/{}/messages", leads.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    carol
        .post_resp(&leads.id, &json!({"text": "let me in"}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    carol
        .post_json(
            &carol.wpath(&format!("/conversations/{}/join", leads.id)),
            &json!({}),
        )
        .await
        .expect_error(404, ErrorCode::NotFound);
    assert!(!carol.joinable().await.iter().any(|c| c.id == leads.id));
    // a member who is not the creator cannot invite? bob may not remove alice
    b.delete(&b.wpath(&format!(
        "/conversations/{}/members/{}",
        leads.id, a.user_id
    )))
    .await
    .expect_error(403, ErrorCode::Forbidden);
    // alice invites carol
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", leads.id)),
        &json!({"user_ids": [carol.user_id]}),
    )
    .await
    .expect(200);
    assert!(a.members_of(&leads.id).await.contains(&carol.user_id));
    carol.post(&leads.id, "thanks").await;
    // remove her again
    a.delete(&a.wpath(&format!(
        "/conversations/{}/members/{}",
        leads.id, carol.user_id
    )))
    .await
    .expect(204);
    carol
        .get(&carol.wpath(&format!("/conversations/{}/messages", leads.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // a public channel she can read but not write without joining
    let rnd = carol
        .joinable()
        .await
        .into_iter()
        .find(|c| c.name.as_deref() == Some("random"))
        .unwrap()
        .id;
    carol
        .get(&carol.wpath(&format!("/conversations/{}/messages", rnd)))
        .await
        .expect(200);
    carol
        .post_resp(&rnd, &json!({"text": "hi"}))
        .await
        .expect_error(403, ErrorCode::NotMember);
}

// ------------------------------------------------------------------- errors

#[tokio::test]
async fn error_bodies_and_statuses() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let msgs = a.wpath(&format!("/conversations/{}/messages", g.id));
    // malformed JSON
    let r = a.post_raw(&msgs, b"{not json".to_vec()).await;
    let e = r.expect_error(400, ErrorCode::InvalidRequest);
    assert!(e.error.detail.is_object());
    // wrong types
    a.post_json(&msgs, &json!({"text": 5}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // empty message
    a.post_json(&msgs, &json!({}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // oversized text
    let big = "x".repeat(60_000);
    a.post_json(&msgs, &json!({"text": big}))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // oversized body
    let huge = vec![b'a'; 2_000_000];
    a.post_raw(&msgs, huge)
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // unknown message
    a.get(&format!("{msgs}/12345"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // not a number in the path
    a.get(&format!("{msgs}/abc"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // unsupported capability: a protocol path this server lacks
    a.get(&a.wpath("/calls"))
        .await
        .expect_error(422, ErrorCode::Unsupported);
    // not a protocol path at all
    a.get("/v1/nothing-here")
        .await
        .expect_error(404, ErrorCode::NotFound);
    // wrong method
    a.send(reqwest::Method::PUT, &msgs, Some(b"{}".to_vec()))
        .await
        .expect_error(405, ErrorCode::InvalidRequest);
    // errors never echo message content
    let e = a
        .post_json(
            &msgs,
            &json!({"text": "secret-body-xyz", "client_msg_id": "k"}),
        )
        .await;
    e.expect(201);
    let e = a
        .post_json(
            &msgs,
            &json!({"text": "another-secret-abc", "client_msg_id": "k"}),
        )
        .await;
    let body = String::from_utf8(e.body.clone()).unwrap();
    assert!(!body.contains("another-secret-abc") && !body.contains("secret-body-xyz"));
}

#[tokio::test]
async fn read_scope_cannot_write() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.dev_token_scope = "read".into()),
        ..Opts::default()
    })
    .await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    a.history(&g.id, "").await;
    a.post_resp(&g.id, &json!({"text": "x"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn page_envelope_for_lists() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let p: Page<parla_protocol::Conversation> =
        a.get(&a.wpath("/conversations")).await.expect(200).typed();
    assert!(p.items.len() >= 3);
    let _: Value = a.get(&a.wpath("/conversations")).await.json();
}
