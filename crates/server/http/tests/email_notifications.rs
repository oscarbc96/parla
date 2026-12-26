//! Email notifications for missed mentions and direct messages (P 9.8), the
//! digest and who gets no mail.

use test_support as common;

use common::convs_people::{SEC, T0, clock};
use common::docs::doc_shared_with;
use common::http::{Client, TestServer};
use common::waits::wait_mail;
use protocol::ErrorCode;
use serde_json::{Value, json};
use server_http::lang::Lang;
use server_http::store::sql;
use std::time::Duration;

async fn settle(
    srv: &TestServer,
    clk: &std::sync::Arc<server_http::store::ManualClock>,
    secs: u64,
) {
    srv.advance(clk, secs);
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
}

/// Moves the clock and waits for the digest job to send `want` messages.
async fn mail_when(
    srv: &TestServer,
    clk: &std::sync::Arc<server_http::store::ManualClock>,
    secs: u64,
    mailer: &server_http::auth::CapturingMailer,
    want: usize,
) {
    srv.advance(clk, secs);
    common::convs_people::poll("the email digest", || async {
        (mailer.sent().len() >= want).then_some(())
    })
    .await;
}

#[tokio::test]
async fn without_a_mailer_the_capability_is_absent() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    assert!(
        !a.bootstrap()
            .await
            .capabilities
            .contains(&"email_notifications".into())
    );
    a.wput("/prefs/email", &json!({"mode": "mentions"}))
        .await
        .expect_error(422, ErrorCode::Unsupported);
}

#[tokio::test]
async fn a_missed_mention_is_emailed_once_after_the_delay_with_names_only() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    srv.state.start_background();
    let mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    assert!(
        b.bootstrap()
            .await
            .capabilities
            .contains(&"email_notifications".into())
    );
    let g = a.conversation("general").await;
    let r = b
        .wput("/prefs/email", &json!({"mode": "mentions"}))
        .await
        .expect(200)
        .json();
    assert_eq!(
        (r["mode"].as_str(), r["delay_s"].as_u64()),
        (Some("mentions"), Some(900))
    );
    let boot = serde_json::to_value(b.bootstrap().await).unwrap();
    assert_eq!(boot["prefs"]["email_notifications"]["mode"], "mentions");

    // Plain messages do not trigger mail in "mentions" mode.
    a.post(&g.id, "nothing for you").await;
    // Two mentions inside the window make one email.
    a.post_inlines(
        &g.id,
        json!([
            common::http::text_inline("hi "),
            common::http::user_inline(&b.user_id),
            common::http::text_inline(" secret words")
        ]),
    )
    .await;
    settle(&srv, &clk, 300).await;
    a.post_inlines(
        &g.id,
        json!([
            common::http::user_inline(&b.user_id),
            common::http::text_inline(" again")
        ]),
    )
    .await;
    settle(&srv, &clk, 590).await;
    assert!(mailer.sent().is_empty(), "before the delay nothing is sent");
    mail_when(&srv, &clk, 20, &mailer, 1).await;
    let sent = mailer.take();
    assert_eq!(sent.len(), 1, "one email per window: {sent:?}");
    let mail = &sent[0];
    assert_eq!(mail.to, "bob@example.org");
    assert!(mail.body.contains("general"), "{}", mail.body);
    assert!(mail.body.contains('2'), "counts: {}", mail.body);
    assert!(
        !mail.body.contains("secret words"),
        "no message text by default: {}",
        mail.body
    );
    assert!(mail.body.contains("/v1/unsubscribe/"), "{}", mail.body);
    // Nothing more fires later.
    settle(&srv, &clk, 5000).await;
    assert!(mailer.sent().is_empty());
    // A new mention starts a new window.
    a.post_inlines(&g.id, json!([common::http::user_inline(&b.user_id)]))
        .await;
    mail_when(&srv, &clk, 901, &mailer, 1).await;
    assert_eq!(mailer.take().len(), 1);
}

#[tokio::test]
async fn reading_or_being_active_skips_the_email() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    srv.state.start_background();
    let mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    b.wput("/prefs/email", &json!({"mode": "mentions", "delay_s": 60}))
        .await
        .expect(200);
    // Read before it fires.
    let m = a
        .post_inlines(&g.id, json!([common::http::user_inline(&b.user_id)]))
        .await;
    b.mark_read(&g.id, m.ts).await.expect(204);
    settle(&srv, &clk, 61).await;
    assert!(mailer.sent().is_empty(), "read: skipped");
    // Active (a live socket) when it fires.
    a.post_inlines(&g.id, json!([common::http::user_inline(&b.user_id)]))
        .await;
    let _live = b.live().await;
    settle(&srv, &clk, 61).await;
    assert!(mailer.sent().is_empty(), "active: skipped");
    // Muted conversations never mail.
    drop(_live);
    b.put_prefs(&g.id, &json!({"is_muted": true}))
        .await
        .expect(200);
    a.post_inlines(&g.id, json!([common::http::user_inline(&b.user_id)]))
        .await;
    settle(&srv, &clk, 61).await;
    assert!(mailer.sent().is_empty(), "muted: skipped");
    // Off means off, even with mentions.
    b.put_prefs(&g.id, &json!({"is_muted": false}))
        .await
        .expect(200);
    b.wput("/prefs/email", &json!({"mode": "off"}))
        .await
        .expect(200);
    a.post_inlines(&g.id, json!([common::http::user_inline(&b.user_id)]))
        .await;
    settle(&srv, &clk, 1000).await;
    assert!(mailer.sent().is_empty());
}

#[tokio::test]
async fn direct_messages_mail_only_in_all_direct_mode_and_text_follows_the_setting() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    srv.state.start_background();
    let mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let dm = a.dm_with(&b).await;
    b.wput("/prefs/email", &json!({"mode": "mentions", "delay_s": 60}))
        .await
        .expect(200);
    a.post(&dm, "plain dm one").await;
    settle(&srv, &clk, 61).await;
    assert!(
        mailer.sent().is_empty(),
        "mentions mode ignores plain direct messages"
    );
    b.wput(
        "/prefs/email",
        &json!({"mode": "all_direct", "delay_s": 60}),
    )
    .await
    .expect(200);
    a.post(&dm, "plain dm two").await;
    a.post(&dm, "plain dm three").await;
    settle(&srv, &clk, 61).await;
    let sent = mailer.take();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].body.contains("Alice"),
        "names the conversation by the person: {}",
        sent[0].body
    );
    assert!(!sent[0].body.contains("plain dm"), "{}", sent[0].body);
    // Workspace setting: include the text.
    a.patch_json(&a.wpath("/settings"), &json!({"email_include_text": true}))
        .await
        .expect(200);
    a.post(&dm, "plain dm four").await;
    settle(&srv, &clk, 61).await;
    let sent = mailer.take();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].body.contains("plain dm four"), "{}", sent[0].body);
    // Delay validation.
    b.wput("/prefs/email", &json!({"mode": "mentions", "delay_s": 5}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.wput("/prefs/email", &json!({"mode": "sometimes"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let _ = SEC;
}

#[tokio::test]
async fn the_unsubscribe_link_turns_mail_off_and_nothing_else() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    srv.state.start_background();
    let mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    a.wput("/prefs/email", &json!({"mode": "mentions", "delay_s": 60}))
        .await
        .expect(200);
    b.wput("/prefs/email", &json!({"mode": "mentions", "delay_s": 60}))
        .await
        .expect(200);
    a.post_inlines(&g.id, json!([common::http::user_inline(&b.user_id)]))
        .await;
    settle(&srv, &clk, 61).await;
    let body = mailer.take().remove(0).body;
    let url = body
        .split_whitespace()
        .find(|w| w.contains("/v1/unsubscribe/"))
        .unwrap()
        .trim_matches(|c: char| {
            !c.is_ascii_alphanumeric() && c != '/' && c != ':' && c != '.' && c != '_' && c != '-'
        })
        .to_owned();
    let anon = a.without_token();
    // GET only shows a page (mail scanners fetch links): nothing changes.
    let page = anon.get(url.strip_prefix(&srv.base).unwrap()).await;
    page.expect(200);
    assert!(String::from_utf8_lossy(&page.body).contains("<form"));
    let boot = serde_json::to_value(b.bootstrap().await).unwrap();
    assert_eq!(boot["prefs"]["email_notifications"]["mode"], "mentions");
    let done = anon
        .post_json(url.strip_prefix(&srv.base).unwrap(), &json!({}))
        .await;
    done.expect(200);
    let done = String::from_utf8_lossy(&done.body).into_owned();
    assert!(done.contains("class=\"status ok\""), "{done}");
    assert!(
        done.contains("You will not get notification emails"),
        "{done}"
    );
    assert!(done.contains("content=\"noindex\""), "{done}");
    let boot = serde_json::to_value(b.bootstrap().await).unwrap();
    assert_eq!(boot["prefs"]["email_notifications"]["mode"], "off");
    // Alice is untouched; a wrong token is a 404.
    let boot = serde_json::to_value(a.bootstrap().await).unwrap();
    assert_eq!(boot["prefs"]["email_notifications"]["mode"], "mentions");
    let wrong = anon
        .post_json("/v1/unsubscribe/wrong-token", &json!({}))
        .await;
    wrong.expect(404);
    assert!(String::from_utf8_lossy(&wrong.body).contains("class=\"card\""));
}

// ------------------------------------------- list items in the digest

fn digest_of(srv: &TestServer, ws: &str, user: &str) -> server_http::store::Digest {
    sql(&*srv.storage()).collect_email(ws, user).unwrap().value
}

fn list_columns() -> serde_json::Value {
    json!([
        { "name": "Task", "type": "text" },
        { "name": "Owner", "type": "person" },
    ])
}

async fn shared_list(a: &Client, b: &Client, title: &str) -> String {
    let l = a
        .wpost(
            "/lists",
            &json!({ "title": title, "columns": list_columns() }),
        )
        .await;
    l.expect(201);
    let id = l.json()["id"].as_str().unwrap().to_owned();
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({ "user": b.user_id, "permission": "edit" }),
    )
    .await
    .expect(201);
    id
}

async fn channel_list(a: &Client, conv: &str, title: &str) -> String {
    let l = a
        .wpost(
            "/lists",
            &json!({ "title": title, "conversation": conv, "columns": list_columns() }),
        )
        .await;
    l.expect(201);
    l.json()["id"].as_str().unwrap().to_owned()
}

async fn assign(a: &Client, list: &str, who: &str) {
    a.wpost(
        &format!("/lists/{list}/rows"),
        &json!({ "cells": { "c1": "ship it", "c2": who } }),
    )
    .await
    .expect(201);
}

#[tokio::test]
async fn a_list_item_is_in_the_digest_in_every_mail_language() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let _mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    b.wput(
        "/prefs/email",
        &json!({ "mode": "all_direct", "delay_s": 60 }),
    )
    .await
    .expect(200);
    let list = shared_list(&a, &b, "Sprint").await;
    assign(&a, &list, &b.user_id).await;
    let d = digest_of(&srv, &a.ws, &b.user_id);
    assert_eq!(d.lines.len(), 1, "{d:?}");
    assert_eq!(d.lines[0].name, "Sprint");
    for (l, want) in [
        (Lang::En, "1 list item"),
        (Lang::Es, "1 elemento de lista"),
        (Lang::Ca, "1 element de llista"),
    ] {
        let body = server_http::auth::templates::digest(l, &d, "https://h").body;
        assert!(
            body.contains("Sprint") && body.contains(want),
            "{l:?}: {body}"
        );
    }
}

#[tokio::test]
async fn a_list_item_the_person_can_no_longer_see_is_left_out_of_the_digest() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let _mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    b.wput(
        "/prefs/email",
        &json!({ "mode": "all_direct", "delay_s": 60 }),
    )
    .await
    .expect(200);
    let kept = shared_list(&a, &b, "Sprint").await;
    let lost = shared_list(&a, &b, "Secret plans").await;
    assign(&a, &kept, &b.user_id).await;
    assign(&a, &lost, &b.user_id).await;
    // Bob loses the second list after the item was queued for his digest.
    let shares = a.wget(&format!("/lists/{lost}/shares")).await.json();
    let sid = shares["items"][0]["id"].as_str().unwrap().to_owned();
    a.wdelete(&format!("/lists/{lost}/shares/{sid}"))
        .await
        .expect(204);
    let d = digest_of(&srv, &a.ws, &b.user_id);
    assert_eq!(d.lines.len(), 1, "{d:?}");
    assert_eq!(d.lines[0].name, "Sprint");
    let body = server_http::auth::templates::digest(Lang::En, &d, "https://h").body;
    assert!(!body.contains("Secret plans"), "{body}");
}

#[tokio::test]
async fn a_list_item_in_a_muted_conversation_is_left_out_of_the_digest() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let _mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    b.wput(
        "/prefs/email",
        &json!({ "mode": "all_direct", "delay_s": 60 }),
    )
    .await
    .expect(200);
    let quiet = a.create_channel("quiet", "channel", &[&b.user_id]).await;
    let loud = a.create_channel("loud", "channel", &[&b.user_id]).await;
    let ql = channel_list(&a, &quiet.id, "Quiet list").await;
    let ll = channel_list(&a, &loud.id, "Loud list").await;
    assign(&a, &ql, &b.user_id).await;
    assign(&a, &ll, &b.user_id).await;
    // Bob mutes the conversation of the first list after the item was queued.
    b.put_prefs(&quiet.id, &json!({ "is_muted": true }))
        .await
        .expect(200);
    let d = digest_of(&srv, &a.ws, &b.user_id);
    assert_eq!(d.lines.len(), 1, "{d:?}");
    assert_eq!(d.lines[0].name, "Loud list");
}

/// The digest rule: a digest is delayed mail, so do-not-disturb does not hold
/// it back; a muted conversation, a `none` level and a switched-off mail
/// mode do; VIP senders count as direct notifications.
#[tokio::test]
async fn the_digest_ignores_do_not_disturb_but_not_mutes_levels_or_a_mode_of_off() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    srv.state.start_background();
    let mailer = srv.mailer();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    b.wput("/prefs/email", &json!({"mode": "mentions", "delay_s": 60}))
        .await
        .expect(200);
    b.put_json("/v1/me/dnd", &json!({"snooze_until": T0 + 7200 * SEC}))
        .await
        .expect(200);
    a.post_inlines(&g.id, json!([common::http::user_inline(&b.user_id)]))
        .await;
    srv.advance(&clk, 61);
    let mails = wait_mail(&mailer, 1).await;
    assert!(mails[0].body.contains("#general"), "{}", mails[0].body);
    b.put_json("/v1/me/dnd", &json!({"snooze_until": Value::Null}))
        .await
        .expect(200);

    // The pending rows are read directly from here on (no mail jobs run).
    let st = srv.storage();
    let lines = |u: &str| sql(&*st).collect_email(&a.ws, u).unwrap().value.lines;
    let mention = |c: &Client, conv: &str| {
        let (c, conv, uid) = (c.clone(), conv.to_owned(), b.user_id.clone());
        async move {
            c.post_inlines(&conv, json!([common::http::user_inline(&uid)]))
                .await
        }
    };
    // A conversation level of `none` is a disabled notification type.
    b.put_prefs(&g.id, &json!({"notify_level": "none"}))
        .await
        .expect(200);
    mention(&a, &g.id).await;
    assert!(lines(&b.user_id).is_empty(), "level none");
    b.put_prefs(&g.id, &json!({"notify_level": "default"}))
        .await
        .expect(200);
    // The mode is checked when the digest is built, not only when it is queued.
    mention(&a, &g.id).await;
    b.wput("/prefs/email", &json!({"mode": "off"}))
        .await
        .expect(200);
    assert!(lines(&b.user_id).is_empty(), "mode switched off meanwhile");
    // A muted conversation, also muted after the message arrived.
    b.wput(
        "/prefs/email",
        &json!({"mode": "all_direct", "delay_s": 60}),
    )
    .await
    .expect(200);
    mention(&a, &g.id).await;
    b.put_prefs(&g.id, &json!({"is_muted": true}))
        .await
        .expect(200);
    assert!(lines(&b.user_id).is_empty(), "muted");
    b.put_prefs(&g.id, &json!({"is_muted": false}))
        .await
        .expect(200);
    // A VIP's plain message counts as a direct notification; anyone else's
    // plain channel message does not.
    b.put_json("/v1/me/dnd", &json!({"vips": [a.user_id]}))
        .await
        .expect(200);
    a.post(&g.id, "from a vip").await;
    let c = srv.client("carol").await;
    c.post(&g.id, "from anyone").await;
    let l = lines(&b.user_id);
    assert_eq!(l.len(), 1, "{l:?}");
    assert_eq!((l[0].mentions, l[0].directs), (0, 1), "{l:?}");
    // In the mentions-only mode a VIP's plain message is not mailed.
    b.wput("/prefs/email", &json!({"mode": "mentions", "delay_s": 60}))
        .await
        .expect(200);
    a.post(&g.id, "again from a vip").await;
    assert!(lines(&b.user_id).is_empty());
}

#[tokio::test]
async fn deactivated_people_get_no_notification_email() {
    use common::convs_people::clock;
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    srv.state.start_background();
    let mailer = srv.mailer();
    let a = srv.client("alice").await;
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    let g = a.conversation("general").await;
    for who in [&b, &c] {
        who.wput("/prefs/email", &json!({ "mode": "mentions" }))
            .await
            .expect(200);
    }
    let mention = |u: &str| {
        json!([
            common::http::user_inline(u),
            common::http::text_inline(" hi")
        ])
    };
    // Bob is mentioned, then deactivated before the window ends; carol is
    // deactivated first and then mentioned.
    a.post_inlines(&g.id, mention(&b.user_id)).await;
    a.patch_member(&b.user_id, &json!({ "deactivated": true }))
        .await
        .expect(200);
    a.patch_member(&c.user_id, &json!({ "deactivated": true }))
        .await
        .expect(200);
    a.post_inlines(&g.id, mention(&c.user_id)).await;
    srv.advance(&clk, 901);
    tokio::time::sleep(Duration::from_millis(800)).await;
    let sent = mailer.take();
    assert!(sent.is_empty(), "mail went to deactivated people: {sent:?}");
}

#[tokio::test]
async fn the_digest_leaves_out_a_document_the_reader_lost_access_to() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    srv.state.start_background();
    let mailer = srv.mailer();
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    for u in [&b, &c] {
        u.wput("/prefs/email", &json!({"mode": "mentions", "delay_s": 60}))
            .await
            .expect(200);
    }
    let (doc, shares) = doc_shared_with(&a, &[&b, &c]).await;
    for u in [&b, &c] {
        a.wpost(
            &format!("/documents/{doc}/comments"),
            &json!({ "text": "see", "mentions": [u.user_id] }),
        )
        .await
        .expect(201);
    }
    a.wdelete(&format!("/documents/{doc}/shares/{}", shares[0]))
        .await
        .expect(204);
    srv.advance(&clk, 61);
    // Carol's digest is the barrier: it is built in the same pass as Bob's.
    let mut mails = vec![];
    for _ in 0..200 {
        mails.extend(mailer.take());
        if mails.iter().any(|m| m.to == "carol@example.org") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        mails.iter().any(|m| m.to == "carol@example.org"),
        "{mails:?}"
    );
    assert!(
        !mails.iter().any(|m| m.to == "bob@example.org"),
        "bob lost access: {mails:?}"
    );
}
