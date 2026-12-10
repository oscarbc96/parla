//! Bot platform surfaces (protocol 9.12): modals, home views and shortcuts;
//! modal fields and their values, view updates and the view stack, display
//! blocks in views, view actions, options loaded from the bot, and form fields.

use test_support as common;

use common::apps::start_images;
use common::auth::{clock, start, start_clocked, start_with};
use common::auto::*;
use common::blocks::{button, button_block, context, image_url, para, section};
use common::files_search::png;
use common::http::{Client, Events, TestServer};
use common::kept::texts;
use common::waits::{next_frame, none_of, until_some};
use common::wf::{make, manual};
use protocol::ErrorCode;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn modal() -> Value {
    json!({ "title": "Deploy", "submit_label": "Go", "callback": "deploy_form",
        "private_metadata": "pm-1", "fields": [
        { "name": "env", "label": "Environment", "type": "select", "required": true,
          "options": [{ "value": "prod", "label": "Prod" }, { "value": "dev", "label": "Dev" }] },
        { "name": "why", "label": "Why", "type": "long_text" } ] })
}

/// A bot with a command `deploy`, and a command invocation by `user`
/// answered with a modal. Returns what `user` was sent and the bot's socket.
async fn open_modal(
    srv: &TestServer,
    admin: &Client,
    user: &Client,
    conv: &str,
) -> (Client, Events, Events, Value) {
    let (_, bot) = full_bot(srv, admin, "deployer", Some(conv)).await;
    bot.wpost(
        "/commands",
        &json!({ "name": "deploy", "description": "d" }),
    )
    .await
    .expect(201);
    let mut bot_ev = bot.live().await;
    let mut user_ev = user.live().await;
    user.wpost(
        "/commands/deploy/invoke",
        &json!({ "conversation": conv, "text": "" }),
    )
    .await
    .expect(202);
    let inv = next_frame(&mut bot_ev, "command_invoked").await;
    let handle = inv["response"].as_str().unwrap().to_owned();
    bot.wpost(
        &format!("/responses/{handle}"),
        &json!({ "mode": "modal", "modal": modal() }),
    )
    .await
    .expect(200);
    let opened = next_frame(&mut user_ev, "form_opened").await;
    (bot, bot_ev, user_ev, opened)
}

#[tokio::test]
async fn a_modal_goes_to_the_invoker_with_a_single_use_handle_and_submission_reaches_the_bot() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let mut carol_ev = c.live().await;
    let (_bot, mut bot_ev, _bev, opened) = open_modal(&srv, &a, &b, &g.id).await;
    assert_eq!(opened["title"], "Deploy");
    assert_eq!(opened["submit_label"], "Go");
    assert_eq!(opened["source"]["kind"], "bot");
    assert_eq!(opened["fields"].as_array().unwrap().len(), 2);
    assert!(opened["expires"].is_u64());
    let handle = opened["form"].as_str().unwrap().to_owned();
    assert!(handle.len() >= 24);
    assert!(
        none_of(&mut carol_ev, "form_opened").await,
        "only the invoker"
    );
    // Bound to the invoker.
    let good = json!({ "values": { "env": "prod", "why": "friday" } });
    c.wpost(&format!("/forms/{handle}"), &good)
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.wpost(&format!("/forms/{handle}"), &good)
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Violations are per field.
    let r = b
        .wpost(
            &format!("/forms/{handle}"),
            &json!({ "values": { "env": "moon" } }),
        )
        .await;
    assert_eq!(r.status, 400);
    assert!(
        r.json()["error"]["detail"]["fields"]["env"].is_string(),
        "{}",
        r.json()
    );
    assert!(
        none_of(&mut bot_ev, "interaction").await,
        "nothing reached the bot"
    );
    b.wpost(&format!("/forms/{handle}"), &good)
        .await
        .expect(202);
    let i = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i["kind"], "modal_submit");
    assert_eq!(i["user"], json!(b.user_id));
    assert_eq!(i["values"]["env"], "prod");
    assert_eq!(i["form"]["callback"], "deploy_form");
    assert_eq!(i["form"]["private_metadata"], "pm-1");
    assert!(i["response"].is_string());
    // Single use.
    b.wpost(&format!("/forms/{handle}"), &good)
        .await
        .expect_error(410, ErrorCode::Gone);
}

#[tokio::test]
async fn the_bot_can_return_errors_per_field_and_the_form_reopens() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot, mut bot_ev, mut user_ev, opened) = open_modal(&srv, &a, &b, &g.id).await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    b.wpost(
        &format!("/forms/{handle}"),
        &json!({ "values": { "env": "dev" } }),
    )
    .await
    .expect(202);
    let resp = next_frame(&mut bot_ev, "interaction").await["response"]
        .as_str()
        .unwrap()
        .to_owned();
    bot.wpost(
        &format!("/responses/{resp}"),
        &json!({ "mode": "modal_errors", "errors": { "env": "dev is frozen" } }),
    )
    .await
    .expect(200);
    let e = next_frame(&mut user_ev, "form_errors").await;
    assert_ne!(e["form"], json!(handle), "a new single-use handle");
    assert_eq!(e["errors"]["env"], "dev is frozen");
    let again = e["form"].as_str().unwrap().to_owned();
    // The old handle is spent; the new one takes one more submission.
    b.wpost(
        &format!("/forms/{handle}"),
        &json!({ "values": { "env": "prod" } }),
    )
    .await
    .expect_error(410, ErrorCode::Gone);
    b.wpost(
        &format!("/forms/{again}"),
        &json!({ "values": { "env": "prod" } }),
    )
    .await
    .expect(202);
    assert_eq!(
        next_frame(&mut bot_ev, "interaction").await["values"]["env"],
        "prod"
    );
    // Errors for unknown fields are refused.
    let resp2 = bot
        .wpost(
            "/responses/nope",
            &json!({ "mode": "modal_errors", "errors": {} }),
        )
        .await;
    assert!(matches!(resp2.status, 404 | 400));
}

#[tokio::test]
async fn cancelling_tells_the_bot_and_an_expired_modal_is_gone() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_bot, mut bot_ev, _ue, opened) = open_modal(&srv, &a, &b, &g.id).await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    b.wdelete(&format!("/forms/{handle}")).await.expect(204);
    let i = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i["kind"], "modal_cancel");
    assert!(i.get("values").is_none());
    b.wpost(
        &format!("/forms/{handle}"),
        &json!({ "values": { "env": "dev" } }),
    )
    .await
    .expect_error(410, ErrorCode::Gone);
    // A second modal times out after ten minutes.
    let (_, bot2) = full_bot(&srv, &a, "second", Some(&g.id)).await;
    bot2.wpost("/commands", &json!({ "name": "again", "description": "d" }))
        .await
        .expect(201);
    let mut bev2 = bot2.live().await;
    let mut ue = b.live().await;
    b.wpost(
        "/commands/again/invoke",
        &json!({ "conversation": g.id, "text": "" }),
    )
    .await
    .expect(202);
    let h = next_frame(&mut bev2, "command_invoked").await["response"]
        .as_str()
        .unwrap()
        .to_owned();
    bot2.wpost(
        &format!("/responses/{h}"),
        &json!({ "mode": "modal", "modal": modal() }),
    )
    .await
    .expect(200);
    let f = next_frame(&mut ue, "form_opened").await["form"]
        .as_str()
        .unwrap()
        .to_owned();
    srv.advance(&clk, 601);
    b.wpost(
        &format!("/forms/{f}"),
        &json!({ "values": { "env": "dev" } }),
    )
    .await
    .expect_error(410, ErrorCode::Gone);
}

#[tokio::test]
async fn an_invalid_modal_description_is_refused() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "deployer", Some(&g.id)).await;
    bot.wpost(
        "/commands",
        &json!({ "name": "deploy", "description": "d" }),
    )
    .await
    .expect(201);
    let mut bot_ev = bot.live().await;
    b.wpost(
        "/commands/deploy/invoke",
        &json!({ "conversation": g.id, "text": "" }),
    )
    .await
    .expect(202);
    let h = next_frame(&mut bot_ev, "command_invoked").await["response"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut bad = vec![];
    for m in [
        json!({ "title": "", "fields": [] }),
        json!({ "title": "t", "fields": [] }),
        json!({ "title": "x".repeat(81), "fields": [{ "name": "a", "label": "A", "type": "short_text" }] }),
        json!({ "title": "t", "fields": [{ "name": "A b", "label": "A", "type": "short_text" }] }),
        json!({ "title": "t", "fields": [{ "name": "a", "label": "A", "type": "slider" }] }),
        json!({ "title": "t", "private_metadata": "x".repeat(2001),
                "fields": [{ "name": "a", "label": "A", "type": "short_text" }] }),
    ] {
        bad.push(
            bot.wpost(
                &format!("/responses/{h}"),
                &json!({ "mode": "modal", "modal": m }),
            )
            .await
            .status,
        );
    }
    assert!(bad.iter().all(|s| *s == 400), "{bad:?}");
}

// ---------------------------------------------------------------- home view

fn view(text: &str) -> Value {
    json!({ "content": { "blocks": [
        { "type": "paragraph", "inlines": [{ "type": "text", "text": text }] },
        { "type": "actions", "elements": [{ "type": "button", "id": "refresh", "label": "Refresh" }] } ] } })
}

#[tokio::test]
async fn a_bot_publishes_per_user_home_views_and_opening_one_notifies_it_with_a_rate_limit() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "homer", Some(&g.id)).await;
    let mut bot_ev = bot.live().await;
    // Nothing yet.
    b.wget(&format!("/bots/{bot_id}/home"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    bot.wput(&format!("/bots/{bot_id}/home"), &view("default"))
        .await
        .expect(204);
    bot.wput(
        &format!("/bots/{bot_id}/home/{}", b.user_id),
        &view("for bob"),
    )
    .await
    .expect(204);
    let mine = b.wget(&format!("/bots/{bot_id}/home")).await;
    mine.expect(200);
    assert_eq!(
        mine.json()["content"]["blocks"][0]["inlines"][0]["text"],
        "for bob"
    );
    let theirs = c.wget(&format!("/bots/{bot_id}/home")).await.json();
    assert_eq!(
        theirs["content"]["blocks"][0]["inlines"][0]["text"],
        "default"
    );
    // The bot was told, once for bob however often he opens it.
    for _ in 0..3 {
        b.wget(&format!("/bots/{bot_id}/home")).await.expect(200);
    }
    let frames = quiet_jsons(&mut bot_ev).await;
    let opened: Vec<_> = of_kind(&frames, "home_opened")
        .into_iter()
        .filter(|f| f["user"] == json!(b.user_id))
        .collect();
    assert_eq!(opened.len(), 1, "{frames:?}");
    // A person cannot publish, and neither can another bot.
    b.wput(&format!("/bots/{bot_id}/home"), &view("x"))
        .await
        .assert_status_in(&[403, 404]);
    let (_, other) = full_bot(&srv, &a, "other", None).await;
    other
        .wput(&format!("/bots/{bot_id}/home"), &view("x"))
        .await
        .assert_status_in(&[403, 404]);
    // Controls are validated like those of messages.
    let dup = json!({ "content": { "blocks": [{ "type": "actions", "elements": [
        { "type": "button", "id": "a", "label": "A" }, { "type": "button", "id": "a", "label": "B" }] }] } });
    bot.wput(&format!("/bots/{bot_id}/home"), &dup)
        .await
        .expect(400);
    // A click on a control reaches the bot with a response handle.
    b.wpost(&format!("/bots/{bot_id}/home/actions/refresh"), &json!({}))
        .await
        .expect(202);
    let i = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i["kind"], "home_action");
    assert_eq!(i["action"]["id"], "refresh");
    assert_eq!(i["user"], json!(b.user_id));
    b.wpost(&format!("/bots/{bot_id}/home/actions/nothing"), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

trait StatusIn {
    fn assert_status_in(&self, s: &[u16]);
}

impl StatusIn for common::http::Resp {
    fn assert_status_in(&self, s: &[u16]) {
        assert!(
            s.contains(&self.status),
            "{}: {}",
            self.status,
            String::from_utf8_lossy(&self.body)
        );
    }
}

// ---------------------------------------------------------------- shortcuts

#[tokio::test]
async fn shortcuts_are_registered_listed_and_invoked() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "shorty", Some(&g.id)).await;
    let mut bot_ev = bot.live().await;
    let mut bob_ev = b.live().await;
    bot.wpost("/shortcuts", &json!({ "id": "new-ticket", "kind": "global", "name": "New ticket", "description": "Opens one" }))
        .await
        .expect(201);
    bot.wpost(
        "/shortcuts",
        &json!({ "id": "to-ticket", "kind": "message", "name": "Make ticket" }),
    )
    .await
    .expect(201);
    bot.wpost(
        "/shortcuts",
        &json!({ "id": "new-ticket", "kind": "global", "name": "Dup" }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    for bad in [
        json!({ "id": "x", "kind": "weird", "name": "n" }),
        json!({ "id": "Bad Id", "kind": "global", "name": "n" }),
        json!({ "id": "x", "kind": "global", "name": "" }),
    ] {
        bot.wpost("/shortcuts", &bad).await.expect(400);
    }
    // A person cannot register one.
    assert!(matches!(
        b.wpost(
            "/shortcuts",
            &json!({ "id": "mine", "kind": "global", "name": "n" })
        )
        .await
        .status,
        400 | 403
    ));
    next_frame(&mut bob_ev, "shortcuts_changed").await;
    let list = b.wget("/shortcuts").await.json();
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["bot"], json!(bot_id));
    assert!(
        items
            .iter()
            .any(|i| i["kind"] == "message" && i["name"] == "Make ticket")
    );
    // A global shortcut.
    b.wpost(
        &format!("/shortcuts/{bot_id}/new-ticket/invoke"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect(202);
    let i = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i["kind"], "shortcut");
    assert_eq!(i["shortcut"], "new-ticket");
    assert_eq!(i["user"], json!(b.user_id));
    assert!(i["response"].is_string());
    // A message shortcut carries the message.
    let m = a.post(&g.id, "the bug is here").await;
    b.wpost(
        &format!("/shortcuts/{bot_id}/to-ticket/invoke"),
        &json!({ "conversation": g.id, "message_ts": m.ts }),
    )
    .await
    .expect(202);
    let i = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i["message"]["ts"], m.ts);
    assert_eq!(i["message"]["text"], "the bug is here");
    // A message shortcut needs a message.
    b.wpost(
        &format!("/shortcuts/{bot_id}/to-ticket/invoke"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect(400);
    // Removal.
    bot.wdelete(&format!("/shortcuts/{bot_id}/new-ticket"))
        .await
        .expect(204);
    assert_eq!(
        b.wget("/shortcuts").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    b.wpost(
        &format!("/shortcuts/{bot_id}/new-ticket/invoke"),
        &json!({}),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn a_message_shortcut_only_works_on_messages_the_invoker_can_read() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let p = a.create_channel("secret", "private", &[]).await;
    let (bot_id, bot) = full_bot(&srv, &a, "shorty", Some(&p.id)).await;
    bot.wpost(
        "/shortcuts",
        &json!({ "id": "peek", "kind": "message", "name": "Peek" }),
    )
    .await
    .expect(201);
    let m = a.post(&p.id, "classified").await;
    let mut bot_ev = bot.live().await;
    b.wpost(
        &format!("/shortcuts/{bot_id}/peek/invoke"),
        &json!({ "conversation": p.id, "message_ts": m.ts }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    assert!(none_of(&mut bot_ev, "interaction").await);
    // Alice can.
    a.wpost(
        &format!("/shortcuts/{bot_id}/peek/invoke"),
        &json!({ "conversation": p.id, "message_ts": m.ts }),
    )
    .await
    .expect(202);
    assert_eq!(
        next_frame(&mut bot_ev, "interaction").await["message"]["text"],
        "classified"
    );
}

#[tokio::test]
async fn deleting_a_bot_removes_its_shortcuts_and_home_views() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (bot_id, bot) = full_bot(&srv, &a, "gone", None).await;
    bot.wpost(
        "/shortcuts",
        &json!({ "id": "s", "kind": "global", "name": "S" }),
    )
    .await
    .expect(201);
    bot.wput(&format!("/bots/{bot_id}/home"), &view("hi"))
        .await
        .expect(204);
    a.wdelete(&format!("/bots/{bot_id}")).await.expect(204);
    assert!(
        b.wget("/shortcuts").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    b.wget(&format!("/bots/{bot_id}/home"))
        .await
        .assert_status_in(&[404]);
}

fn rich_modal() -> Value {
    json!({ "title": "Plan", "callback": "plan", "fields": [
        { "name": "when", "label": "When", "type": "time" },
        { "name": "where", "label": "Where", "type": "conversation" },
        { "name": "wheres", "label": "Wheres", "type": "multi_conversation" },
        { "name": "who", "label": "Who", "type": "multi_person", "max_selected": 2 },
        { "name": "size", "label": "Size", "type": "radio_buttons",
          "options": [{ "value": "s", "label": "S" }, { "value": "l", "label": "L" }] },
        { "name": "extras", "label": "Extras", "type": "checkboxes", "initial": ["a"],
          "options": [{ "value": "a", "label": "A" }, { "value": "b", "label": "B" }] }
    ] })
}

/// A bot with a command `plan`; `user` invokes it and the bot answers with
/// `modal`. Returns the bot, its socket, the user's socket and `form_opened`.
async fn open_with(
    srv: &TestServer,
    admin: &Client,
    user: &Client,
    conv: &str,
    modal: Value,
) -> (Client, Events, Events, Value) {
    let (_, bot) = full_bot(srv, admin, "planner", Some(conv)).await;
    bot.wpost("/commands", &json!({ "name": "plan", "description": "d" }))
        .await
        .expect(201);
    let mut bot_ev = bot.live().await;
    let mut user_ev = user.live().await;
    user.wpost(
        "/commands/plan/invoke",
        &json!({ "conversation": conv, "text": "" }),
    )
    .await
    .expect(202);
    let inv = next_frame(&mut bot_ev, "command_invoked").await;
    let handle = inv["response"].as_str().unwrap().to_owned();
    let r = bot
        .wpost(
            &format!("/responses/{handle}"),
            &json!({ "mode": "modal", "modal": modal }),
        )
        .await;
    r.expect(200);
    assert!(r.json()["view"].is_string() && r.json()["hash"].is_string());
    let opened = next_frame(&mut user_ev, "form_opened").await;
    assert_eq!(opened["view"], r.json()["view"]);
    assert_eq!(opened["hash"], r.json()["hash"]);
    (bot, bot_ev, user_ev, opened)
}

#[tokio::test]
async fn modal_fields_take_the_new_kinds_and_check_values() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let hush = a.create_channel("hush", "private", &[]).await;
    let (_bot, mut bot_ev, _ue, opened) = open_with(&srv, &a, &b, &g.id, rich_modal()).await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    let url = format!("/forms/{handle}");
    let ok = json!({ "when": "07:05", "where": g.id, "wheres": [g.id], "who": [a.user_id],
        "size": "l", "extras": ["a", "b"] });
    let with = |k: &str, v: Value| {
        let mut m = ok.clone();
        m[k] = v;
        json!({ "values": m })
    };
    for (field, bad) in [
        ("when", json!("25:00")),
        ("where", json!(hush.id)),
        ("where", json!("c_missing")),
        ("wheres", json!([g.id, hush.id])),
        ("who", json!([a.user_id, b.user_id, "u_nobody"])),
        ("who", json!(["u_nobody"])),
        ("size", json!("xl")),
        ("extras", json!(["a", "zzz"])),
        ("extras", json!("a")),
    ] {
        let r = b.wpost(&url, &with(field, bad.clone())).await;
        assert_eq!(r.status, 400, "{field} {bad}");
        assert!(
            r.json()["error"]["detail"]["fields"][field].is_string(),
            "{field}: {}",
            r.json()
        );
    }
    assert!(none_of(&mut bot_ev, "interaction").await);
    b.wpost(&url, &json!({ "values": ok })).await.expect(202);
    let i = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i["kind"], "modal_submit");
    assert_eq!(i["values"]["size"], "l");
    assert_eq!(i["values"]["extras"], json!(["a", "b"]));
    assert_eq!(i["values"]["when"], "07:05");
}

#[tokio::test]
async fn modal_descriptions_refuse_what_the_product_does_not_allow() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot, mut bot_ev, _ue, _o) = open_with(&srv, &a, &b, &g.id, rich_modal()).await;
    let many = |n: usize| {
        json!(
            (0..n)
                .map(|i| json!({ "value": format!("v{i}"), "label": format!("L{i}") }))
                .collect::<Vec<_>>()
        )
    };
    let bad_fields: Vec<(&str, Value)> = vec![
        (
            "overflow is for messages",
            json!({ "name": "o", "label": "O", "type": "overflow", "options": many(3) }),
        ),
        (
            "eleven radio options",
            json!({ "name": "o", "label": "O", "type": "radio_buttons", "options": many(11) }),
        ),
        (
            "eleven checkbox options",
            json!({ "name": "o", "label": "O", "type": "checkboxes", "options": many(11) }),
        ),
        (
            "radio without options",
            json!({ "name": "o", "label": "O", "type": "radio_buttons" }),
        ),
        (
            "initial not offered",
            json!({ "name": "o", "label": "O", "type": "radio_buttons", "options": many(2), "initial": "q" }),
        ),
        (
            "bad initial time",
            json!({ "name": "o", "label": "O", "type": "time", "initial": "7pm" }),
        ),
        (
            "max_selected on a single",
            json!({ "name": "o", "label": "O", "type": "person", "max_selected": 2 }),
        ),
        (
            "options on a time",
            json!({ "name": "o", "label": "O", "type": "time", "options": many(2) }),
        ),
    ];
    // Refused descriptions do not use up the handle: ask the command once.
    b.wpost(
        "/commands/plan/invoke",
        &json!({ "conversation": g.id, "text": "" }),
    )
    .await
    .expect(202);
    let inv = next_frame(&mut bot_ev, "command_invoked").await;
    let handle = inv["response"].as_str().unwrap().to_owned();
    for (name, field) in bad_fields {
        let r = bot
            .wpost(
                &format!("/responses/{handle}"),
                &json!({ "mode": "modal", "modal": { "title": "T", "fields": [field] } }),
            )
            .await;
        assert_eq!(
            r.status,
            400,
            "{name}: {}",
            String::from_utf8_lossy(&r.body)
        );
        if name.starts_with("overflow") {
            assert!(
                r.json()["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("overflow"),
                "{}",
                r.json()
            );
        }
    }
}

fn simple(title: &str, label: &str) -> Value {
    json!({ "title": title, "callback": "cb", "private_metadata": "pm", "fields": [
        { "name": "note", "label": label, "type": "short_text", "required": true } ] })
}

#[tokio::test]
async fn a_bot_replaces_a_view_by_id_and_a_stale_hash_is_a_conflict() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot, mut bot_ev, mut user_ev, opened) =
        open_with(&srv, &a, &b, &g.id, simple("One", "First")).await;
    let view = opened["view"].as_str().unwrap().to_owned();
    let hash0 = opened["hash"].as_str().unwrap().to_owned();
    let handle = opened["form"].as_str().unwrap().to_owned();
    assert_eq!(opened["depth"], 1);

    let up = bot
        .wput(
            &format!("/views/{view}"),
            &json!({ "hash": hash0, "modal": simple("Two", "Second") }),
        )
        .await;
    up.expect(200);
    let hash1 = up.json()["hash"].as_str().unwrap().to_owned();
    assert_ne!(hash1, hash0);
    assert_eq!(up.json()["view"], json!(view));
    let ev = next_frame(&mut user_ev, "form_updated").await;
    assert_eq!(ev["view"], json!(view));
    assert!(
        ev["form"].is_null(),
        "an open view keeps its handle, so none is sent"
    );
    assert_eq!(ev["title"], "Two");
    assert_eq!(ev["fields"][0]["label"], "Second");
    assert_eq!(ev["hash"], json!(hash1));
    assert_eq!(ev["depth"], 1);

    // The old hash lost the race.
    bot.wput(
        &format!("/views/{view}"),
        &json!({ "hash": hash0, "modal": simple("Three", "Third") }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    // Without a hash the replacement is unconditional.
    let up2 = bot
        .wput(
            &format!("/views/{view}"),
            &json!({ "modal": json!({ "title": "Three", "fields": [
                { "name": "other", "label": "Other", "type": "short_text" } ] }) }),
        )
        .await;
    up2.expect(200);
    // An invalid description is refused and changes nothing.
    bot.wput(
        &format!("/views/{view}"),
        &json!({ "modal": { "title": "" } }),
    )
    .await
    .expect(400);
    // The submission is validated by the new fields.
    b.wpost(
        &format!("/forms/{handle}"),
        &json!({ "values": { "note": "x" } }),
    )
    .await
    .expect(400);
    b.wpost(
        &format!("/forms/{handle}"),
        &json!({ "values": { "other": "x" } }),
    )
    .await
    .expect(202);
    let i = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i["form"]["view"], json!(view));
    assert_eq!(i["form"]["hash"], up2.json()["hash"]);
    assert_eq!(i["values"]["other"], "x");
    // An unknown view, and one that is not the caller's, are 404.
    bot.wput("/views/vw_missing", &json!({ "modal": simple("T", "L") }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let (_, other) = full_bot(&srv, &a, "other", Some(&g.id)).await;
    other
        .wput(
            &format!("/views/{view}"),
            &json!({ "modal": simple("T", "L") }),
        )
        .await
        .expect_error(404, ErrorCode::NotFound);
    // A person never calls the bot side.
    b.wput(
        &format!("/views/{view}"),
        &json!({ "modal": simple("T", "L") }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn the_answer_to_a_submission_can_update_or_push() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot, mut bot_ev, mut user_ev, opened) =
        open_with(&srv, &a, &b, &g.id, simple("One", "First")).await;
    let view = opened["view"].as_str().unwrap().to_owned();
    let handle = opened["form"].as_str().unwrap().to_owned();
    b.wpost(
        &format!("/forms/{handle}"),
        &json!({ "values": { "note": "x" } }),
    )
    .await
    .expect(202);
    let sub = next_frame(&mut bot_ev, "interaction").await;
    let resp = sub["response"].as_str().unwrap().to_owned();
    // Push a second view on top of the submitted one.
    let p = bot
        .wpost(
            &format!("/responses/{resp}"),
            &json!({ "mode": "modal_push", "view": view, "modal": simple("Second", "Next") }),
        )
        .await;
    p.expect(200);
    let pushed = next_frame(&mut user_ev, "form_opened").await;
    assert_eq!(pushed["depth"], 2);
    assert_eq!(pushed["title"], "Second");
    assert_eq!(pushed["view"], p.json()["view"]);
    assert_ne!(pushed["view"], json!(view));
    // The same answer replaces the submitted view by id with `modal_update`.
    let sub2_handle = pushed["form"].as_str().unwrap().to_owned();
    b.wpost(
        &format!("/forms/{sub2_handle}"),
        &json!({ "values": { "note": "y" } }),
    )
    .await
    .expect(202);
    let sub2 = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(sub2["form"]["depth"], 2);
    let resp2 = sub2["response"].as_str().unwrap().to_owned();
    bot.wpost(
        &format!("/responses/{resp2}"),
        &json!({ "mode": "modal_update", "view": pushed["view"], "modal": simple("Second again", "Redo") }),
    )
    .await
    .expect(200);
    let upd = next_frame(&mut user_ev, "form_updated").await;
    assert_eq!(upd["view"], pushed["view"]);
    assert_eq!(upd["title"], "Second again");
    assert_eq!(upd["depth"], 2);
}

async fn push(bot: &Client, view: &str, title: &str) -> common::http::Resp {
    bot.wpost(
        &format!("/views/{view}/push"),
        &json!({ "modal": simple(title, "L") }),
    )
    .await
}

#[tokio::test]
async fn push_makes_a_stack_of_at_most_three_and_closing_pops() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot, mut bot_ev, mut user_ev, root) =
        open_with(&srv, &a, &b, &g.id, simple("Root", "R")).await;
    let root_view = root["view"].as_str().unwrap().to_owned();
    let root_handle = root["form"].as_str().unwrap().to_owned();

    let r2 = push(&bot, &root_view, "Two").await;
    r2.expect(200);
    let two = next_frame(&mut user_ev, "form_opened").await;
    assert_eq!(
        (two["depth"].as_u64(), two["title"].as_str()),
        (Some(2), Some("Two"))
    );
    let two_view = r2.json()["view"].as_str().unwrap().to_owned();
    let two_handle = two["form"].as_str().unwrap().to_owned();
    let r3 = push(&bot, &two_view, "Three").await;
    r3.expect(200);
    let three = next_frame(&mut user_ev, "form_opened").await;
    assert_eq!(three["depth"], 3);
    let three_view = r3.json()["view"].as_str().unwrap().to_owned();
    let three_handle = three["form"].as_str().unwrap().to_owned();
    // A fourth is refused; pushing under the top is a conflict too.
    push(&bot, &three_view, "Four")
        .await
        .expect_error(409, ErrorCode::Conflict);
    push(&bot, &root_view, "Elsewhere")
        .await
        .expect_error(409, ErrorCode::Conflict);
    // A person cannot push, and a stranger's view is 404.
    b.wpost(
        &format!("/views/{root_view}/push"),
        &json!({ "modal": simple("x", "y") }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);

    // Only the top view submits.
    b.wpost(
        &format!("/forms/{two_handle}"),
        &json!({ "values": { "note": "x" } }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);

    // Closing the top pops it: the bot hears which view closed.
    b.wdelete(&format!("/forms/{three_handle}"))
        .await
        .expect(204);
    let c = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(c["kind"], "modal_cancel");
    assert_eq!(c["form"]["view"], json!(three_view));
    assert_eq!(c["form"]["depth"], 3);
    let closed = next_frame(&mut user_ev, "form_closed").await;
    assert_eq!(closed["view"], json!(three_view));
    assert_eq!(closed["reason"], "cancelled");
    // The slot is free again.
    let again = push(&bot, &two_view, "Three again").await;
    again.expect(200);
    let t2 = next_frame(&mut user_ev, "form_opened").await;
    assert_eq!(t2["depth"], 3);
    // The popped view's handle is spent.
    b.wpost(
        &format!("/forms/{three_handle}"),
        &json!({ "values": { "note": "x" } }),
    )
    .await
    .expect_error(410, ErrorCode::Gone);

    // Closing the root closes everything above it.
    b.wdelete(&format!("/forms/{root_handle}"))
        .await
        .expect(204);
    let c = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(c["form"]["view"], json!(root_view));
    let mut cleared: Vec<String> = c["form"]["cleared"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    cleared.sort();
    let mut want = vec![
        two_view.clone(),
        again.json()["view"].as_str().unwrap().to_owned(),
    ];
    want.sort();
    assert_eq!(cleared, want);
    b.wpost(
        &format!("/forms/{two_handle}"),
        &json!({ "values": { "note": "x" } }),
    )
    .await
    .expect_error(410, ErrorCode::Gone);
    // A closed view cannot be updated or pushed on.
    bot.wput(
        &format!("/views/{root_view}"),
        &json!({ "modal": simple("a", "b") }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    push(&bot, &root_view, "late")
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn views_of_two_people_never_mix() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let mut carol_ev = c.live().await;
    let (bot, _be, _ue, opened) = open_with(&srv, &a, &b, &g.id, simple("One", "L")).await;
    let view = opened["view"].as_str().unwrap().to_owned();
    bot.wput(
        &format!("/views/{view}"),
        &json!({ "modal": simple("Two", "L") }),
    )
    .await
    .expect(200);
    bot.wpost(
        &format!("/views/{view}/push"),
        &json!({ "modal": simple("Deeper", "L") }),
    )
    .await
    .expect(200);
    assert!(none_of(&mut carol_ev, "form_updated").await);
    // Another person's handle is 404 for the update flow too.
    let h = opened["form"].as_str().unwrap();
    c.wdelete(&format!("/forms/{h}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

/// A bot with a command `plan`; `user` invokes it and the bot answers with
/// `modal`. Returns the bot, its socket, the user's socket and `form_opened`.
async fn open_view(
    srv: &TestServer,
    admin: &Client,
    user: &Client,
    conv: &str,
    modal: Value,
) -> (Client, Events, Events, Value) {
    let (_, bot) = full_bot(srv, admin, "planner", Some(conv)).await;
    bot.wpost("/commands", &json!({ "name": "plan", "description": "d" }))
        .await
        .expect(201);
    let mut bot_ev = bot.live().await;
    let mut user_ev = user.live().await;
    user.wpost(
        "/commands/plan/invoke",
        &json!({ "conversation": conv, "text": "" }),
    )
    .await
    .expect(202);
    let inv = next_frame(&mut bot_ev, "command_invoked").await;
    let handle = inv["response"].as_str().unwrap().to_owned();
    let r = bot
        .wpost(
            &format!("/responses/{handle}"),
            &json!({ "mode": "modal", "modal": modal }),
        )
        .await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let opened = next_frame(&mut user_ev, "form_opened").await;
    (bot, bot_ev, user_ev, opened)
}

fn view_blocks() -> Vec<Value> {
    vec![
        section(),
        json!({ "type": "divider" }),
        context(),
        image_url(),
        json!({ "type": "actions", "elements": [
            button("go"),
            { "type": "select", "id": "env", "options": [
                { "value": "prod", "label": "Prod" }, { "value": "dev", "label": "Dev" }] },
            { "type": "multi_select", "id": "many", "options": [
                { "value": "a", "label": "A" }, { "value": "b", "label": "B" }] }] }),
    ]
}

fn modal_with_blocks(blocks: Vec<Value>) -> Value {
    json!({ "title": "Plan", "callback": "plan_cb", "private_metadata": "pm-1",
            "fields": [{ "name": "why", "label": "Why", "type": "long_text" }], "blocks": blocks })
}

#[tokio::test]
async fn a_modal_view_carries_display_blocks_and_controls() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot, _bev, mut uev, opened) =
        open_view(&srv, &a, &b, &g.id, modal_with_blocks(view_blocks())).await;
    assert_eq!(opened["blocks"], json!(view_blocks()), "{opened}");
    assert_eq!(opened["blocks"][0]["type"], "section");
    // An update replaces the blocks and the event carries them.
    let r = bot
        .put_json(
            &bot.wpath(&format!("/views/{}", opened["view"].as_str().unwrap())),
            &json!({ "hash": opened["hash"], "modal": modal_with_blocks(vec![json!({ "type": "divider" })]) }),
        )
        .await;
    r.expect(200);
    let upd = next_frame(&mut uev, "form_updated").await;
    assert_eq!(upd["blocks"], json!([{ "type": "divider" }]));
    // A view of display blocks only needs no fields.
    let only = json!({ "title": "Info", "blocks": [section()] });
    bot.put_json(
        &bot.wpath(&format!("/views/{}", opened["view"].as_str().unwrap())),
        &json!({ "hash": r.json()["hash"], "modal": only }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn view_blocks_are_validated_and_limited() {
    // A test clock: a response handle lives 30 seconds of the server's clock,
    // so a stalled machine must not expire the handles this test opens.
    let srv = start_clocked(clock(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot, mut bot_ev, _u, _opened) =
        open_view(&srv, &a, &b, &g.id, modal_with_blocks(view_blocks())).await;
    let bad: Vec<(&str, Value)> = vec![
        ("paragraph", json!([para("x")])),
        ("unknown", json!([{ "type": "toggle" }])),
        ("not a list", json!("x")),
        (
            "fifty-one blocks",
            json!(
                (0..51)
                    .map(|_| json!({ "type": "divider" }))
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "duplicate ids",
            json!([button_block("d"), button_block("d")]),
        ),
        (
            "bad image",
            json!([{ "type": "image", "url": "javascript:x" }]),
        ),
        ("no fields no blocks", json!([])),
    ];
    for (name, blocks) in bad {
        // Open a fresh handle each time.
        b.wpost(
            "/commands/plan/invoke",
            &json!({ "conversation": g.id, "text": "" }),
        )
        .await
        .expect(202);
        let inv = next_frame(&mut bot_ev, "command_invoked").await;
        let handle = inv["response"].as_str().unwrap().to_owned();
        let mut m = modal_with_blocks(vec![]);
        m["blocks"] = blocks;
        if name == "no fields no blocks" {
            m["fields"] = json!([]);
        }
        let r = bot
            .wpost(
                &format!("/responses/{handle}"),
                &json!({ "mode": "modal", "modal": m }),
            )
            .await;
        assert_eq!(
            r.status,
            400,
            "{name}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
}

#[tokio::test]
async fn a_view_action_reaches_the_bot_with_the_view_and_its_hash() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let (bot, mut bot_ev, _u, opened) =
        open_view(&srv, &a, &b, &g.id, modal_with_blocks(view_blocks())).await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    let url = |id: &str| format!("/forms/{handle}/actions/{id}");
    let hash = opened["hash"].clone();

    let r = b.wpost(&url("go"), &json!({ "hash": hash })).await;
    r.expect(202);
    let i = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i["kind"], "view_action");
    assert_eq!(i["user"], b.user_id.as_str());
    assert_eq!(i["interaction"], r.json()["interaction"]);
    assert_eq!(i["action"]["id"], "go");
    assert_eq!(i["action"]["kind"], "button");
    assert_eq!(i["action"]["value"], "v");
    assert_eq!(i["form"]["view"], opened["view"]);
    assert_eq!(i["form"]["hash"], hash);
    assert_eq!(i["form"]["callback"], "plan_cb");
    assert_eq!(i["form"]["private_metadata"], "pm-1");
    assert!(i["response"].as_str().is_some());

    // The accessory button of a section works as well; selects are checked.
    b.wpost(&url("acc"), &json!({ "hash": hash }))
        .await
        .expect(202);
    assert_eq!(
        next_frame(&mut bot_ev, "interaction").await["action"]["id"],
        "acc"
    );
    b.wpost(&url("env"), &json!({ "hash": hash, "value": "dev" }))
        .await
        .expect(202);
    assert_eq!(
        next_frame(&mut bot_ev, "interaction").await["action"]["value"],
        "dev"
    );
    b.wpost(&url("many"), &json!({ "hash": hash, "values": ["a", "b"] }))
        .await
        .expect(202);
    assert_eq!(
        next_frame(&mut bot_ev, "interaction").await["action"]["values"],
        json!(["a", "b"])
    );
    for bad in [
        ("env", json!({ "hash": hash, "value": "nope" })),
        ("env", json!({ "hash": hash })),
        ("many", json!({ "hash": hash, "values": ["z"] })),
    ] {
        b.wpost(&url(bad.0), &bad.1).await.expect(400);
    }
    // Unknown control; and no hash is a refusal, not a free pass.
    b.wpost(&url("zzz"), &json!({ "hash": hash }))
        .await
        .expect(404);
    b.wpost(&url("go"), &json!({})).await.expect(400);
    // Only the member the view was opened for may act.
    c.wpost(&url("go"), &json!({ "hash": hash }))
        .await
        .expect(404);
    a.wpost(&url("go"), &json!({ "hash": hash }))
        .await
        .expect(404);
    assert!(none_of(&mut bot_ev, "interaction").await);

    // A stale hash is a conflict; the new one works.
    b.wpost(&url("go"), &json!({ "hash": "stale" }))
        .await
        .expect_error(409, ErrorCode::Conflict);
    let upd = bot
        .put_json(
            &bot.wpath(&format!("/views/{}", opened["view"].as_str().unwrap())),
            &json!({ "hash": hash, "modal": modal_with_blocks(view_blocks()) }),
        )
        .await;
    upd.expect(200);
    b.wpost(&url("go"), &json!({ "hash": hash }))
        .await
        .expect_error(409, ErrorCode::Conflict);
    b.wpost(&url("go"), &json!({ "hash": upd.json()["hash"] }))
        .await
        .expect(202);
    let i2 = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i2["form"]["hash"], upd.json()["hash"]);
    // A closed view takes no more actions.
    b.delete(&b.wpath(&format!("/forms/{handle}")))
        .await
        .expect(204);
    b.wpost(&url("go"), &json!({ "hash": upd.json()["hash"] }))
        .await
        .expect(410);
}

#[tokio::test]
async fn view_actions_are_rate_limited_per_member() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_bot, _bev, _u, opened) =
        open_view(&srv, &a, &b, &g.id, modal_with_blocks(view_blocks())).await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    let mut limited = 0;
    for _ in 0..14 {
        let r = b
            .wpost(
                &format!("/forms/{handle}/actions/go"),
                &json!({ "hash": opened["hash"] }),
            )
            .await;
        if r.status == 429 {
            limited += 1;
        } else {
            assert_eq!(r.status, 202);
        }
    }
    assert!(limited > 0, "never limited");
}

fn query_view() -> Value {
    modal_with_blocks(vec![json!({ "type": "actions", "elements": [
        { "type": "select", "id": "pick", "placeholder": "Find", "options_query": { "min_length": 2 } },
        { "type": "multi_select", "id": "pickmany", "options_query": {} },
        button("go")] })])
}

fn opts_of(n: usize, label_len: usize) -> Value {
    json!(
        (0..n)
            .map(|i| json!({ "value": format!("v{i}"), "label": "L".repeat(label_len) }))
            .collect::<Vec<_>>()
    )
}

async fn options_setup(
    answer: impl Fn(&Hit) -> Answer + Send + Sync + 'static,
    delay: Duration,
) -> (TestServer, Receiver, Client, Client, Client, Value, String) {
    options_setup_on(None, answer, delay).await
}

/// [`options_setup`] on the test clock when `clk` is given.
async fn options_setup_on(
    clk: Option<Arc<parla_server::store::ManualClock>>,
    answer: impl Fn(&Hit) -> Answer + Send + Sync + 'static,
    delay: Duration,
) -> (TestServer, Receiver, Client, Client, Client, Value, String) {
    let rx = start_receiver_slow(delay, answer).await;
    let srv = match clk {
        Some(clk) => start_clocked(clk, allow_receiver(&rx)).await,
        None => start_with(allow_receiver(&rx)).await,
    };
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot, _bev, _u, opened) = open_view(&srv, &a, &b, &g.id, query_view()).await;
    // The bot's registered interaction endpoint.
    let sub = bot
        .wpost(
            "/subscriptions",
            &json!({ "url": rx.url("/hook"), "events": ["interaction"] }),
        )
        .await;
    sub.expect(201);
    let secret = sub.json()["secret"].as_str().unwrap().to_owned();
    (srv, rx, a, b, bot, opened, secret)
}

#[tokio::test]
async fn options_come_from_the_bots_endpoint_signed() {
    let (_srv, rx, _a, b, _bot, opened, secret) = options_setup(
        |h| {
            let q = h.json()["data"]["query"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            Answer::json(&json!({ "options": [
                { "value": format!("{q}-1"), "label": format!("{q} one"), "description": "d" },
                { "value": format!("{q}-2"), "label": format!("{q} two") }] }))
        },
        Duration::ZERO,
    )
    .await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    let r = b
        .wpost(
            &format!("/forms/{handle}/options"),
            &json!({ "action": "pick", "query": "al", "hash": opened["hash"] }),
        )
        .await;
    r.expect(200);
    let j = r.json();
    assert_eq!(j["options"][0]["value"], "al-1");
    assert_eq!(j["options"][1]["label"], "al two");
    assert!(j.get("error").is_none() || j["error"].is_null());
    let hits = rx.wait_deliveries(1).await;
    let hit = &hits[0];
    assert!(verify(&secret, hit, srv_now()), "signature");
    let body = hit.json();
    assert_eq!(body["type"], "interaction");
    assert_eq!(body["data"]["kind"], "options_query");
    assert_eq!(body["data"]["query"], "al");
    assert_eq!(body["data"]["user"], b.user_id.as_str());
    assert_eq!(body["data"]["action"]["id"], "pick");
    assert_eq!(body["data"]["form"]["view"], opened["view"]);
    assert_eq!(body["data"]["form"]["hash"], opened["hash"]);
    assert_eq!(hit.header("x-parla-event"), Some("interaction"));
    // The multi select takes a one character query (its default).
    b.wpost(
        &format!("/forms/{handle}/options"),
        &json!({ "action": "pickmany", "query": "z", "hash": opened["hash"] }),
    )
    .await
    .expect(200);
}

fn srv_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[tokio::test]
async fn an_options_query_is_checked_before_the_bot_is_asked() {
    let (_srv, rx, a, b, _bot, opened, _s) =
        options_setup(|_| Answer::json(&json!({ "options": [] })), Duration::ZERO).await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    let url = format!("/forms/{handle}/options");
    let h = opened["hash"].clone();
    for bad in [
        json!({ "action": "pick", "query": "", "hash": h }),
        json!({ "action": "pick", "query": "a", "hash": h }),
        json!({ "action": "pick", "query": "x".repeat(201), "hash": h }),
        json!({ "action": "pick", "hash": h }),
        json!({ "query": "abc", "hash": h }),
        json!({ "action": "go", "query": "abc", "hash": h }),
    ] {
        let r = b.wpost(&url, &bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", String::from_utf8_lossy(&r.body));
    }
    b.wpost(
        &url,
        &json!({ "action": "nope", "query": "abc", "hash": h }),
    )
    .await
    .expect(404);
    b.wpost(
        &url,
        &json!({ "action": "pick", "query": "abc", "hash": "stale" }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    // Another member cannot use the view as a lookup.
    a.wpost(
        &url,
        &json!({ "action": "pick", "query": "abc", "hash": h }),
    )
    .await
    .expect(404);
    assert!(rx.deliveries().is_empty());
}

#[tokio::test]
async fn options_are_capped_and_a_bad_answer_is_an_empty_list_with_a_code() {
    let (_srv, _rx, _a, b, _bot, opened, _s) = options_setup(
        |h| {
            let q = h.json()["data"]["query"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            match q.as_str() {
                "many" => Answer::json(&json!({ "options": opts_of(150, 10) })),
                "long" => Answer::json(&json!({ "options": opts_of(2, 76) })),
                "edge" => Answer::json(&json!({ "options": opts_of(100, 75) })),
                "junk" => Answer::json(&json!({ "nothing": true })),
                "dup" => Answer::json(&json!({ "options": [
                    { "value": "x", "label": "a" }, { "value": "x", "label": "b" }] })),
                "fail" => Answer::status(500),
                _ => Answer::json(&json!({ "options": [] })),
            }
        },
        Duration::ZERO,
    )
    .await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    let hash = opened["hash"].clone();
    let ask = |q: &str| {
        let hash = hash.clone();
        let b = b.clone();
        let url = format!("/forms/{handle}/options");
        let q = q.to_owned();
        async move {
            b.wpost(&url, &json!({ "action": "pick", "query": q, "hash": hash }))
                .await
        }
    };
    let many = ask("many").await;
    many.expect(200);
    assert_eq!(many.json()["options"].as_array().unwrap().len(), 100);
    assert_eq!(
        ask("edge").await.json()["options"]
            .as_array()
            .unwrap()
            .len(),
        100
    );
    for (q, code) in [
        ("long", "invalid_response"),
        ("junk", "invalid_response"),
        ("dup", "invalid_response"),
        ("fail", "unavailable"),
    ] {
        let r = ask(q).await;
        r.expect(200);
        assert_eq!(r.json()["options"], json!([]), "{q}");
        assert_eq!(r.json()["error"], code, "{q}");
    }
}

#[tokio::test]
async fn a_slow_bot_gives_a_timeout_not_a_hang() {
    let (_srv, _rx, _a, b, _bot, opened, _s) = options_setup(
        |_| Answer::json(&json!({ "options": opts_of(1, 5) })),
        Duration::from_secs(6),
    )
    .await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    let t = Instant::now();
    let r = b
        .wpost(
            &format!("/forms/{handle}/options"),
            &json!({ "action": "pick", "query": "slow", "hash": opened["hash"] }),
        )
        .await;
    let took = t.elapsed();
    r.expect(200);
    assert_eq!(r.json()["options"], json!([]));
    assert_eq!(r.json()["error"], "timeout");
    assert!(took >= Duration::from_millis(2500), "{took:?}");
    assert!(took < Duration::from_millis(5000), "{took:?}");
}

#[tokio::test]
async fn a_bot_without_an_endpoint_or_on_a_blocked_address_gives_an_empty_list() {
    // No subscription for `interaction`.
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot, _bev, _u, opened) = open_view(&srv, &a, &b, &g.id, query_view()).await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    let url = format!("/forms/{handle}/options");
    let r = b
        .wpost(
            &url,
            &json!({ "action": "pick", "query": "abc", "hash": opened["hash"] }),
        )
        .await;
    r.expect(200);
    assert_eq!(r.json()["options"], json!([]));
    assert_eq!(r.json()["error"], "unavailable");
    // A subscription to another event is not an interaction endpoint.
    bot.wpost(
        "/subscriptions",
        &json!({ "url": "https://127.0.0.1:1/x", "events": ["message_posted"] }),
    )
    .await;
    let r = b
        .wpost(
            &url,
            &json!({ "action": "pick", "query": "abc", "hash": opened["hash"] }),
        )
        .await;
    assert_eq!(r.json()["error"], "unavailable");
}

#[tokio::test]
async fn options_queries_are_rate_limited_per_member() {
    // On the test clock: with real time, 25 requests on a loaded machine
    // take long enough for the bucket (10, then 5 a second) to refill.
    let (_srv, _rx, _a, b, _bot, opened, _s) = options_setup_on(
        Some(clock()),
        |_| Answer::json(&json!({ "options": [] })),
        Duration::ZERO,
    )
    .await;
    let handle = opened["form"].as_str().unwrap().to_owned();
    let mut limited = 0;
    for _ in 0..25 {
        let r = b
            .wpost(
                &format!("/forms/{handle}/options"),
                &json!({ "action": "pick", "query": "abc", "hash": opened["hash"] }),
            )
            .await;
        if r.status == 429 {
            limited += 1;
        } else {
            assert_eq!(r.status, 200);
        }
    }
    assert!(limited > 0, "never limited");
    // The burst of 10 passes, the rest is limited while the clock stands.
    assert_eq!(limited, 15);
}

#[tokio::test]
async fn options_query_is_checked_in_a_view() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_bot, mut bot_ev, _u, _opened) = open_view(&srv, &a, &b, &g.id, query_view()).await;
    let bot = _bot;
    let cases = [
        (json!({ "min_length": 0 }), false),
        (json!({ "min_length": 11 }), false),
        (json!({ "min_length": "2" }), false),
        (json!({ "min_length": 10 }), true),
        (json!({ "colour": 1 }), false),
        (json!("yes"), false),
    ];
    for (q, ok) in cases {
        b.wpost(
            "/commands/plan/invoke",
            &json!({ "conversation": g.id, "text": "" }),
        )
        .await
        .expect(202);
        let inv = next_frame(&mut bot_ev, "command_invoked").await;
        let handle = inv["response"].as_str().unwrap().to_owned();
        let m = modal_with_blocks(vec![json!({ "type": "actions", "elements": [
            { "type": "select", "id": "s", "options_query": q }] })]);
        let r = bot
            .wpost(
                &format!("/responses/{handle}"),
                &json!({ "mode": "modal", "modal": m }),
            )
            .await;
        assert_eq!(r.status, if ok { 200 } else { 400 }, "{q}");
    }
}

#[tokio::test]
async fn the_image_of_a_view_is_served_to_its_person_only() {
    let (port, hits) = start_images().await;
    let srv = start_with(move |c| {
        c.previews.allow_hosts = vec!["127.0.0.1".into()];
        c.previews.allow_ports = vec![port];
    })
    .await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let blocks = vec![json!({ "type": "image", "url": format!("http://127.0.0.1:{port}/v.png") })];
    let (_bot, _bev, _u, opened) = open_view(&srv, &a, &b, &g.id, modal_with_blocks(blocks)).await;
    let handle = opened["form"].as_str().unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    let r = b.wget(&format!("/forms/{handle}/images/0")).await;
    r.expect(200);
    assert_eq!(r.body, png(16, 16));
    a.wget(&format!("/forms/{handle}/images/0"))
        .await
        .expect(404);
    b.wget(&format!("/forms/{handle}/images/1"))
        .await
        .expect(404);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

async fn create(c: &Client, name: &str, trigger: Value, steps: Value) -> String {
    let r = make(c, name, trigger, steps).await;
    r.expect(201);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    c.wpost(&format!("/workflows/{id}/publish"), &json!({}))
        .await
        .expect(200);
    id
}

fn field(name: &str, ty: &str, extra: Value) -> Value {
    let mut f = json!({ "name": name, "label": name, "type": ty });
    for (k, v) in extra.as_object().cloned().unwrap_or_default() {
        f[k] = v;
    }
    f
}

#[tokio::test]
async fn field_definitions_are_checked_and_a_form_may_hold_50() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let form = |fields: Value| json!([{ "type": "form", "title": "T", "fields": fields }]);
    let many = |n: usize| {
        json!(
            (0..n)
                .map(|i| field(&format!("f{i}"), "short_text", json!({})))
                .collect::<Vec<_>>()
        )
    };
    make(&a, "fifty", manual(), form(many(50)))
        .await
        .expect(201);
    make(&a, "fifty one", manual(), form(many(51)))
        .await
        .expect(400);
    let ok = [
        field("n", "number", json!({ "min": 1, "max": 10 })),
        field(
            "n",
            "number",
            json!({ "decimal": true, "min": -1.5, "initial": 0.5 }),
        ),
        field("e", "email", json!({ "initial": "a@b.org" })),
        field("u", "url", json!({})),
        field("f", "file", json!({})),
        field("r", "rich_text", json!({})),
    ];
    for f in ok {
        let r = make(&a, "ok", manual(), form(json!([f.clone()]))).await;
        assert_eq!(r.status, 201, "{f}: {}", String::from_utf8_lossy(&r.body));
    }
    let bad = [
        field("n", "number", json!({ "min": 5, "max": 1 })),
        field("n", "number", json!({ "min": "1" })),
        field("n", "number", json!({ "decimal": "yes" })),
        field("n", "number", json!({ "min": 1, "initial": 0 })),
        field("n", "number", json!({ "initial": 1.5 })),
        field("t", "short_text", json!({ "min": 1 })),
        field("e", "email", json!({ "initial": "nope" })),
        field("u", "url", json!({ "initial": "ftp://x.org" })),
        field("f", "file", json!({ "initial": "f_1" })),
        field("r", "rich_text", json!({ "initial": "text" })),
    ];
    for f in bad {
        let r = make(&a, "bad", manual(), form(json!([f.clone()]))).await;
        assert_eq!(r.status, 400, "{f}");
    }
}

async fn open_form(
    srv: &TestServer,
    owner: &Client,
    runner: &Client,
    fields: Value,
    say_text: &str,
) -> (String, String, Client) {
    let _ = srv;
    let g = owner.conversation("general").await;
    let steps = json!([
        { "type": "form", "title": "T", "fields": fields },
        { "type": "send_message", "to": { "conversation": g.id }, "text": say_text }
    ]);
    let id = create(owner, "forms", manual(), steps).await;
    let mut ev = runner.live().await;
    runner
        .wpost(
            &format!("/workflows/{id}/run"),
            &json!({ "conversation": g.id }),
        )
        .await
        .expect(202);
    let opened = next_frame(&mut ev, "form_opened").await;
    (
        id,
        opened["form"].as_str().unwrap().to_owned(),
        owner.clone(),
    )
}

#[tokio::test]
async fn values_are_checked_per_type() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let fields = json!([
        field("n", "number", json!({ "min": 1, "max": 10 })),
        field("d", "number", json!({ "decimal": true })),
        field("e", "email", json!({})),
        field("u", "url", json!({})),
        field("r", "rich_text", json!({})),
    ]);
    let (_id, h, _) = open_form(
        &srv,
        &a,
        &b,
        fields,
        "n={{form.n}} d={{form.d}} e={{form.e}} u={{form.u}}",
    )
    .await;
    let url = format!("/forms/{h}");
    let rich = json!({ "blocks": [para("hello")] });
    for (what, values) in [
        ("fraction", json!({ "n": 5.5 })),
        ("high", json!({ "n": 11 })),
        ("low", json!({ "n": 0 })),
        ("string", json!({ "n": "5" })),
        ("email", json!({ "e": "nope" })),
        ("email domain", json!({ "e": "a@b" })),
        ("space", json!({ "e": "a b@c.org" })),
        ("url scheme", json!({ "u": "ftp://x.org" })),
        ("script", json!({ "u": "javascript:alert(1)" })),
        ("url space", json!({ "u": "https://x.org/a b" })),
        ("rich string", json!({ "r": "text" })),
        (
            "rich card",
            json!({ "r": { "blocks": [{ "type": "card", "url": "https://x.org" }] } }),
        ),
        (
            "rich unknown",
            json!({ "r": { "blocks": [{ "type": "mystery" }] } }),
        ),
        (
            "rich huge",
            json!({ "r": { "blocks": [para(&"x".repeat(4001))] } }),
        ),
    ] {
        let r = b.wpost(&url, &json!({ "values": values })).await;
        assert_eq!(
            r.status,
            400,
            "{what}: {}",
            String::from_utf8_lossy(&r.body)
        );
        assert!(r.json()["error"]["detail"]["fields"].is_object(), "{what}");
    }
    b.wpost(
        &url,
        &json!({ "values": { "n": 5, "d": 2.5, "e": "me@example.org",
                             "u": "https://example.org/p?q=1", "r": rich } }),
    )
    .await
    .expect(200);
    until_some(|| async {
        texts(&a, &g.id)
            .await
            .iter()
            .any(|x| x == "n=5 d=2.5 e=me@example.org u=https://example.org/p?q=1")
            .then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_file_reference_is_checked_against_the_submitters_access() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let vault = a.create_channel("vault", "private", &[]).await;
    let own = b.upload("mine.txt", "text/plain", b"mine".to_vec()).await;
    let loose = a.upload("loose.txt", "text/plain", b"x".to_vec()).await;
    let shared = a.upload("shared.txt", "text/plain", b"y".to_vec()).await;
    a.post_resp(&g.id, &json!({ "text": "see", "files": [shared.id] }))
        .await
        .expect(201);
    let hidden = a.upload("hidden.txt", "text/plain", b"z".to_vec()).await;
    a.post_resp(&vault.id, &json!({ "text": "see", "files": [hidden.id] }))
        .await
        .expect(201);
    let (_id, h, _) = open_form(
        &srv,
        &a,
        &b,
        json!([field("f", "file", json!({ "required": true }))]),
        "file {{form.f}}",
    )
    .await;
    let url = format!("/forms/{h}");
    for id in [&loose.id, &hidden.id, &"f_nothing".to_owned()] {
        let r = b.wpost(&url, &json!({ "values": { "f": id } })).await;
        assert_eq!(r.status, 400, "{id}");
    }
    b.wpost(&url, &json!({ "values": { "f": [own.id.clone()] } }))
        .await
        .expect(400);
    // Own uploads and files of conversations the person is in are fine.
    b.wpost(&url, &json!({ "values": { "f": shared.id } }))
        .await
        .expect(200);
    let (_id, h, _) = open_form(&srv, &a, &b, json!([field("f", "file", json!({}))]), "own").await;
    b.wpost(
        &format!("/forms/{h}"),
        &json!({ "values": { "f": own.id } }),
    )
    .await
    .expect(200);
}

fn note_modal(title: &str) -> Value {
    json!({ "title": title, "callback": "cb", "fields": [
        { "name": "note", "label": "Note", "type": "short_text", "required": true } ] })
}

#[tokio::test]
async fn errors_never_reopen_a_view_that_an_update_replaced() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "planner", Some(&g.id)).await;
    bot.wpost("/commands", &json!({ "name": "plan", "description": "d" }))
        .await
        .expect(201);
    let mut bot_ev = bot.live().await;
    let mut user_ev = b.live().await;
    b.wpost(
        "/commands/plan/invoke",
        &json!({ "conversation": g.id, "text": "" }),
    )
    .await
    .expect(202);
    let inv = next_frame(&mut bot_ev, "command_invoked").await;
    let handle = inv["response"].as_str().unwrap().to_owned();
    let r = bot
        .wpost(
            &format!("/responses/{handle}"),
            &json!({ "mode": "modal", "modal": note_modal("One") }),
        )
        .await;
    r.expect(200);
    let view = r.json()["view"].as_str().unwrap().to_owned();
    let opened = next_frame(&mut user_ev, "form_opened").await;
    let form = opened["form"].as_str().unwrap().to_owned();
    b.wpost(
        &format!("/forms/{form}"),
        &json!({ "values": { "note": "x" } }),
    )
    .await
    .expect(202);
    let resp = next_frame(&mut bot_ev, "interaction").await["response"]
        .as_str()
        .unwrap()
        .to_owned();
    // The bot replaces the submitted view, then asks for errors on the same
    // handle: the replaced row is not reopened as a second live copy.
    bot.wpost(
        &format!("/responses/{resp}"),
        &json!({ "mode": "modal_update", "view": view, "modal": note_modal("Two") }),
    )
    .await
    .expect(200);
    let r = bot
        .wpost(
            &format!("/responses/{resp}"),
            &json!({ "mode": "modal_errors", "errors": { "note": "bad" } }),
        )
        .await;
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
    let f = quiet_jsons(&mut user_ev).await;
    assert!(of_kind(&f, "form_errors").is_empty(), "{f:?}");
}

#[tokio::test]
async fn an_options_query_names_the_hash_of_the_view() {
    let rx = start_receiver(|_| Answer::json(&json!({ "options": [] }))).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "planner", Some(&g.id)).await;
    bot.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/hook"), "events": ["interaction"] }),
    )
    .await
    .expect(201);
    bot.wpost("/commands", &json!({ "name": "plan", "description": "d" }))
        .await
        .expect(201);
    let mut bot_ev = bot.live().await;
    let mut user_ev = b.live().await;
    b.wpost(
        "/commands/plan/invoke",
        &json!({ "conversation": g.id, "text": "" }),
    )
    .await
    .expect(202);
    let inv = next_frame(&mut bot_ev, "command_invoked").await;
    let handle = inv["response"].as_str().unwrap().to_owned();
    bot.wpost(
        &format!("/responses/{handle}"),
        &json!({ "mode": "modal", "modal": { "title": "Plan", "fields": [], "blocks": [
            { "type": "actions", "elements": [{
                "type": "select", "id": "pick", "placeholder": "Find",
                "options_query": { "min_length": 1 } }] }] } }),
    )
    .await
    .expect(200);
    let opened = next_frame(&mut user_ev, "form_opened").await;
    let form = opened["form"].as_str().unwrap().to_owned();
    let url = format!("/forms/{form}/options");
    b.wpost(&url, &json!({ "action": "pick", "query": "abc" }))
        .await
        .expect(400);
    b.wpost(
        &url,
        &json!({ "action": "pick", "query": "abc", "hash": opened["hash"] }),
    )
    .await
    .expect(200);
}
