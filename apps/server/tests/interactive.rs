//! Interactive messages (protocol 9.9.4): message elements and their
//! submissions, display blocks (sections, context, images), app block text with
//! inlines and mentions, and message selects whose options come from the app.

use crate::common;

use common::apps::{hook_path, start_images};
use common::auth::{clock, start, start_clocked, start_with};
use common::auto::*;
use common::blocks::{button, button_block, context, image_url, para, section, t};
use common::files_search::png;
use common::http::{Client, Resp, TestServer};
use common::waits::{next_frame, none_of};
use parla_protocol::ErrorCode;
use parla_server::store::NewUser;
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use std::time::Duration;

fn actions(elements: Value) -> Value {
    json!({ "type": "actions", "elements": elements })
}

fn approve_buttons() -> Value {
    actions(json!([
        { "type": "button", "id": "approve", "label": "Approve", "value": "yes", "style": "primary" },
        { "type": "button", "id": "reject", "label": "Reject", "value": "no", "style": "danger", "confirm": "Really?" },
        { "type": "select", "id": "env", "placeholder": "Environment",
          "options": [{ "value": "prod", "label": "Production" }, { "value": "stage", "label": "Staging" }] }
    ]))
}

fn body_with(block: Value) -> Value {
    json!({
        "text": "Deploy needs approval",
        "content": { "blocks": [
            { "type": "paragraph", "inlines": [{ "type": "text", "text": "Deploy needs approval" }] },
            block
        ] }
    })
}

async fn click(c: &Client, conv: &str, ts: u64, id: &str, value: Option<&str>) -> Resp {
    let body = match value {
        Some(v) => json!({ "value": v }),
        None => json!({}),
    };
    c.wpost(
        &format!("/conversations/{conv}/messages/{ts}/actions/{id}"),
        &body,
    )
    .await
}

#[tokio::test]
async fn only_bots_and_webhooks_may_post_or_edit_in_controls() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "approver", Some(&g.id)).await;

    let r = a.post_resp(&g.id, &body_with(approve_buttons())).await;
    r.expect_error(403, parla_protocol::ErrorCode::Forbidden);
    let m = bot.post_resp(&g.id, &body_with(approve_buttons())).await;
    m.expect(201);
    let posted = m.json();
    assert_eq!(posted["content"]["blocks"][1]["type"], "actions");
    assert_eq!(
        posted["content"]["blocks"][1]["elements"][0]["id"],
        "approve"
    );

    // A person cannot edit controls into their own message ...
    let mine = b.post(&g.id, "plain").await;
    b.edit_resp(&g.id, mine.ts, &body_with(approve_buttons()))
        .await
        .expect(403);
    // ... but a bot may edit its own message and keep or change them.
    let ts = posted["ts"].as_u64().unwrap();
    bot.edit_resp(
        &g.id,
        ts,
        &body_with(actions(
            json!([{ "type": "button", "id": "ok", "label": "OK" }]),
        )),
    )
    .await
    .expect(200);
    // A webhook may post them.
    let hook = a
        .wpost("/webhooks", &json!({ "conversation": g.id, "name": "CI" }))
        .await
        .json();
    let path = hook["url"]
        .as_str()
        .unwrap()
        .strip_prefix(&a.base)
        .unwrap()
        .to_owned();
    a.without_token()
        .post_json(&path, &body_with(approve_buttons()))
        .await
        .expect(201);
}

#[tokio::test]
async fn control_ids_and_sizes_are_validated() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "approver", Some(&g.id)).await;
    let button = |id: &str| json!({ "type": "button", "id": id, "label": "L" });
    let cases: Vec<Value> = vec![
        actions(json!([button("dup"), button("dup")])),
        actions(json!([button("has space")])),
        actions(json!([button("")])),
        actions(json!([button(&"x".repeat(65))])),
        actions(json!([{ "type": "button", "id": "a", "label": "x".repeat(76) }])),
        actions(
            json!([{ "type": "button", "id": "a", "label": "ok", "confirm": "x".repeat(201) }]),
        ),
        actions(json!([{ "type": "select", "id": "s", "options": [] }])),
        actions(json!([{ "type": "button", "id": "a", "label": "ok", "style": "loud" }])),
        actions(json!(
            (0..26)
                .map(|i| button(&format!("b{i}")))
                .collect::<Vec<_>>()
        )),
        actions(json!([{ "type": "toggle", "id": "a" }])),
    ];
    for (i, block) in cases.into_iter().enumerate() {
        let r = bot.post_resp(&g.id, &body_with(block)).await;
        assert_eq!(
            r.status,
            400,
            "case {i}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    // Ids repeated across two actions blocks of one message also clash.
    let two = json!({ "content": { "blocks": [
        actions(json!([button("same")])), actions(json!([button("same")])) ] }, "text": "t" });
    bot.post_resp(&g.id, &two).await.expect(400);
}

#[tokio::test]
async fn a_click_reaches_the_owning_bot_only_with_the_user_message_and_value() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "approver", Some(&g.id)).await;
    let (_, other_bot) = full_bot(&srv, &a, "bystander", Some(&g.id)).await;
    let ts = bot
        .post_resp(&g.id, &body_with(approve_buttons()))
        .await
        .json()["ts"]
        .as_u64()
        .unwrap();
    let mut bot_ev = bot.live().await;
    let mut other_ev = other_bot.live().await;
    let mut carol_ev = c.live().await;

    let r = click(&b, &g.id, ts, "approve", None).await;
    r.expect(202);
    assert!(r.json()["interaction"].is_string());
    let frames = quiet_jsons(&mut bot_ev).await;
    let hit = of_kind(&frames, "interaction");
    assert_eq!(hit.len(), 1, "{frames:?}");
    let i = hit[0];
    assert_eq!(i["user"], json!(b.user_id));
    assert_eq!(i["conversation"], json!(g.id));
    assert_eq!(i["message"]["ts"], ts);
    assert_eq!(
        i["action"],
        json!({ "id": "approve", "kind": "button", "value": "yes" })
    );
    assert!(i["response"].is_string() && i["deadline"].is_u64());
    assert!(of_kind(&quiet_jsons(&mut other_ev).await, "interaction").is_empty());
    assert!(of_kind(&quiet_jsons(&mut carol_ev).await, "interaction").is_empty());

    // A select needs one of its options.
    click(&b, &g.id, ts, "env", Some("prod")).await.expect(202);
    click(&b, &g.id, ts, "env", Some("moon")).await.expect(400);
    click(&b, &g.id, ts, "env", None).await.expect(400);
    let frames = quiet_jsons(&mut bot_ev).await;
    let sel = of_kind(&frames, "interaction");
    assert_eq!(sel.len(), 1);
    assert_eq!(sel[0]["action"]["value"], "prod");
    assert_eq!(sel[0]["action"]["kind"], "select");
    let _ = bot_id;
}

#[tokio::test]
async fn a_click_needs_read_access_and_a_real_action_of_a_bot_message() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let p = a.create_channel("secret", "private", &[]).await;
    let (_, bot) = full_bot(&srv, &a, "approver", Some(&g.id)).await;
    a.wpost(
        &format!("/conversations/{}/members", p.id),
        &json!({ "user_ids": [bot.user_id] }),
    )
    .await
    .expect(200);
    let secret_ts = bot
        .post_resp(&p.id, &body_with(approve_buttons()))
        .await
        .json()["ts"]
        .as_u64()
        .unwrap();
    let ts = bot
        .post_resp(&g.id, &body_with(approve_buttons()))
        .await
        .json()["ts"]
        .as_u64()
        .unwrap();
    let mut bot_ev = bot.live().await;

    // Bob cannot read the private conversation: indistinguishable from missing.
    click(&b, &p.id, secret_ts, "approve", None)
        .await
        .expect_error(404, parla_protocol::ErrorCode::NotFound);
    click(&b, &g.id, ts, "nosuchaction", None).await.expect(404);
    click(&b, &g.id, ts + 1, "approve", None).await.expect(404);
    let plain = a.post(&g.id, "not a bot message").await;
    click(&b, &g.id, plain.ts, "approve", None)
        .await
        .expect(404);
    srv.stranger()
        .wpost(
            &format!("/conversations/{}/messages/{ts}/actions/approve", g.id),
            &json!({}),
        )
        .await
        .expect(401);
    assert!(
        of_kind(&quiet_jsons(&mut bot_ev).await, "interaction").is_empty(),
        "nothing was delivered"
    );
}

#[tokio::test]
async fn the_bot_answers_a_click_privately_updates_the_message_or_posts() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "approver", Some(&g.id)).await;
    let ts = bot
        .post_resp(&g.id, &body_with(approve_buttons()))
        .await
        .json()["ts"]
        .as_u64()
        .unwrap();
    let mut bot_ev = bot.live().await;
    let mut bob_ev = b.live().await;
    let mut alice_ev = a.live().await;
    let handle = |frames: &[Value]| {
        of_kind(frames, "interaction")[0]["response"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    click(&b, &g.id, ts, "approve", None).await.expect(202);
    let h = handle(&quiet_jsons(&mut bot_ev).await);
    bot.wpost(
        &format!("/responses/{h}"),
        &json!({ "mode": "ephemeral", "text": "Thanks Bob" }),
    )
    .await
    .expect(200);
    assert_eq!(
        of_kind(&quiet_jsons(&mut bob_ev).await, "ephemeral_message").len(),
        1
    );
    assert!(of_kind(&quiet_jsons(&mut alice_ev).await, "ephemeral_message").is_empty());

    // Replacing the message content, controls included.
    bot.wpost(&format!("/responses/{h}"), &json!({
        "mode": "update", "text": "Approved by bob",
        "content": { "blocks": [{ "type": "paragraph", "inlines": [{ "type": "text", "text": "Approved by bob" }] }] }
    })).await.expect(200);
    let m = a.message(&g.id, ts).await;
    assert_eq!(m.text, "Approved by bob");
    assert!(m.edited.is_some());
    assert!(
        !serde_json::to_string(&m.content)
            .unwrap()
            .contains("\"actions\"")
    );
    let upd = quiet_jsons(&mut alice_ev).await;
    assert_eq!(of_kind(&upd, "message_updated").len(), 1, "{upd:?}");

    bot.wpost(
        &format!("/responses/{h}"),
        &json!({ "mode": "in_channel", "text": "done" }),
    )
    .await
    .expect(200);
    let posted = quiet_jsons(&mut alice_ev).await;
    assert_eq!(
        of_kind(&posted, "message_posted")[0]["message"]["author"],
        json!(bot_id)
    );
    // `update` is for interaction handles only.
    click(&b, &g.id, ts, "approve", None).await.expect(404); // controls are gone now
}

#[tokio::test]
async fn update_is_refused_on_a_command_handle() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "approver", Some(&g.id)).await;
    bot.wpost("/commands", &json!({ "name": "ping", "description": "d" }))
        .await
        .expect(201);
    let mut bot_ev = bot.live().await;
    b.wpost(
        "/commands/ping/invoke",
        &json!({ "conversation": g.id, "text": "" }),
    )
    .await
    .expect(202);
    let frames = quiet_jsons(&mut bot_ev).await;
    let h = of_kind(&frames, "command_invoked")[0]["response"]
        .as_str()
        .unwrap()
        .to_owned();
    bot.wpost(
        &format!("/responses/{h}"),
        &json!({ "mode": "update", "text": "x" }),
    )
    .await
    .expect(400);
}

#[tokio::test]
async fn webhook_messages_have_no_bot_and_unlistened_bots_are_unavailable() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let hook = a
        .wpost("/webhooks", &json!({ "conversation": g.id, "name": "CI" }))
        .await
        .json();
    let path = hook["url"]
        .as_str()
        .unwrap()
        .strip_prefix(&a.base)
        .unwrap()
        .to_owned();
    let ts = a
        .without_token()
        .post_json(&path, &body_with(approve_buttons()))
        .await
        .json()["ts"]
        .as_u64()
        .unwrap();
    click(&b, &g.id, ts, "approve", None)
        .await
        .expect_error(422, parla_protocol::ErrorCode::Unsupported);

    let (_, bot) = full_bot(&srv, &a, "approver", Some(&g.id)).await;
    let ts = bot
        .post_resp(&g.id, &body_with(approve_buttons()))
        .await
        .json()["ts"]
        .as_u64()
        .unwrap();
    click(&b, &g.id, ts, "approve", None)
        .await
        .expect_error(503, parla_protocol::ErrorCode::Unavailable);
}

#[tokio::test]
async fn clicks_are_rate_limited_per_user() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "approver", Some(&g.id)).await;
    let ts = bot
        .post_resp(&g.id, &body_with(approve_buttons()))
        .await
        .json()["ts"]
        .as_u64()
        .unwrap();
    let _ev = bot.live().await;
    let mut limited = false;
    for _ in 0..20 {
        if click(&b, &g.id, ts, "approve", None).await.status == 429 {
            limited = true;
            break;
        }
    }
    assert!(limited, "a burst of clicks is limited");
    // Another user is not affected.
    click(&a, &g.id, ts, "approve", None).await.expect(202);
    // The bucket refills with time.
    srv.advance(&clk, 5);
    click(&b, &g.id, ts, "approve", None).await.expect(202);
}

fn pick_body_with(block: Value) -> Value {
    json!({
        "text": "Pick",
        "content": { "blocks": [
            { "type": "paragraph", "inlines": [{ "type": "text", "text": "Pick" }] },
            block
        ] }
    })
}

fn opts(values: &[&str]) -> Value {
    json!(
        values
            .iter()
            .map(|v| json!({ "value": v, "label": v.to_uppercase() }))
            .collect::<Vec<_>>()
    )
}

/// One element of every new kind.
fn every_kind() -> Value {
    actions(json!([
        { "type": "multi_select", "id": "ms", "placeholder": "Many", "options": opts(&["a", "b", "c"]),
          "max_selected": 2, "initial": ["a"] },
        { "type": "person_picker", "id": "pp" },
        { "type": "person_picker", "id": "pm", "multiple": true, "max_selected": 2 },
        { "type": "conversation_picker", "id": "cp" },
        { "type": "conversation_picker", "id": "cpub", "include": ["channel"] },
        { "type": "conversation_picker", "id": "cm", "multiple": true },
        { "type": "date_picker", "id": "dp", "initial": "2030-02-03" },
        { "type": "time_picker", "id": "tp", "initial": "09:30" },
        { "type": "overflow", "id": "ov", "options": opts(&["edit", "drop"]) },
        { "type": "checkboxes", "id": "cb", "options": opts(&["x", "y", "z"]), "initial": ["x"] },
        { "type": "radio_buttons", "id": "rb", "options": opts(&["one", "two"]), "initial": "one" }
    ]))
}

async fn click_with(c: &Client, conv: &str, ts: u64, id: &str, body: Value) -> common::http::Resp {
    c.wpost(
        &format!("/conversations/{conv}/messages/{ts}/actions/{id}"),
        &body,
    )
    .await
}

#[tokio::test]
async fn interactive_and_modal_capabilities_are_advertised() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let caps = a.bootstrap().await.capabilities;
    for c in ["interactive_elements", "modal_views"] {
        assert!(caps.contains(&c.to_owned()), "{c} missing: {caps:?}");
    }
}

#[tokio::test]
async fn every_new_kind_is_stored_and_only_bots_may_post_them() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "picker", Some(&g.id)).await;
    a.post_resp(&g.id, &pick_body_with(every_kind()))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let m = bot.post_resp(&g.id, &pick_body_with(every_kind())).await;
    m.expect(201);
    let els = m.json()["content"]["blocks"][1]["elements"].clone();
    let kinds: Vec<&str> = els
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["type"].as_str().unwrap())
        .collect();
    for k in [
        "multi_select",
        "person_picker",
        "conversation_picker",
        "date_picker",
        "time_picker",
        "overflow",
        "checkboxes",
        "radio_buttons",
    ] {
        assert!(kinds.contains(&k), "{k} not stored: {kinds:?}");
    }
    // A bot may edit them in again.
    let ts = m.json()["ts"].as_u64().unwrap();
    bot.edit_resp(&g.id, ts, &pick_body_with(every_kind()))
        .await
        .expect(200);
}

#[tokio::test]
async fn unknown_kinds_are_refused_with_a_clear_error_and_never_stored() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "picker", Some(&g.id)).await;
    let before = a.history(&g.id, "").await.messages.len();
    let r = bot
        .post_resp(
            &g.id,
            &pick_body_with(actions(
                json!([{ "type": "slider", "id": "s", "min": 0, "max": 9 }]),
            )),
        )
        .await;
    let e = r.expect_error(400, ErrorCode::InvalidRequest);
    assert!(
        e.error.message.contains("slider") && e.error.message.contains("radio_buttons"),
        "the error names the kind and the valid ones: {}",
        e.error.message
    );
    assert_eq!(a.history(&g.id, "").await.messages.len(), before);
    // Editing a stored message to an unknown kind leaves it unchanged.
    let ok = bot
        .post_resp(
            &g.id,
            &pick_body_with(actions(
                json!([{ "type": "button", "id": "b", "label": "B" }]),
            )),
        )
        .await
        .json();
    let ts = ok["ts"].as_u64().unwrap();
    bot.edit_resp(
        &g.id,
        ts,
        &pick_body_with(actions(json!([{ "type": "switch", "id": "b" }]))),
    )
    .await
    .expect(400);
    assert_eq!(
        a.message(&g.id, ts).await.content.unwrap().blocks.len(),
        2,
        "unchanged"
    );
}

#[tokio::test]
async fn definitions_are_validated_and_bounded() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "picker", Some(&g.id)).await;
    let many = |n: usize| {
        json!(
            (0..n)
                .map(|i| json!({ "value": format!("v{i}"), "label": format!("L{i}") }))
                .collect::<Vec<_>>()
        )
    };
    let cases: Vec<(&str, Value)> = vec![
        (
            "overflow with one option",
            json!({ "type": "overflow", "id": "o", "options": many(1) }),
        ),
        (
            "overflow with six options",
            json!({ "type": "overflow", "id": "o", "options": many(6) }),
        ),
        (
            "checkboxes with eleven options",
            json!({ "type": "checkboxes", "id": "o", "options": many(11) }),
        ),
        (
            "radio buttons with eleven options",
            json!({ "type": "radio_buttons", "id": "o", "options": many(11) }),
        ),
        (
            "radio buttons with none",
            json!({ "type": "radio_buttons", "id": "o", "options": [] }),
        ),
        (
            "multi select with 101 options",
            json!({ "type": "multi_select", "id": "o", "options": many(101) }),
        ),
        (
            "max_selected zero",
            json!({ "type": "multi_select", "id": "o", "options": many(3), "max_selected": 0 }),
        ),
        (
            "max_selected over 100",
            json!({ "type": "multi_select", "id": "o", "options": many(3), "max_selected": 101 }),
        ),
        (
            "duplicate option values",
            json!({ "type": "checkboxes", "id": "o",
            "options": [{ "value": "a", "label": "A" }, { "value": "a", "label": "B" }] }),
        ),
        (
            "initial not offered",
            json!({ "type": "radio_buttons", "id": "o", "options": many(2), "initial": "nope" }),
        ),
        (
            "initial list not offered",
            json!({ "type": "checkboxes", "id": "o", "options": many(2), "initial": ["v0", "nope"] }),
        ),
        (
            "more initial than max",
            json!({ "type": "multi_select", "id": "o", "options": many(3),
            "max_selected": 1, "initial": ["v0", "v1"] }),
        ),
        (
            "bad initial date",
            json!({ "type": "date_picker", "id": "o", "initial": "2030-02-30" }),
        ),
        (
            "bad initial time",
            json!({ "type": "time_picker", "id": "o", "initial": "24:00" }),
        ),
        (
            "multiple is not a flag",
            json!({ "type": "person_picker", "id": "o", "multiple": "yes" }),
        ),
        (
            "single picker with max_selected",
            json!({ "type": "person_picker", "id": "o", "max_selected": 2 }),
        ),
        (
            "unknown conversation kind",
            json!({ "type": "conversation_picker", "id": "o", "include": ["moon"] }),
        ),
        (
            "empty include",
            json!({ "type": "conversation_picker", "id": "o", "include": [] }),
        ),
        (
            "long option description",
            json!({ "type": "checkboxes", "id": "o",
            "options": [{ "value": "a", "label": "A", "description": "d".repeat(76) }] }),
        ),
        (
            "long placeholder",
            json!({ "type": "date_picker", "id": "o", "placeholder": "p".repeat(76) }),
        ),
        (
            "too many controls",
            json!({ "type": "button", "id": "o", "label": "L" }),
        ),
    ];
    for (name, el) in cases {
        let els = if name == "too many controls" {
            // Twenty-five fit; the twenty-sixth does not, across kinds.
            let mut v: Vec<Value> = (0..25)
                .map(|i| json!({ "type": "date_picker", "id": format!("d{i}") }))
                .collect();
            v.push(el);
            json!(v)
        } else {
            json!([el])
        };
        let r = bot.post_resp(&g.id, &pick_body_with(actions(els))).await;
        assert_eq!(
            r.status,
            400,
            "{name}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    // A description within bounds is fine.
    bot.post_resp(
        &g.id,
        &pick_body_with(actions(json!([{ "type": "checkboxes", "id": "o",
            "options": [{ "value": "a", "label": "A", "description": "d".repeat(75) }] }]))),
    )
    .await
    .expect(201);
}

#[tokio::test]
async fn a_submission_is_checked_against_the_element() {
    // Clicks are rate limited per person; the clock refills the bucket.
    let clk = common::convs_people::clock();
    let srv = common::auth::start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let hush = a.create_channel("hush", "private", &[]).await;
    let (_, bot) = full_bot(&srv, &a, "picker", Some(&g.id)).await;
    let ts = bot
        .post_resp(&g.id, &pick_body_with(every_kind()))
        .await
        .json()["ts"]
        .as_u64()
        .unwrap();
    let mut bot_ev = bot.live().await;

    // multi_select: a subset of the options, at most max_selected, no repeats.
    click_with(&b, &g.id, ts, "ms", json!({ "values": ["a", "c"] }))
        .await
        .expect(202);
    let i = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i["action"]["kind"], "multi_select");
    assert_eq!(i["action"]["values"], json!(["a", "c"]));
    for bad in [
        json!({ "values": ["a", "zzz"] }),
        json!({ "values": ["a", "b", "c"] }),
        json!({ "values": ["a", "a"] }),
        json!({ "value": "a" }),
        json!({}),
    ] {
        click_with(&b, &g.id, ts, "ms", bad.clone())
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    // Nothing reached the bot for the refused ones.
    assert!(none_of(&mut bot_ev, "interaction").await);

    srv.advance(&clk, 12);
    // checkboxes: an empty list unchecks everything.
    click_with(&b, &g.id, ts, "cb", json!({ "values": [] }))
        .await
        .expect(202);
    assert_eq!(
        next_frame(&mut bot_ev, "interaction").await["action"]["values"],
        json!([])
    );
    click_with(&b, &g.id, ts, "cb", json!({ "values": ["x", "y"] }))
        .await
        .expect(202);
    click_with(&b, &g.id, ts, "cb", json!({ "values": ["w"] }))
        .await
        .expect(400);

    srv.advance(&clk, 12);
    // radio buttons and the overflow menu: exactly one offered value.
    click_with(&b, &g.id, ts, "rb", json!({ "value": "two" }))
        .await
        .expect(202);
    click_with(&b, &g.id, ts, "rb", json!({ "value": "three" }))
        .await
        .expect(400);
    click_with(&b, &g.id, ts, "rb", json!({})).await.expect(400);
    click_with(&b, &g.id, ts, "ov", json!({ "value": "drop" }))
        .await
        .expect(202);
    click_with(&b, &g.id, ts, "ov", json!({ "value": "other" }))
        .await
        .expect(400);

    srv.advance(&clk, 12);
    // date and time.
    click_with(&b, &g.id, ts, "dp", json!({ "value": "2030-02-03" }))
        .await
        .expect(202);
    for bad in ["2030-02-30", "tomorrow", "2030-2-3", ""] {
        click_with(&b, &g.id, ts, "dp", json!({ "value": bad }))
            .await
            .expect(400);
    }
    click_with(&b, &g.id, ts, "tp", json!({ "value": "23:59" }))
        .await
        .expect(202);
    for bad in ["24:00", "9:30", "12:60", "noon"] {
        click_with(&b, &g.id, ts, "tp", json!({ "value": bad }))
            .await
            .expect(400);
    }

    srv.advance(&clk, 12);
    // person picker: a member of the workspace; single takes one value.
    let ghost = srv
        .storage()
        .create_user(NewUser {
            handle: "ghost".into(),
            email: Some("ghost@example.org".into()),
            display_name: "ghost".into(),
            ..NewUser::default()
        })
        .unwrap();
    click_with(&b, &g.id, ts, "pp", json!({ "value": a.user_id }))
        .await
        .expect(202);
    click_with(&b, &g.id, ts, "pp", json!({ "value": ghost.id }))
        .await
        .expect(400);
    click_with(&b, &g.id, ts, "pp", json!({ "value": "u_nobody" }))
        .await
        .expect(400);
    click_with(
        &b,
        &g.id,
        ts,
        "pp",
        json!({ "values": [a.user_id, b.user_id] }),
    )
    .await
    .expect(400);
    click_with(
        &b,
        &g.id,
        ts,
        "pm",
        json!({ "values": [a.user_id, b.user_id] }),
    )
    .await
    .expect(202);
    click_with(
        &b,
        &g.id,
        ts,
        "pm",
        json!({ "values": [a.user_id, b.user_id, bot.user_id] }),
    )
    .await
    .expect(400);

    srv.advance(&clk, 12);
    // conversation picker: only what the person can see.
    click_with(&b, &g.id, ts, "cp", json!({ "value": g.id }))
        .await
        .expect(202);
    click_with(&b, &g.id, ts, "cp", json!({ "value": hush.id }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    click_with(&b, &g.id, ts, "cp", json!({ "value": "c_missing" }))
        .await
        .expect(400);
    click_with(&b, &g.id, ts, "cm", json!({ "values": [g.id, hush.id] }))
        .await
        .expect(400);
    click_with(&b, &g.id, ts, "cm", json!({ "values": [g.id] }))
        .await
        .expect(202);
    // Alice is in the private channel, so she may pick it; `include` narrows.
    click_with(&a, &g.id, ts, "cp", json!({ "value": hush.id }))
        .await
        .expect(202);
    click_with(&a, &g.id, ts, "cpub", json!({ "value": hush.id }))
        .await
        .expect(400);
    click_with(&a, &g.id, ts, "cpub", json!({ "value": g.id }))
        .await
        .expect(202);
}

fn body_with_blocks(blocks: Vec<Value>) -> Value {
    let mut all = vec![para("hello")];
    all.extend(blocks);
    json!({ "text": "hello", "content": { "blocks": all } })
}

#[tokio::test]
async fn app_block_and_view_action_capabilities_are_advertised() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let caps = a.bootstrap().await.capabilities;
    for c in ["app_message_blocks", "app_view_actions"] {
        assert!(caps.contains(&c.to_owned()), "{c} missing: {caps:?}");
    }
}

#[tokio::test]
async fn section_context_and_image_blocks_are_for_apps_only() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "blocks", Some(&g.id)).await;
    let path = hook_path(&a, &g.id).await;
    let body = body_with_blocks(vec![section(), context(), image_url()]);
    let r = bot.post_resp(&g.id, &body).await;
    r.expect(201);
    let blocks = r.json()["content"]["blocks"].clone();
    assert_eq!(blocks[1]["fields"].as_array().unwrap().len(), 2);
    assert_eq!(blocks[1]["accessory"]["id"], "acc");
    assert_eq!(blocks[2]["elements"][1]["type"], "image");
    assert_eq!(blocks[3]["url"], "https://img.example.org/b.png");
    a.without_token().post_json(&path, &body).await.expect(201);
    // A person may not post them, nor edit them in.
    a.post_resp(&g.id, &body)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let own = a.post(&g.id, "mine").await;
    a.edit_resp(&g.id, own.ts, &json!({ "content": body["content"] }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // A bot edits its own message with them.
    let plain = bot.post_resp(&g.id, &json!({ "text": "p" })).await.json();
    bot.edit_resp(
        &g.id,
        plain["ts"].as_u64().unwrap(),
        &json!({ "content": body["content"] }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn the_new_blocks_have_size_and_count_limits() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "limits", Some(&g.id)).await;
    let fields = |n: usize| {
        json!(
            (0..n)
                .map(|i| json!({ "text": format!("f{i}") }))
                .collect::<Vec<_>>()
        )
    };
    let ctx = |n: usize| {
        json!({ "type": "context", "elements":
            (0..n).map(|i| json!({ "type": "text", "text": format!("c{i}") })).collect::<Vec<_>>() })
    };
    let ok = [
        json!({ "type": "section", "text": "x".repeat(3000) }),
        json!({ "type": "section", "fields": fields(10) }),
        ctx(10),
        json!({ "type": "image", "url": "http://img.example.org/a.png" }),
    ];
    for b in ok {
        bot.post_resp(&g.id, &body_with_blocks(vec![b.clone()]))
            .await
            .expect(201);
    }
    let bad = [
        (
            "section without text or fields",
            json!({ "type": "section" }),
        ),
        (
            "text too long",
            json!({ "type": "section", "text": "x".repeat(3001) }),
        ),
        (
            "eleven fields",
            json!({ "type": "section", "fields": fields(11) }),
        ),
        (
            "field too long",
            json!({ "type": "section", "fields": [{ "text": "x".repeat(201) }] }),
        ),
        (
            "two accessories",
            json!({ "type": "section", "text": "t", "accessory": [button("a"), button("b")] }),
        ),
        (
            "unknown accessory",
            json!({ "type": "section", "text": "t", "accessory": { "type": "toggle", "id": "a" } }),
        ),
        (
            "accessory id clash",
            json!({ "type": "section", "text": "t", "accessory": button("same") }),
        ),
        (
            "unknown field",
            json!({ "type": "section", "text": "t", "colour": "red" }),
        ),
        ("empty context", ctx(0)),
        ("eleven context elements", ctx(11)),
        (
            "unknown context element",
            json!({ "type": "context", "elements": [{ "type": "button", "id": "a", "label": "x" }] }),
        ),
        (
            "context text too long",
            json!({ "type": "context", "elements": [{ "type": "text", "text": "x".repeat(301) }] }),
        ),
        (
            "javascript url",
            json!({ "type": "image", "url": "javascript:alert(1)" }),
        ),
        (
            "ftp url",
            json!({ "type": "image", "url": "ftp://img.example.org/a.png" }),
        ),
        (
            "data url",
            json!({ "type": "image", "url": "data:image/png;base64,AAAA" }),
        ),
        (
            "credentials",
            json!({ "type": "image", "url": "https://u:p@img.example.org/a.png" }),
        ),
        (
            "url too long",
            json!({ "type": "image", "url": format!("https://img.example.org/{}", "a".repeat(2100)) }),
        ),
        (
            "alt too long",
            json!({ "type": "image", "url": "https://img.example.org/a.png", "alt": "x".repeat(201) }),
        ),
        (
            "file and url",
            json!({ "type": "image", "url": "https://img.example.org/a.png", "file": "f_1" }),
        ),
    ];
    for (name, block) in bad {
        let blocks = if name == "accessory id clash" {
            vec![button_block("same"), block]
        } else {
            vec![block]
        };
        let r = bot.post_resp(&g.id, &body_with_blocks(blocks)).await;
        assert_eq!(
            r.status,
            400,
            "{name}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    // Too many of them in one message.
    let many: Vec<Value> = (0..21)
        .map(|_| json!({ "type": "section", "text": "s" }))
        .collect();
    bot.post_resp(&g.id, &body_with_blocks(many))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let images: Vec<Value> = (0..11).map(|_| image_url()).collect();
    bot.post_resp(&g.id, &body_with_blocks(images))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn a_section_accessory_can_be_clicked_like_any_control() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "accessory", Some(&g.id)).await;
    let ts = bot
        .post_resp(&g.id, &body_with_blocks(vec![section()]))
        .await
        .json()["ts"]
        .as_u64()
        .unwrap();
    let mut bot_ev = bot.live().await;
    b.wpost(
        &format!("/conversations/{}/messages/{ts}/actions/acc", g.id),
        &json!({}),
    )
    .await
    .expect(202);
    let i = next_frame(&mut bot_ev, "interaction").await;
    assert_eq!(i["action"]["id"], "acc");
    assert_eq!(i["action"]["kind"], "button");
    assert_eq!(i["action"]["value"], "x");
}

#[tokio::test]
async fn an_image_by_address_is_fetched_lazily_through_the_preview_path() {
    let (port, hits) = start_images().await;
    let srv = start_with(move |c| {
        c.previews.allow_hosts = vec!["127.0.0.1".into()];
        c.previews.allow_ports = vec![port];
    })
    .await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let hidden = a.create_channel("hidden", "private", &[]).await;
    let (bot_id, bot) = full_bot(&srv, &a, "pics", Some(&g.id)).await;
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", hidden.id)),
        &json!({ "user_ids": [bot_id] }),
    )
    .await
    .expect(200);
    let url = |p: &str| format!("http://127.0.0.1:{port}{p}");
    let m = bot
        .post_resp(
            &g.id,
            &body_with_blocks(vec![
                json!({ "type": "image", "url": url("/a.png") }),
                json!({ "type": "context", "elements": [{ "type": "image", "url": url("/note.txt") }] }),
            ]),
        )
        .await;
    m.expect(201);
    let ts = m.json()["ts"].as_u64().unwrap();
    // Posting never fetches.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    let path = format!("/conversations/{}/messages/{ts}/images", g.id);
    // A member reads the image through the server.
    let r = b.wget(&format!("{path}/0")).await;
    r.expect(200);
    assert_eq!(r.headers["content-type"], "image/png");
    assert_eq!(r.headers["x-content-type-options"], "nosniff");
    assert_eq!(r.body, png(16, 16));
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    // Not an image: refused. Out of range: not found.
    b.wget(&format!("{path}/1")).await.expect(404);
    b.wget(&format!("{path}/2")).await.expect(404);
    // Someone who cannot read the conversation cannot use it as a proxy.
    let secret = bot
        .post_resp(
            &hidden.id,
            &body_with_blocks(vec![json!({ "type": "image", "url": url("/a.png") })]),
        )
        .await;
    secret.expect(201);
    let hidden_ts = secret.json()["ts"].as_u64().unwrap();
    let c = srv.client("carol").await;
    c.wget(&format!(
        "/conversations/{}/messages/{hidden_ts}/images/0",
        hidden.id
    ))
    .await
    .expect(404);
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn an_image_address_to_a_private_host_is_never_fetched() {
    // No allow list: loopback is refused like for link previews.
    let (port, hits) = start_images().await;
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "pics2", Some(&g.id)).await;
    let m = bot
        .post_resp(
            &g.id,
            &body_with_blocks(vec![
                json!({ "type": "image", "url": format!("http://127.0.0.1:{port}/a.png") }),
            ]),
        )
        .await;
    m.expect(201);
    let ts = m.json()["ts"].as_u64().unwrap();
    a.wget(&format!("/conversations/{}/messages/{ts}/images/0", g.id))
        .await
        .expect(404);
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_workflow_message_may_carry_display_blocks() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let make = |blocks: Value| {
        json!({ "schema_version": 1, "name": "wf", "trigger": { "kind": "manual" },
            "steps": [{ "type": "send_message", "to": { "conversation": g.id },
                        "text": "Report", "blocks": blocks }] })
    };
    let wf_section = json!({ "type": "section", "text": "Done", "fields": [{ "text": "a" }],
        "accessory": { "type": "image", "url": "https://img.example.org/c.png" } });
    let ok = a
        .wpost(
            "/workflows",
            &make(json!([wf_section, context(), image_url()])),
        )
        .await;
    ok.expect(201);
    for bad in [
        json!([section()]),
        json!([button_block("a")]),
        json!([{ "type": "section" }]),
        json!([{ "type": "image", "url": "javascript:x" }]),
        json!([{ "type": "toggle" }]),
        json!("x"),
    ] {
        let r = a.wpost("/workflows", &make(bad.clone())).await;
        assert_eq!(r.status, 400, "{bad}: {}", String::from_utf8_lossy(&r.body));
    }
    // A run posts the text and then the blocks.
    let id = ok.json()["id"].as_str().unwrap().to_owned();
    a.wpost(&format!("/workflows/{id}/publish"), &json!({}))
        .await
        .expect(200);
    a.wpost(
        &format!("/workflows/{id}/run"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect(202);
    let mut found = None;
    for _ in 0..100 {
        let h = a.history(&g.id, "").await;
        let h = serde_json::to_value(&h).unwrap();
        found = h["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| {
                m["content"]["blocks"]
                    .as_array()
                    .is_some_and(|b| b.iter().any(|x| x["type"] == "section"))
            })
            .cloned();
        if found.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let m = found.expect("the workflow message");
    assert_eq!(m["content"]["blocks"][0]["inlines"][0]["text"], "Report");
}

fn section_of(text: Value) -> Value {
    json!({ "type": "section", "text": text })
}

async fn post_blocks(bot: &Client, conv: &str, blocks: Vec<Value>) -> common::http::Resp {
    bot.post_resp(conv, &json!({ "content": { "blocks": blocks } }))
        .await
}

#[tokio::test]
async fn app_block_text_takes_inlines_and_mentions_notify() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "formatter", Some(&g.id)).await;
    let before = b.conversation("general").await.mentions;
    let inlines = json!([
        { "type": "text", "text": "Deploy ", "style": { "bold": true } },
        { "type": "user", "id": b.user_id },
        { "type": "link", "url": "https://example.org/x", "inlines": [t("log")] },
        { "type": "emoji", "name": "tada" },
        { "type": "date", "ts": 1_795_176_000_u64 }
    ]);
    let r = post_blocks(
        &bot,
        &g.id,
        vec![
            json!({ "type": "section", "text": inlines,
                    "fields": [{ "text": [t("plain "), { "type": "conversation", "id": g.id }] }] }),
            json!({ "type": "context", "elements": [{ "type": "text", "text": [t("ctx")] }] }),
            section_of(json!("a plain string still works")),
        ],
    )
    .await;
    r.expect(201);
    let m = r.json();
    assert_eq!(m["content"]["blocks"][0]["text"][0]["style"]["bold"], true);
    assert!(m["text"].as_str().unwrap().contains("Deploy"));
    assert!(m["text"].as_str().unwrap().contains("ctx"));
    assert_eq!(b.conversation("general").await.mentions, before + 1);
}

#[tokio::test]
async fn app_block_text_is_checked() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "formatter", Some(&g.id)).await;
    let bad = [
        json!([{ "type": "mystery" }]),
        json!([{ "type": "link", "url": "javascript:alert(1)", "inlines": [t("x")] }]),
        json!([t(&"x".repeat(3001))]),
        json!([]),
        json!([{ "type": "user" }]),
        json!(7),
        json!([{ "type": "text" }]),
    ];
    for text in bad {
        let r = post_blocks(&bot, &g.id, vec![section_of(text.clone())]).await;
        assert_eq!(
            r.status,
            400,
            "{text}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    // Field and context text follow the same rules.
    for blocks in [
        json!({ "type": "section", "fields": [{ "text": [{ "type": "mystery" }] }] }),
        json!({ "type": "context", "elements": [{ "type": "text", "text": [t(&"x".repeat(301))] }] }),
    ] {
        post_blocks(&bot, &g.id, vec![blocks]).await.expect(400);
    }
}

#[tokio::test]
async fn broadcast_mentions_in_app_text_follow_the_channel_setting() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let ch = a.create_channel("alerts", "channel", &[]).await;
    let (_, bot) = full_bot(&srv, &a, "pager", Some(&ch.id)).await;
    let all = section_of(json!([{ "type": "broadcast", "scope": "channel" }, t(" up")]));
    post_blocks(&bot, &ch.id, vec![all.clone()])
        .await
        .expect(201);
    a.patch_conv(&ch.id, &json!({ "broadcast": "managers" }))
        .await
        .expect(200);
    post_blocks(&bot, &ch.id, vec![all])
        .await
        .expect_error(403, ErrorCode::Forbidden);
    post_blocks(&bot, &ch.id, vec![section_of(json!([t("quiet")]))])
        .await
        .expect(201);
}

fn pick(extra: Value) -> Value {
    let mut s = json!({ "type": "select", "id": "pick", "placeholder": "Find",
                        "options_query": { "min_length": 2 } });
    for (k, v) in extra.as_object().cloned().unwrap_or_default() {
        s[k] = v;
    }
    s
}

fn pick_blocks() -> Vec<Value> {
    vec![
        para("choose"),
        json!({ "type": "actions", "elements": [
            pick(json!({})),
            { "type": "multi_select", "id": "many", "options_query": {} },
            { "type": "button", "id": "go", "label": "Go", "value": "v" }] }),
        json!({ "type": "section", "text": "acc",
                "accessory": pick(json!({ "id": "acc" })) }),
    ]
}

async fn options_setup() -> (TestServer, Receiver, Client, Client, Client, String, Value) {
    let rx = start_receiver(|h| {
        let q = h.json()["data"]["query"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        Answer::json(&json!({ "options": [
            { "value": format!("{q}-1"), "label": format!("{q} one") }] }))
    })
    .await;
    let srv = start_with(allow_receiver(&rx)).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "lister", Some(&g.id)).await;
    bot.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/hook"), "events": ["interaction"] }),
    )
    .await
    .expect(201);
    let r = post_blocks(&bot, &g.id, pick_blocks()).await;
    r.expect(201);
    (srv, rx, a, b, bot, g.id, r.json())
}

#[tokio::test]
async fn a_message_select_loads_its_options_from_the_app() {
    let (_srv, rx, _a, b, _bot, conv, m) = options_setup().await;
    let ts = m["ts"].as_u64().unwrap();
    let url = format!("/conversations/{conv}/messages/{ts}/options");
    let hash = "0";
    let r = b
        .wpost(
            &url,
            &json!({ "action": "pick", "query": "al", "hash": hash }),
        )
        .await;
    r.expect(200);
    assert_eq!(r.json()["options"][0]["value"], "al-1");
    let body = rx.wait_deliveries(1).await[0].json();
    assert_eq!(body["data"]["kind"], "options_query");
    assert_eq!(body["data"]["query"], "al");
    assert_eq!(body["data"]["user"], b.user_id.as_str());
    assert_eq!(body["data"]["action"]["id"], "pick");
    assert_eq!(body["data"]["message"]["ts"], ts);
    assert_eq!(body["data"]["message"]["conversation"], conv.as_str());
    // A section accessory and a one character query of the multi select.
    b.wpost(
        &url,
        &json!({ "action": "acc", "query": "zz", "hash": hash }),
    )
    .await
    .expect(200);
    b.wpost(
        &url,
        &json!({ "action": "many", "query": "z", "hash": hash }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn a_message_options_query_is_checked_before_the_app_is_asked() {
    let (_srv, rx, a, b, bot, conv, m) = options_setup().await;
    let ts = m["ts"].as_u64().unwrap();
    let url = format!("/conversations/{conv}/messages/{ts}/options");
    for bad in [
        json!({ "action": "pick", "query": "", "hash": "0" }),
        json!({ "action": "pick", "query": "a", "hash": "0" }),
        json!({ "action": "pick", "query": "x".repeat(201), "hash": "0" }),
        json!({ "action": "pick", "query": "abc" }),
        json!({ "query": "abc", "hash": "0" }),
        json!({ "action": "go", "query": "abc", "hash": "0" }),
    ] {
        let r = b.wpost(&url, &bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", String::from_utf8_lossy(&r.body));
    }
    b.wpost(
        &url,
        &json!({ "action": "nope", "query": "abc", "hash": "0" }),
    )
    .await
    .expect(404);
    b.wpost(
        &url,
        &json!({ "action": "pick", "query": "abc", "hash": "7" }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    // An edit changes the hash.
    let edited = bot
        .wpatch(
            &format!("/conversations/{conv}/messages/{ts}"),
            &json!({ "content": { "blocks": pick_blocks() } }),
        )
        .await;
    edited.expect(200);
    b.wpost(
        &url,
        &json!({ "action": "pick", "query": "abc", "hash": "0" }),
    )
    .await
    .expect(409);
    let hash = edited.json()["edited"].as_u64().unwrap().to_string();
    b.wpost(
        &url,
        &json!({ "action": "pick", "query": "abc", "hash": hash }),
    )
    .await
    .expect(200);
    // Somebody who cannot read the conversation cannot use it as a lookup.
    let vault = a.create_channel("vault", "private", &[]).await;
    let secret = post_blocks(&bot_in(&a, &vault.id).await, &vault.id, pick_blocks())
        .await
        .json();
    b.wpost(
        &format!(
            "/conversations/{}/messages/{}/options",
            vault.id, secret["ts"]
        ),
        &json!({ "action": "pick", "query": "abc", "hash": "0" }),
    )
    .await
    .expect(404);
    // A message of a person has nobody to ask.
    let plain = a.post(&conv, "hi").await;
    let r = b
        .wpost(
            &format!("/conversations/{conv}/messages/{}/options", plain.ts),
            &json!({ "action": "pick", "query": "abc", "hash": "0" }),
        )
        .await;
    assert!(matches!(r.status, 400 | 404), "{}", r.status);
    assert_eq!(rx.deliveries().len(), 1, "only the one good query");
}

async fn bot_in(admin: &Client, conv: &str) -> Client {
    let (_, bot) = full_bot_named(admin, conv).await;
    bot
}

async fn full_bot_named(admin: &Client, conv: &str) -> (String, Client) {
    let id = make_bot(admin, "vaultbot").await;
    let r = admin
        .wpost(
            &format!("/bots/{id}/tokens"),
            &json!({ "name": "t", "scopes": crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES, &["subscriptions"]]) }),
        )
        .await;
    r.expect(201);
    let token = r.json()["token"].as_str().unwrap().to_owned();
    let c = Client::new(&admin.base, &token).await;
    admin
        .post_json(
            &admin.wpath(&format!("/conversations/{conv}/members")),
            &json!({ "user_ids": [id] }),
        )
        .await
        .expect(200);
    (id, c)
}

#[tokio::test]
async fn a_message_select_with_a_query_is_accepted_everywhere_a_control_is() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "lister", Some(&g.id)).await;
    // Bounds are the same as in a view.
    for (q, ok) in [
        (json!({ "min_length": 0 }), false),
        (json!({ "min_length": 11 }), false),
        (json!({ "min_length": 10 }), true),
        (json!({ "colour": 1 }), false),
        (json!({}), true),
    ] {
        let r = post_blocks(
            &bot,
            &g.id,
            vec![json!({ "type": "actions", "elements": [pick(json!({ "options_query": q }))] })],
        )
        .await;
        assert_eq!(r.status, if ok { 201 } else { 400 }, "{q}");
    }
}
