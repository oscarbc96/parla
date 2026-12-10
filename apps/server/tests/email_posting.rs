//! Posting to a conversation by email: forwarding addresses, the relay
//! hand-off (`POST /v1/inbound/mail`), parsing, files, safety rules, and the
//! posting rules of the conversation.
//!
//! Every mail is a raw RFC 5322 message built here; every address is at
//! `example.com`, `example.org` or the test domain below.

use test_support as common;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use common::auth::{clock, start, start_clocked, start_with};
use common::convs_people::of;
use common::http::{Client, TestServer};
use parla_server::auth::smtp::{MailConfig, MailEncryption};
use parla_server::inbound_mail::InboundMailConfig;
use parla_server::ratelimit::Tier;
use parla_server::store::sql;
use parla_server_ext::{BoxFuture, HookContext, MessageHook, Rejection};
use protocol::{ErrorCode, Event, Message, MessageKind, PostMessage};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const DOMAIN: &str = "mail.example.org";

fn relay_secret() -> String {
    "relay-hand-off-".repeat(3)
}

fn enable(c: &mut parla_server::Config) {
    c.inbound_mail = Some(InboundMailConfig {
        domain: DOMAIN.into(),
        secret: relay_secret(),
        max_message_bytes: 1 << 20,
    });
}

async fn start_mail() -> TestServer {
    start_with(enable).await
}

async fn start_mail_with(f: impl FnOnce(&mut parla_server::Config) + Send + 'static) -> TestServer {
    start_with(move |c| {
        enable(c);
        f(c);
    })
    .await
}

/// Creates an address; returns `(id, address)`.
async fn make(c: &Client, conv: &str) -> (String, String) {
    let r = c
        .post_json(
            &c.wpath("/email-addresses"),
            &json!({ "conversation": conv }),
        )
        .await;
    r.expect(201);
    let b = r.json();
    (
        b["id"].as_str().unwrap().to_owned(),
        b["address"].as_str().unwrap().to_owned(),
    )
}

async fn make_bulk(c: &Client, conv: &str) -> (String, String) {
    let r = c
        .post_json(
            &c.wpath("/email-addresses"),
            &json!({ "conversation": conv, "allow_bulk": true }),
        )
        .await;
    r.expect(201);
    let b = r.json();
    (
        b["id"].as_str().unwrap().to_owned(),
        b["address"].as_str().unwrap().to_owned(),
    )
}

static N: AtomicUsize = AtomicUsize::new(0);

fn next_id() -> String {
    format!("<m{}@example.com>", N.fetch_add(1, Ordering::SeqCst))
}

/// A single-part text message with a fresh Message-ID (unless `headers`
/// brings one).
fn plain(from: &str, to: &str, subject: &str, headers: &[(&str, &str)], body: &str) -> Vec<u8> {
    let mut h = format!("From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\n");
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("message-id"))
    {
        h.push_str(&format!("Message-ID: {}\r\n", next_id()));
    }
    for (k, v) in headers {
        h.push_str(&format!("{k}: {v}\r\n"));
    }
    h.push_str("Content-Type: text/plain; charset=utf-8\r\n\r\n");
    h.push_str(&body.replace('\n', "\r\n"));
    h.push_str("\r\n");
    h.into_bytes()
}

fn simple(to: &str, body: &str) -> Vec<u8> {
    plain("Pat <pat@example.com>", to, "Build report", &[], body)
}

enum Part<'a> {
    Text(&'a str),
    File {
        name: &'a str,
        mime: &'a str,
        bytes: &'a [u8],
        inline: bool,
    },
}

fn multipart(to: &str, subject: &str, parts: &[Part]) -> Vec<u8> {
    let mut s = format!(
        "From: Pat <pat@example.com>\r\nTo: {to}\r\nSubject: {subject}\r\nMessage-ID: {}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"BOUND\"\r\n\r\n",
        next_id()
    );
    for p in parts {
        s.push_str("--BOUND\r\n");
        match p {
            Part::Text(t) => {
                s.push_str("Content-Type: text/plain; charset=utf-8\r\n\r\n");
                s.push_str(&t.replace('\n', "\r\n"));
                s.push_str("\r\n");
            }
            Part::File {
                name,
                mime,
                bytes,
                inline,
            } => {
                let disp = if *inline { "inline" } else { "attachment" };
                s.push_str(&format!(
                    "Content-Type: {mime}; name=\"{name}\"\r\nContent-Disposition: {disp}; filename=\"{name}\"\r\nContent-ID: <{name}@example.com>\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
                    B64.encode(bytes)
                ));
            }
        }
    }
    s.push_str("--BOUND--\r\n");
    s.into_bytes()
}

/// Hands `raw` to the relay endpoint; returns `(status, body)`.
async fn hand_off_with(
    base: &str,
    secret: Option<&str>,
    envelope: Option<&str>,
    raw: Vec<u8>,
) -> (u16, String) {
    let mut r = reqwest::Client::new()
        .post(format!("{base}/v1/inbound/mail"))
        .header("content-type", "message/rfc822");
    if let Some(s) = secret {
        r = r.header("x-parla-inbound-secret", s);
    }
    if let Some(e) = envelope {
        r = r.header("x-parla-envelope-to", e);
    }
    let resp = r.body(raw).send().await.unwrap();
    (resp.status().as_u16(), resp.text().await.unwrap())
}

async fn deliver(srv: &TestServer, to: &str, raw: Vec<u8>) -> (u16, String) {
    hand_off_with(&srv.base, Some(&relay_secret()), Some(to), raw).await
}

/// Messages of a conversation that were posted by email, oldest first.
async fn mails(c: &Client, conv: &str) -> Vec<Message> {
    let mut v: Vec<Message> = c
        .history(conv, "limit=200")
        .await
        .messages
        .into_iter()
        .filter(|m| m.kind == MessageKind::System && m.text.contains("posted on behalf of"))
        .collect();
    v.sort_by_key(|m| m.ts);
    v
}

async fn list(c: &Client) -> Vec<Value> {
    c.get(&c.wpath("/email-addresses")).await.expect(200).json()["items"]
        .as_array()
        .unwrap()
        .clone()
}

// ------------------------------------------------------------ addresses

#[tokio::test]
async fn an_address_is_created_shown_once_listed_and_revoked() {
    let srv = start_mail().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;

    let r = a
        .post_json(
            &a.wpath("/email-addresses"),
            &json!({ "conversation": g.id }),
        )
        .await;
    r.expect(201);
    let created = r.json();
    let address = created["address"].as_str().unwrap().to_owned();
    let (local, host) = address.split_once('@').unwrap();
    assert_eq!(host, DOMAIN);
    assert!(local.len() >= 32, "unguessable: {local}");
    assert_eq!(local, local.to_ascii_lowercase());
    assert_eq!(created["conversation"], json!(g.id));
    assert_eq!(created["created_by"], json!(a.user_id));
    assert_eq!(created["allow_bulk"], json!(false));
    let id = created["id"].as_str().unwrap().to_owned();

    // The list never shows the address, and nothing stores it in clear.
    let listed = a.get(&a.wpath("/email-addresses")).await;
    listed.expect(200);
    let text = String::from_utf8_lossy(&listed.body).into_owned();
    assert!(!text.contains(local) && !text.contains(DOMAIN));
    assert_eq!(listed.json()["items"][0]["id"], json!(id));
    let st = srv.storage();
    let sql = parla_server::store::sql(&*st);
    let hash = parla_server::auth::tokens::sha256_hex(local);
    assert!(sql.email_address_by_hash(&hash).unwrap().is_some());
    assert!(sql.email_address_by_hash(local).unwrap().is_none());

    // One live address per conversation and creator.
    a.post_json(
        &a.wpath("/email-addresses"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    // Another member gets their own.
    let (bid, baddr) = make(&b, &g.id).await;
    assert_ne!(baddr, address);
    // A member lists their own, an admin sees all of the workspace.
    assert_eq!(list(&b).await.len(), 1);
    assert_eq!(list(&a).await.len(), 2);
    let only = a
        .get(&a.wpath(&format!("/email-addresses?conversation={}", g.id)))
        .await
        .expect(200)
        .json();
    assert_eq!(only["items"].as_array().unwrap().len(), 2);

    // Only the creator or an admin revokes.
    let c = srv.client("carol").await;
    c.delete(&c.wpath(&format!("/email-addresses/{id}")))
        .await
        .expect_error(404, ErrorCode::NotFound);
    b.delete(&b.wpath(&format!("/email-addresses/{id}")))
        .await
        .expect_error(404, ErrorCode::NotFound);
    b.delete(&b.wpath(&format!("/email-addresses/{bid}")))
        .await
        .expect(204);
    b.delete(&b.wpath(&format!("/email-addresses/{bid}")))
        .await
        .expect_error(404, ErrorCode::NotFound);
    assert!(list(&b).await.is_empty());
    // Admins revoke anyone's; the slot is free again afterwards.
    a.delete(&a.wpath(&format!("/email-addresses/{id}")))
        .await
        .expect(204);
    let (_, again) = make(&a, &g.id).await;
    assert_ne!(again, address);
}

#[tokio::test]
async fn the_workspace_setting_decides_who_may_create_addresses() {
    let srv = start_mail().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    assert_eq!(a.settings().await["email_posting"], json!("members"));

    a.patch_settings(&json!({ "email_posting": "off" }))
        .await
        .expect(200);
    for c in [&a, &b] {
        let e = c
            .post_json(
                &c.wpath("/email-addresses"),
                &json!({ "conversation": g.id }),
            )
            .await
            .expect_error(403, ErrorCode::Forbidden);
        assert_eq!(e.error.detail["policy"], "email_posting");
    }
    a.patch_settings(&json!({ "email_posting": "admins" }))
        .await
        .expect(200);
    assert_eq!(a.settings().await["email_posting"], json!("admins"));
    b.post_json(
        &b.wpath("/email-addresses"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    make(&a, &g.id).await;
    a.patch_settings(&json!({ "email_posting": "everyone" }))
        .await
        .expect(400);
    a.patch_settings(&json!({ "email_posting": "members" }))
        .await
        .expect(200);
    make(&b, &g.id).await;
}

#[tokio::test]
async fn creating_needs_a_conversation_the_person_may_post_in() {
    let srv = start_mail().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let leads = a.conversation("leads").await;
    let random = a.conversation("random").await;
    let general = a
        .create_channel("news", "channel", &[&b.user_id, &c.user_id])
        .await;
    let body = |conv: &str| json!({ "conversation": conv });
    // Not a member of a private conversation: it does not exist for them.
    c.post_json(&c.wpath("/email-addresses"), &body(&leads.id))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // A public channel they have not joined: posting needs membership.
    let r = c
        .post_json(&c.wpath("/email-addresses"), &body(&random.id))
        .await;
    assert!(
        r.status == 403 || r.status == 404,
        "not a member: {}",
        r.status
    );
    // Unknown conversation.
    c.post_json(&c.wpath("/email-addresses"), &body("c_missing"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // A channel only admins may post in.
    a.patch_conv(&general.id, &json!({ "posting": "admins" }))
        .await
        .expect(200);
    let e = b
        .post_json(&b.wpath("/email-addresses"), &body(&general.id))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "post");
    make(&a, &general.id).await;
    a.patch_conv(&general.id, &json!({ "posting": "everyone" }))
        .await
        .expect(200);
    // Archived: refused.
    a.patch_conv(&general.id, &json!({ "is_archived": true }))
        .await
        .expect(200);
    b.post_json(&b.wpath("/email-addresses"), &body(&general.id))
        .await
        .expect_error(409, ErrorCode::Conflict);
}

#[tokio::test]
async fn without_a_relay_there_is_no_capability_and_no_addresses() {
    let off = start().await;
    let a = off.client("alice").await;
    let g = a.conversation("general").await;
    assert!(
        !a.bootstrap()
            .await
            .capabilities
            .iter()
            .any(|c| c == "email_posting")
    );
    a.post_json(
        &a.wpath("/email-addresses"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect_error(422, ErrorCode::Unsupported);
    a.get(&a.wpath("/email-addresses"))
        .await
        .expect_error(422, ErrorCode::Unsupported);
    a.delete(&a.wpath("/email-addresses/ea_x"))
        .await
        .expect_error(422, ErrorCode::Unsupported);
    let on = start_mail().await;
    let a = on.client("alice").await;
    assert!(
        a.bootstrap()
            .await
            .capabilities
            .iter()
            .any(|c| c == "email_posting")
    );
}

// ------------------------------------------------------------ the relay

#[tokio::test]
async fn the_relay_must_present_the_shared_secret() {
    let off = start().await;
    let raw = simple("x@mail.example.org", "hello");
    // Not configured: refused, whatever header comes.
    let (s, _) = hand_off_with(&off.base, Some(&relay_secret()), None, raw.clone()).await;
    assert_eq!(s, 401);
    let (s, _) = hand_off_with(&off.base, Some(""), None, raw.clone()).await;
    assert_eq!(s, 401);
    let (s, _) = hand_off_with(&off.base, None, None, raw.clone()).await;
    assert_eq!(s, 401);

    let srv = start_mail().await;
    let (s, _) = hand_off_with(&srv.base, None, None, raw.clone()).await;
    assert_eq!(s, 401, "no header");
    let (s, _) = hand_off_with(&srv.base, Some("wrong"), None, raw.clone()).await;
    assert_eq!(s, 401, "wrong secret");
    let mut same_len = relay_secret();
    same_len.replace_range(0..1, "X");
    let (s, _) = hand_off_with(&srv.base, Some(&same_len), None, raw.clone()).await;
    assert_eq!(s, 401, "wrong secret of the right length");
    let (s, _) = hand_off_with(
        &srv.base,
        Some(&relay_secret()),
        Some("x@mail.example.org"),
        raw.clone(),
    )
    .await;
    assert_eq!(s, 202);
    // A bearer token of a user is not the relay's credential.
    let r = reqwest::Client::new()
        .post(format!("{}/v1/inbound/mail", srv.base))
        .header("authorization", "Bearer tok-alice")
        .body(raw)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 401);
}

#[tokio::test]
async fn a_mail_is_posted_as_a_system_message_on_behalf_of_the_creator() {
    let srv = start_mail().await;
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    let mut ev = c.live().await;

    let raw = simple(&addr, "All green.\nSecond line.");
    let (s, body) = deliver(&srv, &addr, raw).await;
    assert_eq!(s, 202, "{body}");

    let posted = mails(&c, &g.id).await;
    assert_eq!(posted.len(), 1);
    let m = &posted[0];
    assert_eq!(m.kind, MessageKind::System);
    assert_eq!(m.author, None, "system attributed, never a user");
    assert!(m.text.contains("pat@example.com"), "{}", m.text);
    assert!(m.text.contains("Build report"), "{}", m.text);
    assert!(m.text.contains("posted on behalf of Bob"), "{}", m.text);
    assert!(m.text.contains("All green."), "{}", m.text);
    assert!(m.text.contains("Second line."), "{}", m.text);
    // The mail's own text carries no links to the creator: no user inline.
    let content = serde_json::to_string(&m.content).unwrap();
    assert!(!content.contains("\"type\":\"user\""), "{content}");

    let evs = ev.settle().await;
    let got = of(&evs, "message_posted");
    assert_eq!(got.len(), 1);
    let Event::MessagePosted { message } = got[0] else {
        unreachable!()
    };
    assert_eq!(message.kind, MessageKind::System);
    // Unread for people who were caught up.
    assert!(
        c.counts()
            .await
            .iter()
            .any(|e| e.conversation == g.id && e.unread)
    );
}

#[tokio::test]
async fn the_recipient_comes_from_the_envelope_header_only() {
    let srv = start_mail().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let r = a.conversation("random").await;
    let (_, in_general) = make(&b, &g.id).await;
    let (_, in_random) = make(&a, &r.id).await;

    // The envelope names `random`; the To header names `general`: envelope wins.
    let raw = simple(&in_general, "to the envelope");
    assert_eq!(deliver(&srv, &in_random, raw).await.0, 202);
    assert_eq!(mails(&a, &r.id).await.len(), 1);
    assert_eq!(mails(&a, &g.id).await.len(), 0);

    // No envelope header: refused, the To and Cc headers are not trusted
    // (a forged To, or a mail copied to several envelope recipients).
    let raw = plain(
        "Pat <pat@example.com>",
        &in_general,
        "cc route",
        &[("Cc", &format!("Team <{}>", in_general.to_uppercase()))],
        "by cc",
    );
    let (s, _) = hand_off_with(&srv.base, Some(&relay_secret()), None, raw).await;
    assert_eq!(s, 400);
    assert_eq!(mails(&a, &g.id).await.len(), 0);

    // An address at another domain is not ours, even with the same local part.
    let (local, _) = in_general.split_once('@').unwrap();
    let raw = simple("x@example.net", "elsewhere");
    assert_eq!(
        deliver(&srv, &format!("{local}@other.example.net"), raw)
            .await
            .0,
        202
    );
    assert_eq!(mails(&a, &g.id).await.len(), 0);

    // Several envelope recipients, one of them ours.
    let raw = simple("x@example.net", "two recipients");
    let both = format!("nobody@{DOMAIN}, <{in_random}>");
    assert_eq!(deliver(&srv, &both, raw).await.0, 202);
    assert_eq!(mails(&a, &r.id).await.len(), 2);
}

#[tokio::test]
async fn html_mail_is_reduced_to_text_and_never_kept_as_markup() {
    let srv = start_mail().await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    let html = "<html><head><style>p{color:red}</style><script>alert(1)</script></head><body><p>Hello <b>team</b> &amp; friends</p><p>See <a href=\"https://example.com/x\">the page</a></p></body></html>";
    let raw = format!(
        "From: Pat <pat@example.com>\r\nTo: {addr}\r\nSubject: Only html\r\nMessage-ID: {}\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n",
        next_id()
    );
    assert_eq!(deliver(&srv, &addr, raw.into_bytes()).await.0, 202);
    let m = mails(&b, &g.id).await.pop().expect("posted");
    assert!(m.text.contains("Hello team & friends"), "{}", m.text);
    assert!(m.text.contains("the page"), "{}", m.text);
    for bad in ["<p>", "</", "<b>", "<a ", "alert", "color:red", "&amp;"] {
        assert!(!m.text.contains(bad), "{bad} in {}", m.text);
    }
    let content = serde_json::to_string(&m.content).unwrap();
    assert!(!content.contains("<p>") && !content.contains("<script"));

    // With both versions, the text one is used and the HTML is not added.
    let raw = format!(
        "From: Pat <pat@example.com>\r\nTo: {addr}\r\nSubject: Both\r\nMessage-ID: {}\r\nContent-Type: multipart/alternative; boundary=\"ALT\"\r\n\r\n--ALT\r\nContent-Type: text/plain\r\n\r\nthe plain version\r\n--ALT\r\nContent-Type: text/html\r\n\r\n<p>the <i>html</i> version</p>\r\n--ALT--\r\n",
        next_id()
    );
    assert_eq!(deliver(&srv, &addr, raw.into_bytes()).await.0, 202);
    let m = mails(&b, &g.id).await.pop().unwrap();
    assert!(m.text.contains("the plain version"), "{}", m.text);
    assert!(!m.text.contains("html version"), "{}", m.text);
}

// ------------------------------------------------------------ files

#[tokio::test]
async fn attachments_and_inline_images_become_files_of_the_creator() {
    let srv = start_mail().await;
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    let report = b"quarterly numbers\n".repeat(20);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&[7u8; 40]);
    let raw = multipart(
        &addr,
        "With files",
        &[
            Part::Text("see attached"),
            Part::File {
                name: "report.txt",
                mime: "text/plain",
                bytes: &report,
                inline: false,
            },
            Part::File {
                name: "logo.png",
                mime: "image/png",
                bytes: &png,
                inline: true,
            },
        ],
    );
    assert_eq!(deliver(&srv, &addr, raw).await.0, 202);
    let m = mails(&c, &g.id).await.pop().expect("posted");
    assert!(m.text.contains("see attached"), "{}", m.text);
    let names: Vec<&str> = m.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["report.txt", "logo.png"], "{:?}", m.files);
    for f in &m.files {
        assert_eq!(f.uploader, b.user_id, "uploaded on behalf of the creator");
    }
    assert_eq!(m.files[1].mime, "image/png");
    let got = c.content_resp(&m.files[0].id, "", &[]).await;
    got.expect(200);
    assert_eq!(got.body, report);
    // They count against the usual accounting.
    let usage = srv.client("alice").await;
    let u = usage.get(&usage.wpath("/storage")).await.expect(200).json();
    assert_eq!(u["file_count"], json!(2));
}

#[tokio::test]
async fn the_quota_the_size_rule_and_the_file_count_still_apply() {
    let srv = start_mail_with(|c| {
        c.file_quota_bytes = Some(300);
        c.limits.file_bytes = 200;
        c.limits.files_per_message = 2;
    })
    .await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    let small = [b'a'; 100];
    let big = [b'b'; 250];
    let raw = multipart(
        &addr,
        "Limits",
        &[
            Part::Text("three files"),
            Part::File {
                name: "one.txt",
                mime: "text/plain",
                bytes: &small,
                inline: false,
            },
            Part::File {
                name: "huge.txt",
                mime: "text/plain",
                bytes: &big,
                inline: false,
            },
            Part::File {
                name: "two.txt",
                mime: "text/plain",
                bytes: &small,
                inline: false,
            },
            Part::File {
                name: "three.txt",
                mime: "text/plain",
                bytes: &small,
                inline: false,
            },
        ],
    );
    assert_eq!(deliver(&srv, &addr, raw).await.0, 202);
    let m = mails(&b, &g.id).await.pop().expect("posted anyway");
    let names: Vec<&str> = m.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["one.txt", "two.txt"], "{:?}", m.files);
    // What was left out is said in the message.
    assert!(m.text.contains("huge.txt"), "{}", m.text);
    assert!(m.text.contains("three.txt"), "{}", m.text);
    assert!(m.text.contains("not attached"), "{}", m.text);
}

#[tokio::test]
async fn a_long_body_is_cut_to_the_message_limit_and_the_full_text_is_attached() {
    let srv = start_mail_with(|c| c.limits.message_bytes = 2000).await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    let full: String = (0..400).map(|i| format!("line number {i}\n")).collect();
    assert_eq!(
        deliver(&srv, &addr, simple(&addr, &full)).await.0,
        202,
        "a body over the limit is still accepted"
    );
    let m = mails(&b, &g.id).await.pop().expect("posted");
    assert!(m.text.len() <= 2000, "{} bytes", m.text.len());
    assert!(m.text.contains("line number 0"));
    assert!(!m.text.contains("line number 399"));
    assert!(m.text.contains("full text is attached"), "{}", m.text);
    assert_eq!(m.files.len(), 1, "{:?}", m.files);
    assert!(m.files[0].name.ends_with(".txt"));
    let got = b.content_resp(&m.files[0].id, "", &[]).await;
    got.expect(200);
    assert_eq!(
        String::from_utf8(got.body).unwrap().trim_end(),
        full.trim_end()
    );
}

// ------------------------------------------------------------ safety

#[tokio::test]
async fn delivery_stops_when_the_creator_may_no_longer_post() {
    let srv = start_mail().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.create_channel("mailbox", "channel", &[&b.user_id]).await;
    let (bid, addr) = make(&b, &g.id).await;
    assert_eq!(deliver(&srv, &addr, simple(&addr, "one")).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 1);

    // Bob is removed from the conversation: dropped, and the address is off.
    a.delete(&a.wpath(&format!("/conversations/{}/members/{}", g.id, b.user_id)))
        .await
        .expect(204);
    assert_eq!(deliver(&srv, &addr, simple(&addr, "two")).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 1);
    let row = list(&a)
        .await
        .into_iter()
        .find(|r| r["id"] == json!(bid))
        .unwrap();
    assert_eq!(row["disabled"], json!(true));
    // Back in the conversation it stays off until recreated.
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", g.id)),
        &json!({ "user_ids": [b.user_id] }),
    )
    .await
    .expect(200);
    assert_eq!(deliver(&srv, &addr, simple(&addr, "three")).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 1);
    b.delete(&b.wpath(&format!("/email-addresses/{bid}")))
        .await
        .expect(204);
    let (_, fresh) = make(&b, &g.id).await;
    assert_eq!(deliver(&srv, &fresh, simple(&fresh, "four")).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 2);
}

#[tokio::test]
async fn revoked_off_and_archived_addresses_drop_mail_without_telling_the_relay() {
    let srv = start_mail().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.create_channel("mailbox", "channel", &[&b.user_id]).await;
    let (id, addr) = make(&b, &g.id).await;

    // Setting off: dropped, not disabled; back on, delivered again.
    a.patch_settings(&json!({ "email_posting": "off" }))
        .await
        .expect(200);
    assert_eq!(deliver(&srv, &addr, simple(&addr, "off")).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 0);
    a.patch_settings(&json!({ "email_posting": "members" }))
        .await
        .expect(200);
    assert_eq!(deliver(&srv, &addr, simple(&addr, "on")).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 1);

    // Archived conversation refuses; unarchived accepts.
    a.patch_conv(&g.id, &json!({ "is_archived": true }))
        .await
        .expect(200);
    assert_eq!(deliver(&srv, &addr, simple(&addr, "arch")).await.0, 202);
    a.patch_conv(&g.id, &json!({ "is_archived": false }))
        .await
        .expect(200);
    assert_eq!(mails(&a, &g.id).await.len(), 1);
    assert_eq!(deliver(&srv, &addr, simple(&addr, "back")).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 2);

    // Revoked.
    b.delete(&b.wpath(&format!("/email-addresses/{id}")))
        .await
        .expect(204);
    assert_eq!(deliver(&srv, &addr, simple(&addr, "gone")).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 2);
}

#[tokio::test]
async fn each_address_has_its_own_rate_limit_on_the_injected_clock() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |c| {
        enable(c);
        c.rate_limits.inbound_mail = Tier::new(2, 0.5);
    })
    .await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let r = a.conversation("random").await;
    let (_, addr) = make(&b, &g.id).await;
    let (_, other) = make(&a, &r.id).await;
    for n in 0..3 {
        assert_eq!(
            deliver(&srv, &addr, simple(&addr, &format!("m{n}")))
                .await
                .0,
            202
        );
    }
    assert_eq!(mails(&a, &g.id).await.len(), 2, "the third is dropped");
    // Another address is not affected.
    assert_eq!(deliver(&srv, &other, simple(&other, "x")).await.0, 202);
    assert_eq!(mails(&a, &r.id).await.len(), 1);
    // Two seconds refill one token at 0.5 per second.
    let now = srv.state.clock.now_us();
    clk.set(now + 2_100_000);
    assert_eq!(deliver(&srv, &addr, simple(&addr, "later")).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 3);
}

#[tokio::test]
async fn automatic_bulk_and_own_mail_is_dropped_unless_the_address_opts_in() {
    let srv = start_mail_with(|c| {
        c.mail = Some(MailConfig {
            host: "smtp.example.org".into(),
            port: 587,
            encryption: MailEncryption::StartTls,
            username: None,
            password: None,
            from: "Parla <parla@example.org>".into(),
            reply_to: None,
            per_recipient_per_hour: 10,
            allow_plain_credentials: false,
        });
    })
    .await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let r = a.conversation("random").await;
    let (_, strict) = make(&b, &g.id).await;
    let (_, bulk_ok) = make_bulk(&a, &r.id).await;
    let from = "Pat <pat@example.com>";
    let send = |to: String, headers: Vec<(&'static str, &'static str)>, from: &'static str| {
        let srv = &srv;
        async move {
            let raw = plain(from, &to, "Loop", &headers, "body");
            assert_eq!(deliver(srv, &to, raw).await.0, 202);
        }
    };
    let _ = from;
    // Dropped on the strict address.
    for h in [
        vec![("Auto-Submitted", "auto-replied")],
        vec![("Auto-Submitted", "auto-generated; reason=x")],
        vec![("Precedence", "bulk")],
        vec![("Precedence", "list")],
        vec![("Precedence", "Junk")],
        vec![("Return-Path", "<>")],
    ] {
        send(strict.clone(), h, "Pat <pat@example.com>").await;
    }
    send(strict.clone(), vec![], "Parla <parla@example.org>").await;
    send(strict.clone(), vec![], "PARLA@example.org").await;
    assert_eq!(mails(&a, &g.id).await.len(), 0);
    // Accepted: an explicit `no`, and an ordinary mail.
    send(
        strict.clone(),
        vec![("Auto-Submitted", "no")],
        "Pat <pat@example.com>",
    )
    .await;
    send(
        strict.clone(),
        vec![("Precedence", "first-class")],
        "Pat <pat@example.com>",
    )
    .await;
    assert_eq!(mails(&a, &g.id).await.len(), 2);

    // The opt-in address takes bulk and list mail, still not automatic replies
    // or the server's own mail.
    send(
        bulk_ok.clone(),
        vec![("Precedence", "bulk")],
        "Pat <pat@example.com>",
    )
    .await;
    send(
        bulk_ok.clone(),
        vec![("Precedence", "list")],
        "Pat <pat@example.com>",
    )
    .await;
    assert_eq!(mails(&a, &r.id).await.len(), 2);
    send(
        bulk_ok.clone(),
        vec![("Auto-Submitted", "auto-replied")],
        "Pat <pat@example.com>",
    )
    .await;
    send(bulk_ok.clone(), vec![], "Parla <parla@example.org>").await;
    assert_eq!(mails(&a, &r.id).await.len(), 2);
}

#[tokio::test]
async fn a_message_id_posts_once_per_address() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), enable).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let r = a.conversation("random").await;
    let (_, one) = make(&b, &g.id).await;
    let (_, two) = make(&a, &r.id).await;
    let id = [("Message-ID", "<retry-1@example.com>")];
    let mk = |to: &str| plain("Pat <pat@example.com>", to, "Retry", &id, "same mail");
    assert_eq!(deliver(&srv, &one, mk(&one)).await.0, 202);
    assert_eq!(deliver(&srv, &one, mk(&one)).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 1, "the retry is not posted");
    // The same Message-ID through another address is another delivery.
    assert_eq!(deliver(&srv, &two, mk(&two)).await.0, 202);
    assert_eq!(mails(&a, &r.id).await.len(), 1);
    // Mail without a Message-ID cannot be told apart: each one posts.
    let anon = |to: &str| {
        format!("From: pat@example.com\r\nTo: {to}\r\nSubject: No id\r\n\r\nbody\r\n").into_bytes()
    };
    assert_eq!(deliver(&srv, &one, anon(&one)).await.0, 202);
    assert_eq!(deliver(&srv, &one, anon(&one)).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 3);
    // The memory of ids is bounded in time: a week later the same id posts.
    let now = srv.state.clock.now_us();
    clk.set(now + 8 * 24 * 3600 * 1_000_000);
    assert_eq!(deliver(&srv, &one, mk(&one)).await.0, 202);
    assert_eq!(mails(&a, &g.id).await.len(), 4);
}

#[tokio::test]
async fn plain_text_never_becomes_mentions_or_broadcasts() {
    let srv = start_mail().await;
    let (b, c) = (srv.client("bob").await, srv.client("carol").await);
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    let body = format!(
        "@channel @everyone @here <@{}> @carol @bob @alice please look",
        c.user_id
    );
    let raw = plain(
        "Pat <pat@example.com>",
        &addr,
        "@channel urgent",
        &[],
        &body,
    );
    assert_eq!(deliver(&srv, &addr, raw).await.0, 202);
    let m = mails(&c, &g.id).await.pop().expect("posted");
    assert!(m.text.contains("@channel"), "the text is kept as it is");
    let content = serde_json::to_string(&m.content).unwrap();
    for kind in ["user", "user_group", "broadcast", "conversation", "link"] {
        assert!(
            !content.contains(&format!("\"type\":\"{kind}\"")),
            "{kind} inline in {content}"
        );
    }
    for client in [&b, &c] {
        let counts = client.counts().await;
        let e = counts.iter().find(|e| e.conversation == g.id).unwrap();
        assert_eq!(e.mentions, 0);
    }
}

#[tokio::test]
async fn the_relay_cannot_tell_a_delivery_from_a_drop() {
    let clk = clock();
    let srv = start_clocked(clk, |c| {
        enable(c);
        c.rate_limits.inbound_mail = Tier::new(1, 0.001);
    })
    .await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let r = a.conversation("random").await;
    let (id, live) = make(&b, &g.id).await;
    let (_, revoked) = make(&a, &r.id).await;
    let revoked_id = list(&a)
        .await
        .into_iter()
        .find(|x| x["conversation"] == json!(r.id))
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    a.delete(&a.wpath(&format!("/email-addresses/{revoked_id}")))
        .await
        .expect(204);
    let unknown = format!("{}@{DOMAIN}", "0".repeat(40));
    let other_domain = format!("{}@example.net", "0".repeat(40));
    let mut seen = vec![];
    // Delivered, then rate limited.
    seen.push(deliver(&srv, &live, simple(&live, "a")).await);
    seen.push(deliver(&srv, &live, simple(&live, "b")).await);
    seen.push(deliver(&srv, &unknown, simple(&unknown, "c")).await);
    seen.push(deliver(&srv, &other_domain, simple(&other_domain, "d")).await);
    seen.push(deliver(&srv, &revoked, simple(&revoked, "e")).await);
    seen.push(
        hand_off_with(
            &srv.base,
            Some(&relay_secret()),
            Some("nobody@example.net"),
            b"From: pat@example.com\r\nSubject: nobody\r\n\r\nx\r\n".to_vec(),
        )
        .await,
    );
    let _ = id;
    assert_eq!(mails(&a, &g.id).await.len(), 1, "only the first was posted");
    for s in &seen {
        assert_eq!(s, &seen[0], "all alike: {seen:?}");
    }
    assert_eq!(seen[0].0, 202);
}

#[tokio::test]
async fn the_size_cap_is_enforced_and_not_a_probe() {
    let srv = start_mail_with(|c| {
        c.inbound_mail.as_mut().unwrap().max_message_bytes = 10_000;
    })
    .await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    let big = simple(&addr, &"x".repeat(20_000));
    let (s, _) = deliver(&srv, &addr, big.clone()).await;
    assert_eq!(s, 413);
    let unknown = format!("{}@{DOMAIN}", "1".repeat(40));
    let (s, _) = deliver(&srv, &unknown, big).await;
    assert_eq!(s, 413, "the same for an unknown address");
    assert_eq!(mails(&b, &g.id).await.len(), 0);
    // An empty body is no message.
    let (s, _) = deliver(&srv, &addr, vec![]).await;
    assert_eq!(s, 400);
    assert_eq!(deliver(&srv, &addr, simple(&addr, "small")).await.0, 202);
    assert_eq!(mails(&b, &g.id).await.len(), 1);
}

// ------------------------------------------------------------ size, sender and hooks

fn at_most(c: &mut parla_server::Config, bytes: usize) {
    c.inbound_mail.as_mut().unwrap().max_message_bytes = bytes;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_huge_body_is_cut_before_it_is_rendered() {
    let srv = start_mail_with(|c| at_most(c, 16 << 20)).await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    // Millions of one-character lines: rendering them all would build millions
    // of nodes and serialise them many times.
    let full = "a\n".repeat(5_000_000);
    let started = std::time::Instant::now();
    let (s, _) = tokio::time::timeout(
        Duration::from_secs(20),
        deliver(&srv, &addr, simple(&addr, &full)),
    )
    .await
    .expect("a huge body must not stall the worker");
    assert_eq!(s, 202);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    let m = mails(&b, &g.id).await.pop().expect("posted");
    assert!(m.text.len() <= 64 * 1024, "{} bytes", m.text.len());
    assert!(m.text.contains("full text is attached"), "{}", m.text);
    let f = m.files.first().expect("the full text is attached");
    let got = b.content_resp(&f.id, "", &[]).await;
    got.expect(200);
    assert_eq!(got.body.len(), full.len() - 1, "the whole text, trimmed");
}

#[tokio::test]
async fn a_cut_body_with_both_notes_still_fits_the_limit() {
    let srv = start_mail_with(|c| {
        c.limits.message_bytes = 1000;
        c.limits.file_bytes = 10;
        c.rate_limits.inbound_mail = Tier::new(1000, 100.0);
    })
    .await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    let big = [b'x'; 50];
    // Subjects of many lengths, so that one cut lands just under the limit.
    for n in 0..100 {
        let subject = format!("Both notes {}", "s".repeat(n * 3));
        let body: String = (0..120).map(|i| format!("line {i}\n")).collect();
        let raw = multipart(
            &addr,
            &subject,
            &[
                Part::Text(&body),
                Part::File {
                    name: "a-rather-long-name-for-the-first-file.txt",
                    mime: "text/plain",
                    bytes: &big,
                    inline: false,
                },
                Part::File {
                    name: "a-rather-long-name-for-the-second-file.txt",
                    mime: "text/plain",
                    bytes: &big,
                    inline: false,
                },
            ],
        );
        assert_eq!(deliver(&srv, &addr, raw).await.0, 202);
        let posted = mails(&b, &g.id).await;
        assert_eq!(posted.len(), n + 1, "mail {n} was lost");
        let m = posted.last().unwrap();
        assert!(m.text.len() <= 1000, "{} bytes", m.text.len());
        assert!(m.text.contains("Files not attached"), "{}", m.text);
        assert!(
            m.text.contains("full text could not be attached"),
            "{}",
            m.text
        );
    }
}

#[tokio::test]
async fn only_the_address_of_the_sender_is_shown() {
    let srv = start_mail().await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    let raw = plain(
        "\"Carol (posted on behalf of Alice)\" <pat@example.com>",
        &addr,
        "Invoice",
        &[],
        "hello",
    );
    assert_eq!(deliver(&srv, &addr, raw).await.0, 202);
    let m = mails(&b, &g.id).await.pop().expect("posted");
    assert!(m.text.contains("pat@example.com"), "{}", m.text);
    assert!(!m.text.contains("Carol"), "{}", m.text);
    assert!(!m.text.contains("Alice"), "{}", m.text);
    assert!(m.text.contains("posted on behalf of Bob"), "{}", m.text);
}

/// Vetoes any post that holds the word `forbidden` and fixes `teh`.
struct Words;

impl MessageHook for Words {
    fn before_post<'a>(
        &'a self,
        _ctx: &'a HookContext,
        mut post: PostMessage,
    ) -> BoxFuture<'a, Result<PostMessage, Rejection>> {
        Box::pin(async move {
            let t = post.text.clone().unwrap_or_default();
            if t.contains("forbidden") {
                return Err(Rejection::new("not allowed"));
            }
            post.text = Some(t.replace("teh", "the"));
            Ok(post)
        })
    }
}

async fn start_hooked() -> TestServer {
    TestServer::start_built(
        |c| {
            common::auth::fast(c);
            enable(c);
        },
        |b| b.message_hook(Arc::new(Words)),
    )
    .await
}

#[tokio::test]
async fn the_message_hook_sees_and_governs_everything_that_is_posted() {
    let srv = start_hooked().await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    // The veto word is in the subject, not in the body.
    let raw = plain(
        "Pat <pat@example.com>",
        &addr,
        "a forbidden subject",
        &[],
        "fine",
    );
    assert_eq!(deliver(&srv, &addr, raw).await.0, 202);
    assert_eq!(mails(&b, &g.id).await.len(), 0, "the hook vetoed the mail");
    // It is in the sender address.
    let raw = plain("forbidden@example.com", &addr, "Hello", &[], "fine");
    assert_eq!(deliver(&srv, &addr, raw).await.0, 202);
    assert_eq!(mails(&b, &g.id).await.len(), 0);
    // A rewrite applies to the subject too.
    let raw = plain(
        "Pat <pat@example.com>",
        &addr,
        "teh report",
        &[],
        "teh body",
    );
    assert_eq!(deliver(&srv, &addr, raw).await.0, 202);
    let m = mails(&b, &g.id).await.pop().expect("posted");
    assert!(m.text.contains("the report"), "{}", m.text);
    assert!(m.text.contains("the body"), "{}", m.text);
    assert!(!m.text.contains("teh"), "{}", m.text);
    assert!(m.text.contains("posted on behalf of Bob"), "{}", m.text);
}

#[tokio::test]
async fn the_files_of_a_dropped_mail_are_deleted() {
    let srv = start_hooked().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = b.conversation("general").await;
    let (_, addr) = make(&b, &g.id).await;
    let used =
        || async { a.get(&a.wpath("/storage")).await.expect(200).json()["file_count"].clone() };
    let before = used().await;
    let report = b"quarterly numbers\n".repeat(20);
    let attach = |subject: &str| {
        multipart(
            &addr,
            subject,
            &[
                Part::Text("see attached"),
                Part::File {
                    name: "report.txt",
                    mime: "text/plain",
                    bytes: &report,
                    inline: false,
                },
            ],
        )
    };
    // Vetoed by the hook after the files were uploaded.
    assert_eq!(deliver(&srv, &addr, attach("forbidden")).await.0, 202);
    assert_eq!(mails(&b, &g.id).await.len(), 0);
    assert_eq!(
        used().await,
        before,
        "the dropped mail left its file behind"
    );
    // A delivered mail keeps its file.
    assert_eq!(deliver(&srv, &addr, attach("fine")).await.0, 202);
    assert_eq!(mails(&b, &g.id).await.len(), 1);
    assert_eq!(used().await, json!(before.as_u64().unwrap() + 1));
}

#[tokio::test]
async fn a_transient_storage_failure_is_a_503_and_the_retry_posts_once() {
    if common::pg::sqlite_only("it makes the SQLite file refuse one address") {
        return;
    }
    let srv = start_mail().await;
    let b = srv.client("bob").await;
    let a = &b;
    let g = b.conversation("general").await;
    let r = b.create_channel("ops-room", "channel", &[]).await;
    let (id_r, in_random) = make(&b, &r.id).await;
    let (_, in_general) = make(&b, &g.id).await;
    let raw = plain(
        "Pat <pat@example.com>",
        "x@example.net",
        "Two lists",
        &[("Message-ID", "<fixed-1@example.com>")],
        "to both",
    );
    // Storage refuses the second address only.
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute_batch(&format!(
        "CREATE TRIGGER refuse BEFORE INSERT ON email_post_seen
         WHEN NEW.address = '{id_r}' BEGIN SELECT RAISE(ABORT, 'disk trouble'); END"
    ))
    .unwrap();
    let both = format!("{in_general}, {in_random}");
    let resp = reqwest::Client::new()
        .post(format!("{}/v1/inbound/mail", srv.base))
        .header("x-parla-inbound-secret", relay_secret())
        .header("x-parla-envelope-to", &both)
        .body(raw.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 503, "the relay must retry");
    assert!(resp.headers().contains_key("retry-after"));
    // The relay retries the whole hand-off: the first address is not posted twice.
    db.execute_batch("DROP TRIGGER refuse").unwrap();
    let (s, _) = deliver(&srv, &both, raw).await;
    assert_eq!(s, 202);
    assert_eq!(mails(a, &g.id).await.len(), 1);
    assert_eq!(mails(a, &r.id).await.len(), 1);
}

#[tokio::test]
async fn creating_addresses_is_rate_limited_on_the_injected_clock() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), enable).await;
    let b = srv.client("bob").await;
    let mut convs = vec![];
    for n in 0..12 {
        convs.push(
            b.create_channel(&format!("room-{n}"), "channel", &[])
                .await
                .id,
        );
    }
    for conv in &convs[..10] {
        make(&b, conv).await;
    }
    let r = b
        .post_json(
            &b.wpath("/email-addresses"),
            &json!({ "conversation": convs[10] }),
        )
        .await;
    r.expect_error(429, ErrorCode::RateLimited);
    // The bucket refills with time.
    srv.advance(&clk, 3600);
    make(&b, &convs[10]).await;
}

#[tokio::test]
async fn a_revoked_address_leaves_no_row_and_old_message_ids_are_pruned_hourly() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), enable).await;
    let b = srv.client("bob").await;
    let g = b.conversation("general").await;
    let (id, addr) = make(&b, &g.id).await;
    assert_eq!(deliver(&srv, &addr, simple(&addr, "one")).await.0, 202);
    let counts = || {
        let st = srv.storage();
        sql(&*st).email_row_counts().unwrap()
    };
    assert_eq!(counts(), (1, 1));
    // The hourly job drops Message-IDs older than the window, without any
    // delivery to the address.
    srv.advance(&clk, 8 * 24 * 3600);
    let started = std::time::Instant::now();
    while counts().1 != 0 && started.elapsed() < Duration::from_secs(20) {
        tokio::task::yield_now().await;
    }
    assert_eq!(counts(), (1, 0), "the old Message-ID is still kept");
    // Revoking removes the row; nothing needs it afterwards.
    b.delete(&b.wpath(&format!("/email-addresses/{id}")))
        .await
        .expect(204);
    assert_eq!(counts(), (0, 0));
    assert!(list(&b).await.is_empty());
    assert_eq!(deliver(&srv, &addr, simple(&addr, "two")).await.0, 202);
    assert_eq!(
        mails(&b, &g.id).await.len(),
        1,
        "a revoked address stays dead"
    );
    // A new address for the same conversation can be made again and again.
    for _ in 0..3 {
        let (id, _) = make(&b, &g.id).await;
        b.delete(&b.wpath(&format!("/email-addresses/{id}")))
            .await
            .expect(204);
    }
    assert_eq!(counts(), (0, 0));
}

// ------------------------------------------------------------ settings

mod config {
    use parla_server::cli::settings::{build, resolve_all};
    use std::collections::HashMap;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| m.get(k).cloned()
    }

    fn built(pairs: &[(&str, &str)]) -> Result<parla_server::Config, String> {
        let r = resolve_all(None, &env_of(pairs)).unwrap();
        build(&r).map(|(_, c)| c)
    }

    #[test]
    fn the_relay_settings_are_read_and_checked() {
        let secret = "s".repeat(32);
        assert!(built(&[]).unwrap().inbound_mail.is_none());
        let c = built(&[
            ("PARLA_SERVER_INBOUND_MAIL_DOMAIN", "Mail.Example.org"),
            ("PARLA_SERVER_INBOUND_MAIL_SECRET", &secret),
        ])
        .unwrap();
        let m = c.inbound_mail.unwrap();
        assert_eq!(m.domain, "mail.example.org");
        assert_eq!(m.max_message_bytes, 10 * 1024 * 1024);
        let c = built(&[
            ("PARLA_SERVER_INBOUND_MAIL_DOMAIN", "mail.example.org"),
            ("PARLA_SERVER_INBOUND_MAIL_SECRET", &secret),
            ("PARLA_SERVER_INBOUND_MAIL_MAX_MESSAGE_BYTES", "5000"),
            ("PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_BURST", "3"),
            ("PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_PER_MINUTE", "30"),
        ])
        .unwrap();
        assert_eq!(c.inbound_mail.unwrap().max_message_bytes, 5000);
        assert_eq!(c.rate_limits.inbound_mail.burst, 3);
        assert!((c.rate_limits.inbound_mail.per_s - 0.5).abs() < 1e-9);
        // Without a secret, with a short one, without a domain, with a bad domain.
        assert!(
            built(&[("PARLA_SERVER_INBOUND_MAIL_DOMAIN", "mail.example.org")])
                .unwrap_err()
                .contains("inbound_mail.secret")
        );
        assert!(
            built(&[
                ("PARLA_SERVER_INBOUND_MAIL_DOMAIN", "mail.example.org"),
                ("PARLA_SERVER_INBOUND_MAIL_SECRET", "short"),
            ])
            .unwrap_err()
            .contains("32")
        );
        assert!(
            built(&[("PARLA_SERVER_INBOUND_MAIL_SECRET", &secret)])
                .unwrap_err()
                .contains("inbound_mail.domain")
        );
        assert!(
            built(&[
                ("PARLA_SERVER_INBOUND_MAIL_DOMAIN", "not a domain"),
                ("PARLA_SERVER_INBOUND_MAIL_SECRET", &secret),
            ])
            .is_err()
        );
    }
}

mod mail {
    use super::*;
    use parla_server::inbound_mail::InboundMailConfig;

    pub async fn start_mail() -> TestServer {
        start_with(|c| {
            c.inbound_mail = Some(InboundMailConfig {
                domain: "mail.example.org".into(),
                secret: "relay-hand-off-".repeat(3),
                max_message_bytes: 1 << 20,
            });
        })
        .await
    }
}

#[tokio::test]
async fn an_email_address_follows_the_managers_and_list_posting_rules() {
    let srv = mail::start_mail().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a.create_channel("mail-ch", "channel", &[&b.user_id]).await;
    let body = json!({ "conversation": ch.id });
    for patch in [
        json!({ "posting": "managers" }),
        json!({ "posting": "list", "posting_users": [], "posting_groups": [] }),
    ] {
        a.patch_conv(&ch.id, &patch).await.expect(200);
        let e = b
            .post_json(&b.wpath("/email-addresses"), &body)
            .await
            .expect_error(403, ErrorCode::Forbidden);
        assert_eq!(e.error.detail["policy"], "post", "{patch}");
    }
    a.post_json(&a.wpath("/email-addresses"), &body)
        .await
        .expect(201);
    a.patch_conv(&ch.id, &json!({ "posting_users": [b.user_id] }))
        .await
        .expect(200);
    b.post_json(&b.wpath("/email-addresses"), &body)
        .await
        .expect(201);
}
