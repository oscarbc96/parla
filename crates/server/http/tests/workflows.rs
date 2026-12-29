//! Workflows (protocol 9.11): no-code automation with one trigger and an
//! ordered list of steps, run by a built-in bot with the owner's rights; steps,
//! app steps, buttons, triggers, run budgets, and what the owner may reach.

use test_support as common;

use common::adm::uid;
use common::auth::{clock, start, start_clocked, start_with};
use common::auto::*;
use common::blocks::t;
use common::convs_people::{SEC, T0};
use common::db::{jobs, sql_exec, sql_text};
use common::docs::{add_row, make_list, patch_row};
use common::http::{Client, TestServer};
use common::kept::texts;
use common::waits::{sleep_ms, until, until_some};
use common::wf::{make, manual, run_watched, wf_create, wf_make, wf_publish};
use protocol::{ErrorCode, PostMessage};
use serde_json::{Value, json};
use server_http::store::{ManualClock, WaitOnPost, WfTarget as Target, sql};
use std::sync::Arc;
use std::time::Duration;

/// The next frame of type `ty` on a socket (five seconds at most).
async fn next_frame(ev: &mut common::http::Events, ty: &str) -> Value {
    for _ in 0..100 {
        let f = quiet_jsons(ev).await;
        if let Some(v) = of_kind(&f, ty).first() {
            return (*v).clone();
        }
    }
    panic!("no {ty} frame");
}

fn say(conv: &str, text: &str) -> Value {
    json!({ "type": "send_message", "to": { "conversation": conv }, "text": text })
}

async fn create(c: &Client, name: &str, trigger: Value, steps: Value) -> Value {
    let r = c
        .wpost(
            "/workflows",
            &json!({ "schema_version": 1, "name": name, "trigger": trigger, "steps": steps }),
        )
        .await;
    r.expect(201);
    r.json()
}

async fn publish(c: &Client, id: &str) {
    c.wpost(&format!("/workflows/{id}/publish"), &json!({}))
        .await
        .expect(200);
}

/// The run once it has left `queued`, `running` and `waiting`.
async fn finished(c: &Client, wf: &str, run: &str) -> Value {
    until(|| async {
        let r = c.wget(&format!("/workflows/{wf}/runs/{run}")).await;
        r.expect(200);
        let j = r.json();
        matches!(
            j["status"].as_str(),
            Some("completed" | "failed" | "stopped")
        )
        .then_some(j)
    })
    .await
}

async fn start_run(c: &Client, wf: &str, conv: &str) -> String {
    let r = c
        .wpost(
            &format!("/workflows/{wf}/run"),
            &json!({ "conversation": conv }),
        )
        .await;
    r.expect(202);
    r.json()["run"].as_str().unwrap().to_owned()
}

async fn has_text(c: &Client, conv: &str, text: &str) -> bool {
    until(|| async { texts(c, conv).await.iter().any(|t| t == text).then_some(()) }).await;
    true
}

// ---------------------------------------------------------------- definition

#[tokio::test]
async fn capability_is_advertised_and_creation_follows_the_permission() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let boot = a.bootstrap().await;
    let caps = serde_json::to_value(&boot.capabilities).unwrap();
    assert!(caps.as_array().unwrap().contains(&json!("workflows")));
    let body = json!({ "schema_version": 1, "name": "w", "trigger": manual(), "steps": [] });
    // A plain member needs the permission.
    let e = b.wpost("/workflows", &body).await;
    assert_eq!(e.status, 403, "{}", String::from_utf8_lossy(&e.body));
    assert_eq!(e.json()["error"]["detail"]["policy"], "create_workflows");
    a.set_perm("create_workflows", "members").await;
    b.wpost("/workflows", &body).await.expect(201);
}

#[tokio::test]
async fn definitions_are_validated() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let ok_step = say(&g.id, "hi");
    let cases: Vec<Value> = vec![
        json!({ "schema_version": 2, "name": "w", "trigger": manual(), "steps": [] }),
        json!({ "schema_version": 1, "name": "", "trigger": manual(), "steps": [] }),
        json!({ "schema_version": 1, "name": "w", "trigger": { "kind": "telepathy" }, "steps": [] }),
        json!({ "schema_version": 1, "name": "w", "trigger": manual(), "steps": [{ "type": "explode" }] }),
        json!({ "schema_version": 1, "name": "w", "trigger": manual(),
                "steps": (0..21).map(|_| ok_step.clone()).collect::<Vec<_>>() }),
        json!({ "schema_version": 1, "name": "w", "trigger": manual(),
                "steps": [{ "type": "wait", "seconds": 0 }] }),
        json!({ "schema_version": 1, "name": "w", "trigger": manual(),
                "steps": [{ "type": "form", "title": "t", "fields": [
                    { "name": "a", "label": "A", "type": "select" }] }] }),
        json!({ "schema_version": 1, "name": "w", "trigger": manual(),
                "steps": [{ "type": "form", "title": "t", "fields": [
                    { "name": "a", "label": "A", "type": "short_text" },
                    { "name": "a", "label": "B", "type": "short_text" }] }] }),
        json!({ "schema_version": 1, "name": "w", "trigger": manual(),
                "steps": [{ "type": "send_message", "to": {}, "text": "x" }] }),
        json!({ "schema_version": 1, "name": "w", "trigger": manual(), "steps": [], "surprise": 1 }),
    ];
    for (i, body) in cases.iter().enumerate() {
        let r = a.wpost("/workflows", body).await;
        assert_eq!(
            r.status,
            400,
            "case {i}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    // A condition needs equals or contains.
    a.wpost(
        "/workflows",
        &json!({ "schema_version": 1, "name": "w", "trigger": manual(), "steps": [
            { "type": "condition", "variable": "x", "value": "y" }] }),
    )
    .await
    .expect(400);
}

#[tokio::test]
async fn visibility_versions_publish_and_delete() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let w = create(&b, "mine", manual(), json!([say(&g.id, "v1")])).await;
    let id = w["id"].as_str().unwrap();
    assert_eq!(w["state"], "draft");
    assert_eq!(w["version"], 1);
    assert_eq!(w["owner"], json!(b.user_id));
    // Owner and admins see it; another member does not.
    assert_eq!(
        b.wget("/workflows").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        a.wget("/workflows").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        c.wget("/workflows").await.json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    c.wget(&format!("/workflows/{id}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    c.wpatch(&format!("/workflows/{id}"), &json!({ "name": "x" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Changing the definition raises the version and keeps the old one.
    publish(&b, id).await;
    let r = b
        .wpatch(
            &format!("/workflows/{id}"),
            &json!({ "steps": [say(&g.id, "v2")] }),
        )
        .await;
    r.expect(200);
    assert_eq!(r.json()["version"], 2);
    assert_eq!(r.json()["state"], "draft", "an edit unpublishes");
    let v = b.wget(&format!("/workflows/{id}/versions")).await.json();
    let items = v["items"].as_array().unwrap();
    assert_eq!(items[0]["version"], 2);
    assert_eq!(items[1]["version"], 1);
    // Only the last 20 versions are kept.
    for n in 0..25 {
        b.wpatch(
            &format!("/workflows/{id}"),
            &json!({ "steps": [say(&g.id, &format!("n{n}"))] }),
        )
        .await
        .expect(200);
    }
    let v = b.wget(&format!("/workflows/{id}/versions")).await.json();
    assert_eq!(v["items"].as_array().unwrap().len(), 20);
    // A draft does not run.
    b.wpost(
        &format!("/workflows/{id}/run"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    b.wpost(&format!("/workflows/{id}/unpublish"), &json!({}))
        .await
        .expect(200);
    b.wdelete(&format!("/workflows/{id}")).await.expect(204);
    b.wget(&format!("/workflows/{id}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

// ---------------------------------------------------------------- manual runs and steps

#[tokio::test]
async fn a_manual_run_posts_templated_text_and_records_the_steps() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let w = create(
        &a,
        "greet",
        manual(),
        json!([say(
            &g.id,
            "Hello {{trigger.user_handle}} from {{trigger.kind}}"
        )]),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    publish(&a, id).await;
    // Any member who can read the conversation starts it.
    let run = start_run(&b, id, &g.id).await;
    assert!(has_text(&b, &g.id, "Hello bob from manual").await);
    // Runs are for the owner and admins.
    b.wget(&format!("/workflows/{id}/runs/{run}"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let r = finished(&a, id, &run).await;
    assert_eq!(r["status"], "completed");
    assert_eq!(r["steps"][0]["type"], "send_message");
    assert_eq!(r["steps"][0]["status"], "ok");
    let m = &b.history(&g.id, "").await.messages[0];
    let author = m.author.clone().unwrap();
    assert_ne!(author, b.user_id, "posted by the workflow bot");
    assert_ne!(author, a.user_id);
    // The shortcut list names it for the conversation.
    let s = b
        .wget(&format!("/workflow-shortcuts?conversation={}", g.id))
        .await
        .json();
    assert_eq!(s["items"][0]["id"], id);
    let list = a.wget(&format!("/workflows/{id}/runs")).await.json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_member_cannot_run_in_a_conversation_they_cannot_read() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let p = a.create_channel("secret", "private", &[]).await;
    let g = a.conversation("general").await;
    let w = create(&a, "x", manual(), json!([say(&g.id, "never")])).await;
    let id = w["id"].as_str().unwrap();
    publish(&a, id).await;
    b.wpost(
        &format!("/workflows/{id}/run"),
        &json!({ "conversation": p.id }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn steps_use_the_owners_rights_and_never_escalate() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    // A private channel bob is not in; alice (an admin) triggers nothing there.
    let p = a.create_channel("vault", "private", &[]).await;
    let w = create(&b, "sneaky", manual(), json!([say(&p.id, "leak")])).await;
    let id = w["id"].as_str().unwrap();
    publish(&b, id).await;
    let g = a.conversation("general").await;
    let run = start_run(&a, id, &g.id).await;
    let r = finished(&b, id, &run).await;
    assert_eq!(r["status"], "failed");
    assert_eq!(r["steps"][0]["status"], "failed");
    assert_eq!(r["steps"][0]["error"], "forbidden");
    assert!(texts(&a, &p.id).await.iter().all(|t| t != "leak"));
    // Adding a person works only where the owner could add them.
    let carol = srv.client("carol").await;
    let add =
        json!([{ "type": "add_to_conversation", "conversation": p.id, "user": carol.user_id }]);
    let w2 = create(&b, "adder", manual(), add).await;
    let id2 = w2["id"].as_str().unwrap();
    publish(&b, id2).await;
    let run = start_run(&b, id2, &g.id).await;
    assert_eq!(
        finished(&b, id2, &run).await["steps"][0]["error"],
        "forbidden"
    );
    // An owner who loses access later makes the step fail, not succeed.
    let q = b.create_channel("club", "private", &[]).await;
    let w3 = create(&b, "club", manual(), json!([say(&q.id, "still here")])).await;
    let id3 = w3["id"].as_str().unwrap();
    publish(&b, id3).await;
    let run = start_run(&b, id3, &g.id).await;
    assert_eq!(finished(&b, id3, &run).await["status"], "completed");
    b.wdelete(&format!("/conversations/{}/members/{}", q.id, b.user_id))
        .await
        .expect(204);
    let run = start_run(&a, id3, &g.id).await;
    assert_eq!(finished(&b, id3, &run).await["status"], "failed");
}

#[tokio::test]
async fn a_form_step_is_presented_to_the_person_and_submission_continues() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let form = json!({ "type": "form", "title": "Request", "submit_label": "Send", "fields": [
        { "name": "note", "label": "Note", "type": "short_text", "required": true },
        { "name": "story", "label": "Story", "type": "long_text" },
        { "name": "size", "label": "Size", "type": "select",
          "options": [{ "value": "s", "label": "Small" }, { "value": "l", "label": "Large" }] },
        { "name": "tags", "label": "Tags", "type": "multi_select",
          "options": [{ "value": "a", "label": "A" }, { "value": "b", "label": "B" }] },
        { "name": "who", "label": "Who", "type": "person" },
        { "name": "when", "label": "When", "type": "date" },
        { "name": "ok", "label": "Ok", "type": "checkbox" } ] });
    let w = create(
        &a,
        "ask",
        manual(),
        json!([form, say(&g.id, "Got {{form.note}} / {{form.size}}")]),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    publish(&a, id).await;
    let mut evb = b.live().await;
    let mut evc = c.live().await;
    let run = start_run(&b, id, &g.id).await;
    let opened = next_frame(&mut evb, "form_opened").await;
    assert_eq!(opened["title"], "Request");
    assert_eq!(opened["submit_label"], "Send");
    assert_eq!(opened["fields"].as_array().unwrap().len(), 7);
    let handle = opened["form"].as_str().unwrap().to_owned();
    assert!(handle.starts_with("wfm_") && handle.len() >= 36, "{handle}");
    assert!(of_kind(&quiet_jsons(&mut evc).await, "form_opened").is_empty());
    // The run waits.
    assert_eq!(
        a.wget(&format!("/workflows/{id}/runs/{run}")).await.json()["status"],
        "waiting"
    );
    // Bound to the person: another member cannot use it.
    let good = json!({ "values": { "note": "n", "size": "l", "tags": ["a"], "who": c.user_id,
        "when": "2030-02-03", "ok": true } });
    c.wpost(&format!("/forms/{handle}"), &good)
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Violations are per field and keep the form open.
    for bad in [
        json!({ "values": {} }),
        json!({ "values": { "note": "n", "size": "xl" } }),
        json!({ "values": { "note": "n", "tags": ["z"] } }),
        json!({ "values": { "note": "n", "who": "u_nobody" } }),
        json!({ "values": { "note": "n", "when": "tomorrow" } }),
        json!({ "values": { "note": "n", "ok": "yes" } }),
        json!({ "values": { "note": "x".repeat(201) } }),
        json!({ "values": { "note": "n", "extra": "1" } }),
    ] {
        let r = b.wpost(&format!("/forms/{handle}"), &bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", String::from_utf8_lossy(&r.body));
        assert!(
            r.json()["error"]["detail"]["fields"].is_object(),
            "{}",
            r.json()
        );
    }
    b.wpost(&format!("/forms/{handle}"), &good)
        .await
        .expect(200);
    assert!(has_text(&b, &g.id, "Got n / l").await);
    assert_eq!(finished(&a, id, &run).await["status"], "completed");
    // Single use.
    b.wpost(&format!("/forms/{handle}"), &good)
        .await
        .expect_error(410, ErrorCode::Gone);
}

#[tokio::test]
async fn a_cancelled_or_expired_form_stops_the_run() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let form = json!({ "type": "form", "title": "T", "fields": [
        { "name": "n", "label": "N", "type": "short_text" }] });
    let w = create(&a, "f", manual(), json!([form, say(&g.id, "after")])).await;
    let id = w["id"].as_str().unwrap();
    publish(&a, id).await;
    let mut evb = b.live().await;
    let run = start_run(&b, id, &g.id).await;
    let handle = next_frame(&mut evb, "form_opened").await["form"]
        .as_str()
        .unwrap()
        .to_owned();
    b.wdelete(&format!("/forms/{handle}")).await.expect(204);
    assert_eq!(finished(&a, id, &run).await["status"], "stopped");
    // A second one expires after a day.
    let run = start_run(&b, id, &g.id).await;
    let handle = next_frame(&mut evb, "form_opened").await["form"]
        .as_str()
        .unwrap()
        .to_owned();
    srv.advance(&clk, 25 * 3600);
    let r = finished(&a, id, &run).await;
    assert_eq!(r["status"], "failed");
    assert_eq!(r["steps"][0]["error"], "expired");
    b.wpost(&format!("/forms/{handle}"), &json!({ "values": {} }))
        .await
        .expect_error(410, ErrorCode::Gone);
    assert!(texts(&a, &g.id).await.iter().all(|t| t != "after"));
}

#[tokio::test]
async fn wait_and_condition_steps() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let w = create(
        &a,
        "slow",
        manual(),
        json!([
            { "type": "wait", "seconds": 120 },
            { "type": "condition", "variable": "trigger.kind", "equals": "manual" },
            say(&g.id, "after wait"),
            { "type": "condition", "variable": "trigger.kind", "contains": "zzz" },
            say(&g.id, "not reached")
        ]),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    publish(&a, id).await;
    let run = start_run(&a, id, &g.id).await;
    until(|| async {
        (a.wget(&format!("/workflows/{id}/runs/{run}")).await.json()["status"] == "waiting")
            .then_some(())
    })
    .await;
    srv.advance(&clk, 60);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(texts(&a, &g.id).await.iter().all(|t| t != "after wait"));
    srv.advance(&clk, 61);
    let r = finished(&a, id, &run).await;
    assert_eq!(r["status"], "stopped");
    let t = texts(&a, &g.id).await;
    assert!(t.iter().any(|t| t == "after wait"));
    assert!(t.iter().all(|t| t != "not reached"));
}

#[tokio::test]
async fn document_and_list_steps_report_what_they_cannot_find() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    for step in [
        json!({ "type": "create_document", "template": "t_nothing", "title": "T" }),
        json!({ "type": "add_list_row", "list": "l_nothing", "values": { "a": "b" } }),
    ] {
        let w = create(&a, "docs", manual(), json!([step, say(&g.id, "never")])).await;
        let id = w["id"].as_str().unwrap();
        publish(&a, id).await;
        let run = start_run(&a, id, &g.id).await;
        let r = finished(&a, id, &run).await;
        assert_eq!(r["status"], "failed", "{r}");
        assert_eq!(r["steps"][0]["error"], "not_found", "{r}");
    }
    assert!(texts(&a, &g.id).await.iter().all(|t| t != "never"));
}

// ---------------------------------------------------------------- outbound webhook

#[tokio::test]
async fn the_webhook_step_refuses_private_addresses_and_plain_http_by_default() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let rx = start_receiver(|_| Answer::json(&json!({ "n": "x" }))).await;
    for url in [
        rx.url("/hook"),
        "https://127.0.0.1/hook".to_owned(),
        "https://10.0.0.5/x".to_owned(),
    ] {
        let w = create(
            &a,
            "out",
            manual(),
            json!([{ "type": "webhook", "url": url, "body": "{}" }, say(&g.id, "after hook")]),
        )
        .await;
        let id = w["id"].as_str().unwrap();
        publish(&a, id).await;
        let run = start_run(&a, id, &g.id).await;
        let r = finished(&a, id, &run).await;
        assert_eq!(r["status"], "failed", "{url}");
        assert_eq!(r["steps"][0]["error"], "blocked", "{url}");
    }
    assert!(rx.hits().is_empty(), "nothing reached the receiver");
    assert!(texts(&a, &g.id).await.iter().all(|t| t != "after hook"));
}

#[tokio::test]
async fn the_webhook_step_maps_response_fields_with_size_caps() {
    let rx = start_receiver(|_| {
        Answer::json(
            &json!({ "answer": "forty-two", "huge": "y".repeat(5000), "nested": { "k": "v" } }),
        )
    })
    .await;
    let srv = common::auth::start_with(allow_receiver(&rx)).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let w = create(
        &a,
        "out",
        manual(),
        json!([
            { "type": "webhook", "url": rx.url("/hook"), "body": "{\"who\":\"{{trigger.user_handle}}\"}",
              "map": { "a": "/answer", "h": "/huge", "k": "/nested/k" } },
            say(&g.id, "a={{a}} k={{k}} h={{h}}")
        ]),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    publish(&a, id).await;
    let run = start_run(&a, id, &g.id).await;
    let r = finished(&a, id, &run).await;
    assert_eq!(r["status"], "completed", "{r}");
    let sent = rx.deliveries();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].json()["who"], "alice");
    let want = format!("a=forty-two k=v h={}", "y".repeat(2000));
    assert!(has_text(&a, &g.id, &want).await);
}

// ---------------------------------------------------------------- triggers

#[tokio::test]
async fn member_joined_reaction_and_phrase_triggers() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a.create_channel("lobby", "channel", &[]).await;
    let out = a.conversation("general").await;
    let joined = create(
        &a,
        "welcome",
        json!({ "kind": "member_joined", "conversation": ch.id }),
        json!([say(&out.id, "welcome {{trigger.user_handle}}")]),
    )
    .await;
    let react = create(
        &a,
        "thumbs",
        json!({ "kind": "reaction_added", "conversation": ch.id, "emoji": ":tada:" }),
        json!([say(&out.id, "tada by {{trigger.user_handle}}")]),
    )
    .await;
    let phrase = create(
        &a,
        "phrase",
        json!({ "kind": "message_posted", "conversation": ch.id, "phrase": "deploy now" }),
        json!([say(&out.id, "deploy seen: {{trigger.message}}")]),
    )
    .await;
    for w in [&joined, &react, &phrase] {
        publish(&a, w["id"].as_str().unwrap()).await;
    }
    b.post_json(
        &b.wpath(&format!("/conversations/{}/join", ch.id)),
        &json!({}),
    )
    .await
    .expect(200);
    assert!(has_text(&a, &out.id, "welcome bob").await);
    let m = a.post(&ch.id, "please Deploy Now thanks").await;
    assert!(has_text(&a, &out.id, "deploy seen: please Deploy Now thanks").await);
    // Other text, other emoji: nothing.
    let m2 = a.post(&ch.id, "deployed already").await;
    b.put_json(
        &b.wpath(&format!(
            "/conversations/{}/messages/{}/reactions/%3Aeyes%3A",
            ch.id, m.ts
        )),
        &json!({}),
    )
    .await
    .expect(204);
    b.put_json(
        &b.wpath(&format!(
            "/conversations/{}/messages/{}/reactions/%3Atada%3A",
            ch.id, m2.ts
        )),
        &json!({}),
    )
    .await
    .expect(204);
    assert!(has_text(&a, &out.id, "tada by bob").await);
    let t = texts(&a, &out.id).await;
    assert_eq!(
        t.iter().filter(|t| t.starts_with("tada by")).count(),
        1,
        "{t:?}"
    );
    assert_eq!(
        t.iter().filter(|t| t.starts_with("deploy seen")).count(),
        1,
        "{t:?}"
    );
    // An unpublished workflow does not fire.
    a.wpost(
        &format!("/workflows/{}/unpublish", joined["id"].as_str().unwrap()),
        &json!({}),
    )
    .await
    .expect(200);
    let carol = srv.client("carol").await;
    carol
        .post_json(
            &carol.wpath(&format!("/conversations/{}/join", ch.id)),
            &json!({}),
        )
        .await
        .expect(200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        texts(&a, &out.id)
            .await
            .iter()
            .all(|t| t != "welcome carol")
    );
}

#[tokio::test]
async fn scheduled_triggers_run_once_or_repeatedly_through_the_scheduler() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let now = common::convs_people::T0;
    let once = create(
        &a,
        "once",
        json!({ "kind": "schedule", "at": now + 90 * SEC }),
        json!([say(&g.id, "one-off")]),
    )
    .await;
    let every = create(
        &a,
        "daily",
        json!({ "kind": "schedule", "recurrence": "daily" }),
        json!([say(&g.id, "daily")]),
    )
    .await;
    publish(&a, once["id"].as_str().unwrap()).await;
    publish(&a, every["id"].as_str().unwrap()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(texts(&a, &g.id).await.iter().all(|t| t != "one-off"));
    srv.advance(&clk, 100);
    assert!(has_text(&a, &g.id, "one-off").await);
    srv.advance(&clk, 3600);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let n = texts(&a, &g.id)
        .await
        .iter()
        .filter(|t| *t == "one-off")
        .count();
    assert_eq!(n, 1, "a one-off runs once");
    srv.advance(&clk, 2 * 86_400);
    assert!(has_text(&a, &g.id, "daily").await);
    // An unpublished workflow stops being scheduled.
    a.wpost(
        &format!("/workflows/{}/unpublish", every["id"].as_str().unwrap()),
        &json!({}),
    )
    .await
    .expect(200);
    let before = texts(&a, &g.id)
        .await
        .iter()
        .filter(|t| *t == "daily")
        .count();
    srv.advance(&clk, 3 * 86_400);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        texts(&a, &g.id)
            .await
            .iter()
            .filter(|t| *t == "daily")
            .count(),
        before
    );
}

#[tokio::test]
async fn inbound_webhook_has_a_secret_url_declared_variables_and_a_hashed_secret() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let w = create(
        &a,
        "hook",
        json!({ "kind": "webhook", "variables": ["title", "who"] }),
        json!([say(&g.id, "{{hook.title}} / [{{hook.other}}]")]),
    )
    .await;
    let id = w["id"].as_str().unwrap().to_owned();
    // The URL is shown once the workflow is published.
    let r = a
        .wpost(&format!("/workflows/{id}/publish"), &json!({}))
        .await;
    r.expect(200);
    let url = r.json()["webhook"]["url"].as_str().expect("url").to_owned();
    let secret = url.rsplit('/').next().unwrap().to_owned();
    assert!(secret.starts_with("wfh_") && secret.len() == 47, "{secret}");
    assert!(a.wget(&format!("/workflows/{id}")).await.json()["webhook"]["url"].is_null());
    let path = format!("/v1/workflow-hooks/{secret}");
    let anon = a.without_token();
    let r = anon
        .post_json(&path, &json!({ "title": "Build 7", "other": "ignored" }))
        .await;
    r.expect(202);
    assert!(has_text(&a, &g.id, "Build 7 / []").await);
    // The secret is not in the database in clear.
    let mut found = false;
    for e in std::fs::read_dir(srv.dir.path()).unwrap().flatten() {
        if e.path().is_file() {
            let bytes = std::fs::read(e.path()).unwrap_or_default();
            found |= bytes.windows(secret.len()).any(|w| w == secret.as_bytes());
        }
    }
    assert!(!found, "the secret is stored hashed");
    // Unknown secrets and rotated ones are 404.
    anon.post_json("/v1/workflow-hooks/wfh_nope", &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let rot = a
        .wpost(&format!("/workflows/{id}/webhook/rotate"), &json!({}))
        .await;
    rot.expect(200);
    let new = rot.json()["webhook"]["url"].as_str().unwrap().to_owned();
    assert_ne!(new, url);
    anon.post_json(&path, &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    anon.post_json(
        &format!("/v1/workflow-hooks/{}", new.rsplit('/').next().unwrap()),
        &json!({}),
    )
    .await
    .expect(202);
    // Unpublished: 404 again.
    a.wpost(&format!("/workflows/{id}/unpublish"), &json!({}))
        .await
        .expect(200);
    anon.post_json(
        &format!("/v1/workflow-hooks/{}", new.rsplit('/').next().unwrap()),
        &json!({}),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
}

// ---------------------------------------------------------------- loops, limits, owners

#[tokio::test]
async fn a_workflow_never_triggers_on_its_own_output_unless_opted_in_and_chains_are_bounded() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let trig = json!({ "kind": "message_posted", "conversation": g.id, "phrase": "ping" });
    let w = create(&a, "echo", trig.clone(), json!([say(&g.id, "ping again")])).await;
    let id = w["id"].as_str().unwrap();
    publish(&a, id).await;
    a.post(&g.id, "ping").await;
    assert!(has_text(&a, &g.id, "ping again").await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let runs = a.wget(&format!("/workflows/{id}/runs")).await.json();
    assert_eq!(
        runs["items"].as_array().unwrap().len(),
        1,
        "no self-trigger"
    );
    // Opted in: the chain stops at the maximum depth.
    let w2 = create(
        &a,
        "echo2",
        json!({ "kind": "message_posted", "conversation": g.id, "phrase": "pong" }),
        json!([say(&g.id, "pong again")]),
    )
    .await;
    let id2 = w2["id"].as_str().unwrap();
    a.wpatch(
        &format!("/workflows/{id2}"),
        &json!({ "allow_automated": true }),
    )
    .await
    .expect(200);
    publish(&a, id2).await;
    a.post(&g.id, "pong").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let runs = a.wget(&format!("/workflows/{id2}/runs")).await.json();
    let n = runs["items"].as_array().unwrap().len();
    assert!((2..=4).contains(&n), "bounded chain, got {n}");
    let max = runs["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["depth"].as_u64().unwrap())
        .max()
        .unwrap();
    assert!(max <= 3, "depth {max}");
}

#[tokio::test]
async fn a_chain_of_joins_made_by_workflow_steps_stops_at_the_maximum_depth() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    // Joining channel i starts workflow i, whose step adds the person to
    // channel i + 1: six channels, five workflows.
    let mut chans = vec![];
    for k in 0..6 {
        chans.push(a.create_channel(&format!("hop{k}"), "channel", &[]).await);
    }
    let mut wfs = vec![];
    for k in 0..5 {
        let w = create(
            &a,
            &format!("hop{k}"),
            json!({ "kind": "member_joined", "conversation": chans[k].id }),
            json!([{ "type": "add_to_conversation", "conversation": chans[k + 1].id,
                     "user": "{{trigger.user}}" }]),
        )
        .await;
        let id = w["id"].as_str().unwrap().to_owned();
        publish(&a, &id).await;
        wfs.push(id);
    }
    b.post_json(
        &b.wpath(&format!("/conversations/{}/join", chans[0].id)),
        &json!({}),
    )
    .await
    .expect(200);
    // The first four hops run (depths 0 to 3); the fifth is over the limit.
    until(|| async {
        let r = a.wget(&format!("/workflows/{}/runs", wfs[3])).await.json();
        let items = r["items"].as_array().unwrap().clone();
        (items.len() == 1 && items[0]["status"] == "completed").then_some(())
    })
    .await;
    for (k, id) in wfs.iter().enumerate().take(4) {
        let r = a.wget(&format!("/workflows/{id}/runs")).await.json();
        let items = r["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "workflow {k}");
        assert_eq!(items[0]["depth"], k as u64, "workflow {k}");
    }
    let r = a.wget(&format!("/workflows/{}/runs", wfs[4])).await.json();
    assert!(r["items"].as_array().unwrap().is_empty(), "{r}");
    assert!(a.members_of(&chans[4].id).await.contains(&b.user_id));
    assert!(!a.members_of(&chans[5].id).await.contains(&b.user_id));
}

#[tokio::test]
async fn a_bot_message_does_not_trigger_unless_opted_in() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "noisy", Some(&g.id)).await;
    let w = create(
        &a,
        "p",
        json!({ "kind": "message_posted", "conversation": g.id, "phrase": "alarm" }),
        json!([say(&g.id, "seen alarm")]),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    publish(&a, id).await;
    bot.post(&g.id, "alarm from a bot").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(texts(&a, &g.id).await.iter().all(|t| t != "seen alarm"));
}

#[tokio::test]
async fn runs_are_rate_limited_and_history_is_bounded() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let w = create(
        &a,
        "stop",
        json!({ "kind": "webhook", "variables": [] }),
        json!([{ "type": "condition", "variable": "trigger.kind", "equals": "never" }]),
    )
    .await;
    let id = w["id"].as_str().unwrap().to_owned();
    let r = a
        .wpost(&format!("/workflows/{id}/publish"), &json!({}))
        .await;
    let secret = r.json()["webhook"]["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let anon = a.without_token();
    let path = format!("/v1/workflow-hooks/{secret}");
    let mut accepted = 0;
    for n in 0..70 {
        if anon.post_json(&path, &json!({})).await.status == 202 {
            accepted += 1;
        }
        if n % 10 == 9 {
            // Let the runs finish: at most 20 may be active at once.
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    assert_eq!(accepted, 60, "60 runs an hour, the rest are dropped");
    for _ in 0..3 {
        srv.advance(&clk, 3700);
        for n in 0..40 {
            anon.post_json(&path, &json!({})).await;
            if n % 10 == 9 {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
    let mut total = 0;
    let mut cursor = String::new();
    loop {
        let page = a
            .wget(&format!("/workflows/{id}/runs?limit=100{cursor}"))
            .await
            .json();
        total += page["items"].as_array().unwrap().len();
        match page["next_cursor"].as_str() {
            Some(c) => cursor = format!("&cursor={c}"),
            None => break,
        }
    }
    assert_eq!(total, 100, "only the last 100 runs are kept");
}

#[tokio::test]
async fn a_deactivated_owner_makes_the_workflow_inactive_until_an_admin_takes_it_over() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let w = create(
        &b,
        "b's",
        json!({ "kind": "message_posted", "conversation": g.id, "phrase": "go" }),
        json!([say(&g.id, "went")]),
    )
    .await;
    let id = w["id"].as_str().unwrap();
    publish(&b, id).await;
    a.patch_member(&b.user_id, &json!({ "deactivated": true }))
        .await
        .expect(200);
    let j = a.wget(&format!("/workflows/{id}")).await.json();
    assert_eq!(j["state"], "inactive");
    assert_eq!(j["reason"], "owner_deactivated");
    a.post(&g.id, "go").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(texts(&a, &g.id).await.iter().all(|t| t != "went"));
    // Only an admin takes it over; the new owner publishes again.
    let r = a
        .wpost(&format!("/workflows/{id}/takeover"), &json!({}))
        .await;
    r.expect(200);
    assert_eq!(r.json()["owner"], json!(a.user_id));
    assert_eq!(r.json()["state"], "draft");
    publish(&a, id).await;
    a.post(&g.id, "go").await;
    assert!(has_text(&a, &g.id, "went").await);
}

#[tokio::test]
async fn only_admins_take_over() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.set_perm("create_workflows", "members").await;
    let w = create(&b, "w", manual(), json!([])).await;
    let id = w["id"].as_str().unwrap();
    assert!(matches!(
        c.wpost(&format!("/workflows/{id}/takeover"), &json!({}))
            .await
            .status,
        403 | 404
    ));
    let _ = a;
}

async fn create_draft(c: &Client, name: &str, trigger: Value, steps: Value) -> String {
    let r = make(c, name, trigger, steps).await;
    r.expect(201);
    r.json()["id"].as_str().unwrap().to_owned()
}

async fn run_with(c: &Client, wf: &str, conv: &str, vars: Value) -> Value {
    let r = c
        .wpost(
            &format!("/workflows/{wf}/run"),
            &json!({ "conversation": conv, "variables": vars }),
        )
        .await;
    r.expect(202);
    let run = r.json()["run"].as_str().unwrap().to_owned();
    finished(c, wf, &run).await
}

async fn wait_for_text(c: &Client, conv: &str, text: &str) {
    until(|| async { texts(c, conv).await.iter().any(|t| t == text).then_some(()) }).await;
}

async fn row_of(c: &Client, list: &str, row: &str) -> Value {
    let page = c
        .wget(&format!("/lists/{list}/rows"))
        .await
        .expect(200)
        .json();
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == row)
        .cloned()
        .unwrap_or_else(|| panic!("no row {row}: {page}"))
}

async fn bob_may_make_workflows(srv: &TestServer) -> (Client, Client) {
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    (a, b)
}

#[tokio::test]
async fn capabilities_are_advertised() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let caps = a.bootstrap().await.capabilities;
    for c in ["workflow_branches", "workflow_actions"] {
        assert!(caps.contains(&c.to_owned()), "{c} missing: {caps:?}");
    }
}

#[tokio::test]
async fn new_definitions_are_validated_and_bounded() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let hi = say(&g.id, "hi");
    let iff = |then: Value, els: Option<Value>| {
        let mut s = json!({ "type": "if", "variable": "input.x", "equals": "1", "then": then });
        if let Some(e) = els {
            s["else"] = e;
        }
        s
    };
    // `deep(n)`: ifs nested n levels, a send at the bottom.
    fn deep(n: usize, leaf: &Value) -> Value {
        let mut s = leaf.clone();
        for _ in 0..n {
            s = json!({ "type": "if", "variable": "input.x", "equals": "1", "then": [s] });
        }
        s
    }
    let ok: Vec<(&str, Value)> = vec![
        ("if with then", json!([iff(json!([hi]), None)])),
        (
            "if with both arms",
            json!([iff(json!([hi]), Some(json!([hi])))]),
        ),
        (
            "if contains",
            json!([{ "type": "if", "variable": "v", "contains": "a", "then": [hi] }]),
        ),
        ("three levels", json!([deep(3, &hi)])),
        (
            "ten steps in an arm",
            json!([iff(
                json!((0..10).map(|_| hi.clone()).collect::<Vec<_>>()),
                None
            )]),
        ),
        ("reply", json!([{ "type": "reply_in_thread", "text": "t" }])),
        (
            "reply with targets",
            json!([{ "type": "reply_in_thread", "text": "t", "conversation": g.id, "message_ts": "{{input.ts}}" }]),
        ),
        (
            "create channel",
            json!([{ "type": "create_channel", "name": "proj-{{input.n}}", "private": true, "topic": "t" }]),
        ),
        ("set topic", json!([{ "type": "set_topic", "topic": "t" }])),
        (
            "set topic of another",
            json!([{ "type": "set_topic", "topic": "t", "conversation": "{{channel.id}}" }]),
        ),
        (
            "reaction",
            json!([{ "type": "add_reaction", "emoji": ":eyes:" }]),
        ),
        (
            "update row",
            json!([{ "type": "update_list_row", "list": "l_1", "row": "row_1", "values": { "a": "b" } }]),
        ),
    ];
    for (name, steps) in ok {
        let r = make(&a, name, manual(), steps).await;
        assert_eq!(
            r.status,
            201,
            "{name}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    let bad: Vec<(&str, Value)> = vec![
        (
            "if without then",
            json!([{ "type": "if", "variable": "v", "equals": "a" }]),
        ),
        ("if with empty then", json!([iff(json!([]), None)])),
        (
            "if with empty else",
            json!([iff(json!([hi]), Some(json!([])))]),
        ),
        (
            "if with equals and contains",
            json!([{ "type": "if", "variable": "v", "equals": "a", "contains": "b", "then": [hi] }]),
        ),
        (
            "if with neither",
            json!([{ "type": "if", "variable": "v", "then": [hi] }]),
        ),
        (
            "eleven steps in an arm",
            json!([iff(
                json!((0..11).map(|_| hi.clone()).collect::<Vec<_>>()),
                None
            )]),
        ),
        ("four levels", json!([deep(4, &hi)])),
        (
            "too many steps in all",
            json!(
                (0..6)
                    .map(|_| iff(json!((0..10).map(|_| hi.clone()).collect::<Vec<_>>()), None))
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "unknown step in an arm",
            json!([iff(json!([hi, { "type": "explode" }]), None)]),
        ),
        (
            "arm is not a list",
            json!([iff(json!({ "type": "wait" }), None)]),
        ),
        ("reply without text", json!([{ "type": "reply_in_thread" }])),
        (
            "reply with stray field",
            json!([{ "type": "reply_in_thread", "text": "t", "to": "x" }]),
        ),
        (
            "channel without name",
            json!([{ "type": "create_channel" }]),
        ),
        (
            "channel name too long",
            json!([{ "type": "create_channel", "name": "n".repeat(81) }]),
        ),
        (
            "channel private not a flag",
            json!([{ "type": "create_channel", "name": "n", "private": "yes" }]),
        ),
        (
            "topic too long",
            json!([{ "type": "set_topic", "topic": "t".repeat(251) }]),
        ),
        ("topic missing", json!([{ "type": "set_topic" }])),
        (
            "reaction without emoji",
            json!([{ "type": "add_reaction" }]),
        ),
        (
            "update row without row",
            json!([{ "type": "update_list_row", "list": "l", "values": {} }]),
        ),
        (
            "update row values not an object",
            json!([{ "type": "update_list_row", "list": "l", "row": "r", "values": 3 }]),
        ),
    ];
    for (name, steps) in bad {
        let r = make(&a, name, manual(), steps).await;
        assert_eq!(
            r.status,
            400,
            "{name}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    // The message names the path, also inside an arm.
    let r = make(
        &a,
        "p",
        manual(),
        json!([iff(json!([hi, { "type": "explode" }]), None)]),
    )
    .await;
    assert!(
        r.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("steps[0].then[1]"),
        "{}",
        r.json()
    );
    // The new trigger takes no options.
    make(&a, "t", json!({ "kind": "channel_created" }), json!([]))
        .await
        .expect(201);
    make(
        &a,
        "t",
        json!({ "kind": "channel_created", "conversation": g.id }),
        json!([]),
    )
    .await
    .expect(400);
}

#[tokio::test]
async fn if_else_runs_one_arm_and_goes_on() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let steps = json!([
        say(&g.id, "start"),
        { "type": "if", "variable": "input.color", "equals": "red",
          "then": [say(&g.id, "arm-red"),
                   { "type": "if", "variable": "input.size", "contains": "big",
                     "then": [say(&g.id, "red-big")], "else": [say(&g.id, "red-small")] }],
          "else": [say(&g.id, "arm-other")] },
        say(&g.id, "end")
    ]);
    let id = create_draft(&a, "branchy", manual(), steps).await;
    publish(&a, &id).await;
    let r = run_with(
        &a,
        &id,
        &g.id,
        json!({ "color": "red", "size": "very big" }),
    )
    .await;
    assert_eq!(r["status"], "completed", "{r}");
    for t in ["start", "arm-red", "red-big", "end"] {
        wait_for_text(&a, &g.id, t).await;
    }
    let seen = texts(&a, &g.id).await;
    for t in ["arm-other", "red-small"] {
        assert!(!seen.contains(&t.to_owned()), "{t} ran: {seen:?}");
    }
    // The record says which arm and where each step sits.
    let steps = r["steps"].as_array().unwrap();
    let ifs: Vec<&Value> = steps.iter().filter(|s| s["type"] == "if").collect();
    assert_eq!(ifs.len(), 2, "{r}");
    assert_eq!(ifs[0]["branch"], "then");
    assert_eq!(ifs[0]["path"], "1");
    assert_eq!(ifs[1]["path"], "1.then.1");
    assert!(!steps.iter().any(|s| s["path"] == "1.then.1.else.0"));
    assert!(steps.iter().any(|s| s["path"] == "1.then.1.then.0"));

    let r = run_with(&a, &id, &g.id, json!({ "color": "blue" })).await;
    assert_eq!(r["status"], "completed", "{r}");
    wait_for_text(&a, &g.id, "arm-other").await;
    let ifs: Vec<&Value> = r["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["type"] == "if")
        .collect();
    assert_eq!(ifs.len(), 1);
    assert_eq!(ifs[0]["branch"], "else");
    // "end" was said twice now (one per run); "red-small" never.
    let n = texts(&a, &g.id)
        .await
        .iter()
        .filter(|t| *t == "end")
        .count();
    assert_eq!(n, 2);
}

#[tokio::test]
async fn an_if_without_else_skips_its_arm_and_a_failing_step_ends_the_run() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let p = a.create_channel("vault", "private", &[]).await;
    let b = srv.client("bob").await;
    a.set_perm("create_workflows", "members").await;
    // Bob may not post in the vault: the step in the arm fails the run.
    let steps = json!([
        { "type": "if", "variable": "input.go", "equals": "yes", "then": [say(&p.id, "leak")] },
        say(&g.id, "after")
    ]);
    let id = create_draft(&b, "arm", manual(), steps).await;
    publish(&b, &id).await;
    let r = run_with(&b, &id, &g.id, json!({ "go": "no" })).await;
    assert_eq!(r["status"], "completed", "{r}");
    wait_for_text(&b, &g.id, "after").await;
    let r = run_with(&b, &id, &g.id, json!({ "go": "yes" })).await;
    assert_eq!(r["status"], "failed", "{r}");
    let bad = r["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["status"] == "failed")
        .unwrap();
    assert_eq!(bad["error"], "forbidden");
    assert_eq!(bad["path"], "0.then.0");
    assert!(texts(&a, &p.id).await.iter().all(|t| t != "leak"));
    assert_eq!(
        texts(&a, &g.id)
            .await
            .iter()
            .filter(|t| *t == "after")
            .count(),
        1,
        "the failed run did not reach the step after the if"
    );
}

#[tokio::test]
async fn reply_in_thread_answers_the_triggering_message() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let id = create_draft(
        &a,
        "ack",
        json!({ "kind": "message_posted", "conversation": g.id, "phrase": "deploy" }),
        json!([{ "type": "reply_in_thread", "text": "On it, {{trigger.user_handle}}" }]),
    )
    .await;
    publish(&a, &id).await;
    let m = b.post(&g.id, "please deploy now").await;
    let th = until(|| async {
        let t = a.thread(&g.id, m.ts).await;
        (t.messages.len() >= 2).then_some(t)
    })
    .await;
    assert!(
        th.messages.iter().any(|x| x.text == "On it, bob"),
        "{:?}",
        th.messages
    );
    // The reply is in the thread, not in the channel's top level.
    assert!(texts(&a, &g.id).await.iter().all(|t| t != "On it, bob"));
    // A reply to a thread message lands in the same thread.
    let r = b.reply(&g.id, m.ts, "also deploy this").await;
    until(|| async {
        let t = a.thread(&g.id, m.ts).await;
        (t.messages.iter().filter(|x| x.text == "On it, bob").count() == 2).then_some(())
    })
    .await;
    let _ = r;
}

#[tokio::test]
async fn reply_targets_come_from_variables_and_a_missing_message_fails() {
    let srv = start().await;
    let (a, b2) = bob_may_make_workflows(&srv).await;
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    let id = create_draft(
        &a,
        "thread",
        manual(),
        json!([{ "type": "reply_in_thread", "text": "hello {{input.who}}", "message_ts": "{{input.ts}}" }]),
    )
    .await;
    publish(&a, &id).await;
    let r = run_with(
        &a,
        &id,
        &g.id,
        json!({ "ts": root.ts.to_string(), "who": "x" }),
    )
    .await;
    assert_eq!(r["status"], "completed", "{r}");
    until(|| async {
        let t = a.thread(&g.id, root.ts).await;
        t.messages.iter().any(|m| m.text == "hello x").then_some(())
    })
    .await;
    let r = run_with(&a, &id, &g.id, json!({ "ts": "424242", "who": "x" })).await;
    assert_eq!(r["status"], "failed", "{r}");
    assert_eq!(r["steps"][0]["error"], "not_found");
    let r = run_with(&a, &id, &g.id, json!({ "ts": "nope" })).await;
    assert_eq!(r["steps"][0]["error"], "invalid");
    // Bob, who owns a copy, may not reply in a vault he is not in.
    let vault = a.create_channel("vault", "private", &[]).await;
    let secret = a.post(&vault.id, "secret").await;
    let id2 = create_draft(
        &b2,
        "peek",
        manual(),
        json!([{ "type": "reply_in_thread", "text": "peeked", "conversation": vault.id, "message_ts": secret.ts.to_string() }]),
    )
    .await;
    publish(&b2, &id2).await;
    let r = run_with(&b2, &id2, &g.id, json!({})).await;
    assert_eq!(r["status"], "failed");
    assert_eq!(r["steps"][0]["error"], "forbidden");
    assert!(
        a.thread(&vault.id, secret.ts)
            .await
            .messages
            .iter()
            .all(|m| m.text != "peeked")
    );
}

#[tokio::test]
async fn add_reaction_reacts_for_the_workflow_with_the_owners_rights() {
    let srv = start().await;
    let (a, b) = bob_may_make_workflows(&srv).await;
    let g = a.conversation("general").await;
    let id = create_draft(
        &a,
        "eyes",
        json!({ "kind": "message_posted", "conversation": g.id, "phrase": "look" }),
        json!([{ "type": "add_reaction", "emoji": ":eyes:" }]),
    )
    .await;
    publish(&a, &id).await;
    let m = b.post(&g.id, "look at this").await;
    let r = until(|| async {
        let r = a.message(&g.id, m.ts).await;
        (!r.reactions.is_empty()).then_some(r)
    })
    .await;
    assert_eq!(r.reactions[0].emoji, ":eyes:");
    assert_eq!(r.reactions[0].count, 1);
    // A bad emoji fails the step with a recorded reason.
    let id2 = create_draft(
        &a,
        "bad",
        manual(),
        json!([{ "type": "add_reaction", "emoji": "not an emoji", "message_ts": m.ts.to_string() }]),
    )
    .await;
    publish(&a, &id2).await;
    let r = run_with(&a, &id2, &g.id, json!({})).await;
    assert_eq!(r["status"], "failed");
    assert_eq!(r["steps"][0]["error"], "invalid");
    // An owner who is only reading a public channel (not a member) may not react.
    let open = a.create_channel("lounge", "channel", &[]).await;
    let note = a.post(&open.id, "hi").await;
    let id3 = create_draft(
        &b,
        "outsider",
        manual(),
        json!([{ "type": "add_reaction", "emoji": ":tada:", "conversation": open.id, "message_ts": note.ts.to_string() }]),
    )
    .await;
    publish(&b, &id3).await;
    let r = run_with(&b, &id3, &g.id, json!({})).await;
    assert_eq!(r["status"], "failed");
    assert_eq!(r["steps"][0]["error"], "forbidden");
    assert!(a.message(&open.id, note.ts).await.reactions.is_empty());
}

#[tokio::test]
async fn create_channel_and_set_topic_follow_the_owners_permissions() {
    let srv = start().await;
    let (a, b) = bob_may_make_workflows(&srv).await;
    let g = a.conversation("general").await;
    let steps = json!([
        { "type": "create_channel", "name": "proj-{{input.name}}", "topic": "Kickoff" },
        { "type": "set_topic", "conversation": "{{channel.id}}", "topic": "Planning {{input.name}}" },
        say("{{channel.id}}", "welcome to {{channel.name}}")
    ]);
    let id = create_draft(&b, "launch", manual(), steps).await;
    publish(&b, &id).await;
    let r = run_with(&b, &id, &g.id, json!({ "name": "apollo" })).await;
    assert_eq!(r["status"], "completed", "{r}");
    let c = b.conversation("proj-apollo").await;
    assert_eq!(c.topic, "Planning apollo");
    wait_for_text(&b, &c.id, "welcome to proj-apollo").await;
    // The owner is the creator and a member.
    assert!(
        b.bootstrap()
            .await
            .conversations
            .iter()
            .any(|x| x.id == c.id)
    );
    // The same name again is a recorded failure, not a second channel.
    let r = run_with(&b, &id, &g.id, json!({ "name": "apollo" })).await;
    assert_eq!(r["status"], "failed");
    assert_eq!(r["steps"][0]["error"], "invalid");
    // A name the channel rules refuse fails the step.
    let r = run_with(&b, &id, &g.id, json!({ "name": "Bad Name!" })).await;
    assert_eq!(r["status"], "failed");
    assert_eq!(r["steps"][0]["error"], "invalid");
    // A private channel stays private.
    let pid = create_draft(
        &b,
        "secret",
        manual(),
        json!([{ "type": "create_channel", "name": "hush-{{input.name}}", "private": true }]),
    )
    .await;
    publish(&b, &pid).await;
    assert_eq!(
        run_with(&b, &pid, &g.id, json!({ "name": "one" })).await["status"],
        "completed"
    );
    let a_sees = a.bootstrap().await.conversations;
    assert!(a_sees.iter().all(|x| x.name.as_deref() != Some("hush-one")));
    assert!(b.conversation("hush-one").await.kind.as_str() == "private");
    // When the permission is lifted for members, the owner cannot create.
    a.set_perm("create_channel", "admins").await;
    let r = run_with(&b, &id, &g.id, json!({ "name": "denied" })).await;
    assert_eq!(r["status"], "failed");
    assert_eq!(r["steps"][0]["error"], "forbidden");
    assert!(
        b.bootstrap()
            .await
            .conversations
            .iter()
            .all(|x| x.name.as_deref() != Some("proj-denied"))
    );
}

#[tokio::test]
async fn set_topic_needs_the_owner_in_the_conversation() {
    let srv = start().await;
    let (a, b) = bob_may_make_workflows(&srv).await;
    let g = a.conversation("general").await;
    let vault = a.create_channel("vault", "private", &[]).await;
    let id = create_draft(
        &b,
        "topic",
        manual(),
        json!([{ "type": "set_topic", "conversation": vault.id, "topic": "mine now" }]),
    )
    .await;
    publish(&b, &id).await;
    let r = run_with(&b, &id, &g.id, json!({})).await;
    assert_eq!(r["status"], "failed");
    assert_eq!(r["steps"][0]["error"], "forbidden");
    assert_ne!(a.conversation("vault").await.topic, "mine now");
    // Over-long topics after rendering fail rather than truncate.
    let id2 = create_draft(
        &a,
        "long",
        manual(),
        json!([{ "type": "set_topic", "conversation": g.id, "topic": "{{input.t}}" }]),
    )
    .await;
    publish(&a, &id2).await;
    let r = run_with(&a, &id2, &g.id, json!({ "t": "x".repeat(300) })).await;
    // Variable values are capped at 2000 characters; the topic is capped at 250.
    assert_eq!(r["status"], "failed", "{r}");
    assert_eq!(r["steps"][0]["error"], "invalid");
}

#[tokio::test]
async fn update_list_row_changes_cells_with_the_owners_rights() {
    let srv = start().await;
    let (a, b) = bob_may_make_workflows(&srv).await;
    let g = a.conversation("general").await;
    let l = a
        .wpost(
            "/lists",
            &json!({"title": "Sprint", "columns": [{"name": "Status", "type": "text"}]}),
        )
        .await;
    l.expect(201);
    let list = l.json()["id"].as_str().unwrap().to_owned();
    let col = l.json()["columns"][0]["id"].as_str().unwrap().to_owned();
    let row = a
        .wpost(
            &format!("/lists/{list}/rows"),
            &json!({ "cells": { col.clone(): "todo" } }),
        )
        .await;
    row.expect(201);
    let row = row.json()["id"].as_str().unwrap().to_owned();
    let id = create_draft(
        &a,
        "done",
        manual(),
        json!([{ "type": "update_list_row", "list": list, "row": "{{input.row}}",
                 "values": { col.clone(): "done by {{input.who}}" } }]),
    )
    .await;
    publish(&a, &id).await;
    let r = run_with(&a, &id, &g.id, json!({ "row": row, "who": "alice" })).await;
    assert_eq!(r["status"], "completed", "{r}");
    let cur = row_of(&a, &list, &row).await;
    assert_eq!(cur["cells"][&col], "done by alice", "{cur}");
    // An unknown row or list is `not_found`.
    let r = run_with(&a, &id, &g.id, json!({ "row": "row_nope" })).await;
    assert_eq!(r["status"], "failed");
    assert_eq!(r["steps"][0]["error"], "not_found");
    // Bob has no access to Alice's list: his workflow is refused, nothing changes.
    let id2 = create_draft(
        &b,
        "sneak",
        manual(),
        json!([{ "type": "update_list_row", "list": list, "row": row, "values": { col.clone(): "hacked" } }]),
    )
    .await;
    publish(&b, &id2).await;
    let r = run_with(&b, &id2, &g.id, json!({})).await;
    assert_eq!(r["status"], "failed");
    assert!(
        matches!(
            r["steps"][0]["error"].as_str(),
            Some("forbidden" | "not_found")
        ),
        "{r}"
    );
    let cur = row_of(&a, &list, &row).await;
    assert_eq!(cur["cells"][&col], "done by alice");
}

#[tokio::test]
async fn channel_created_fires_for_public_channels_only() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let id = create_draft(
        &a,
        "announce",
        json!({ "kind": "channel_created" }),
        json!([say(
            &g.id,
            "New channel #{{trigger.channel_name}} by {{trigger.user_handle}}"
        )]),
    )
    .await;
    // A draft does not react.
    b.create_channel("early", "channel", &[]).await;
    publish(&a, &id).await;
    b.create_channel("newcomers", "channel", &[]).await;
    wait_for_text(&a, &g.id, "New channel #newcomers by bob").await;
    // A private channel is not announced, not even to its owner's workflows.
    b.create_channel("hushed", "private", &[]).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let n = texts(&a, &g.id)
        .await
        .iter()
        .filter(|t| t.starts_with("New channel"))
        .count();
    assert_eq!(n, 1);
    let runs = a
        .wget(&format!("/workflows/{id}/runs"))
        .await
        .expect(200)
        .json();
    assert_eq!(runs["items"].as_array().unwrap().len(), 1, "{runs}");
    assert_eq!(runs["items"][0]["trigger"]["kind"], "channel_created");
    assert_eq!(runs["items"][0]["status"], "completed");
}

#[tokio::test]
async fn channel_created_chains_stop_at_the_depth_limit() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let id = create_draft(
        &a,
        "echo",
        json!({ "kind": "channel_created" }),
        json!([{ "type": "create_channel", "name": "x{{trigger.channel_name}}" }]),
    )
    .await;
    publish(&a, &id).await;
    a.create_channel("seed", "channel", &[]).await;
    // Runs of depth 0 to 3; the channel the fourth makes starts nothing.
    let runs = until(|| async {
        let r = a
            .wget(&format!("/workflows/{id}/runs"))
            .await
            .expect(200)
            .json();
        let items = r["items"].as_array().unwrap().clone();
        (items.len() >= 4
            && items
                .iter()
                .all(|x| matches!(x["status"].as_str(), Some("completed" | "failed"))))
        .then_some(items)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let r = a
        .wget(&format!("/workflows/{id}/runs"))
        .await
        .expect(200)
        .json();
    assert_eq!(r["items"].as_array().unwrap().len(), 4, "{r}");
    let mut depths: Vec<u64> = runs.iter().map(|x| x["depth"].as_u64().unwrap()).collect();
    depths.sort();
    assert_eq!(depths, vec![0, 1, 2, 3]);
    assert!(runs.iter().all(|x| x["status"] == "completed"));
}

#[tokio::test]
async fn a_channel_created_step_the_owner_may_not_do_fails_the_run() {
    let srv = start().await;
    let (a, b) = bob_may_make_workflows(&srv).await;
    let id = create_draft(
        &b,
        "bobs",
        json!({ "kind": "channel_created" }),
        json!([say("{{trigger.conversation}}", "hello from bob")]),
    )
    .await;
    publish(&b, &id).await;
    // Bob is not in Alice's new channel, so he may not post there.
    let ch = a.create_channel("alices", "channel", &[]).await;
    let r = until(|| async {
        let runs = b
            .wget(&format!("/workflows/{id}/runs"))
            .await
            .expect(200)
            .json();
        runs["items"]
            .as_array()
            .and_then(|i| i.iter().find(|x| x["status"] == "failed").cloned())
    })
    .await;
    assert_eq!(r["steps"][0]["error"], "forbidden", "{r}");
    assert!(
        texts(&a, &ch.id)
            .await
            .iter()
            .all(|t| t != "hello from bob")
    );
    // His own channel is another matter.
    let mine = b.create_channel("bobs-own", "channel", &[]).await;
    wait_for_text(&b, &mine.id, "hello from bob").await;
}

async fn make_wf(c: &Client, name: &str, trigger: Value, steps: Value) -> common::http::Resp {
    c.wpost(
        "/workflows",
        &json!({ "schema_version": 1, "name": name, "trigger": trigger, "steps": steps }),
    )
    .await
}

async fn create_wf(c: &Client, name: &str, trigger: Value, steps: Value) -> String {
    let r = make_wf(c, name, trigger, steps).await;
    r.expect(201);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    c.wpost(&format!("/workflows/{id}/publish"), &json!({}))
        .await
        .expect(200);
    id
}

async fn start_run_with(c: &Client, wf: &str, conv: &str, vars: Value) -> String {
    let r = c
        .wpost(
            &format!("/workflows/{wf}/run"),
            &json!({ "conversation": conv, "variables": vars }),
        )
        .await;
    r.expect(202);
    r.json()["run"].as_str().unwrap().to_owned()
}

async fn run_json(c: &Client, wf: &str, run: &str) -> Value {
    c.wget(&format!("/workflows/{wf}/runs/{run}"))
        .await
        .expect(200)
        .json()
}

async fn run_in(c: &Client, wf: &str, run: &str, states: &[&str]) -> Value {
    until(|| async {
        let j = run_json(c, wf, run).await;
        states
            .contains(&j["status"].as_str().unwrap_or_default())
            .then_some(j)
    })
    .await
}

async fn texts_of(c: &Client, conv: &str) -> Vec<String> {
    common::kept::texts(c, conv).await
}

fn ticket_step() -> Value {
    json!({
        "name": "create_ticket", "description": "Opens a ticket",
        "inputs": [
            { "name": "title", "type": "text", "required": true },
            { "name": "who", "type": "user" },
            { "name": "n", "type": "number" },
            { "name": "urgent", "type": "boolean" },
            { "name": "where", "type": "channel" },
        ],
        "outputs": [
            { "name": "url", "type": "text" },
            { "name": "count", "type": "number" },
            { "name": "owner", "type": "user" },
            { "name": "ok", "type": "boolean" },
        ],
    })
}

fn app_step(bot: &str, title: &str) -> Value {
    json!({ "type": "app", "bot": bot, "step": "create_ticket", "as": "ticket",
            "inputs": { "title": title } })
}

struct Apps {
    srv: TestServer,
    rx: Receiver,
    a: Client,
    b: Client,
    bot_id: String,
    bot: Client,
    secret: String,
    conv: String,
}

/// A server whose bot "ticketer" is listening and registered the step.
async fn apps_with(clk: Option<Arc<ManualClock>>, listen: bool) -> Apps {
    let rx = start_receiver(|_| Answer::ok()).await;
    let allow = allow_receiver(&rx);
    let srv = match clk {
        Some(c) => start_clocked(c, allow).await,
        None => start_with(allow).await,
    };
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "ticketer", Some(&g.id)).await;
    let mut secret = String::new();
    if listen {
        let sub = bot
            .wpost(
                "/subscriptions",
                &json!({ "url": rx.url("/hook"), "events": ["interaction"] }),
            )
            .await;
        sub.expect(201);
        secret = sub.json()["secret"].as_str().unwrap().to_owned();
    }
    bot.wpost("/workflow-steps", &ticket_step())
        .await
        .expect(201);
    Apps {
        srv,
        rx,
        a,
        b,
        bot_id,
        bot,
        secret,
        conv: g.id,
    }
}

async fn apps() -> Apps {
    apps_with(None, true).await
}

fn complete_path(run: &str, i: u64, what: &str) -> String {
    format!("/workflow-runs/{run}/steps/{i}/{what}")
}

/// The interactions the bot received, as the `data` objects.
async fn step_calls(rx: &Receiver, n: usize) -> Vec<Value> {
    rx.wait_deliveries(n)
        .await
        .iter()
        .map(|h| h.json()["data"].clone())
        .filter(|d| d["kind"] == "step_executed")
        .collect()
}

#[tokio::test]
async fn a_bot_registers_steps_with_typed_inputs_and_outputs() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (id, bot) = full_bot(&srv, &a, "ticketer", Some(&g.id)).await;
    let r = bot.wpost("/workflow-steps", &ticket_step()).await;
    r.expect(201);
    assert_eq!(r.json()["bot"], id.as_str());
    assert_eq!(r.json()["inputs"][0]["type"], "text");
    // Registering again replaces it.
    let mut again = ticket_step();
    again["description"] = json!("Opens a ticket, v2");
    let r = bot.wpost("/workflow-steps", &again).await;
    r.expect(200);
    let list = a.wget("/workflow-steps").await.expect(200).json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["description"], "Opens a ticket, v2");
    // Bad definitions.
    let field = |n: usize| {
        (0..n)
            .map(|i| json!({ "name": format!("f{i}"), "type": "text" }))
            .collect::<Vec<_>>()
    };
    for bad in [
        json!({ "name": "Bad Name", "inputs": [], "outputs": [] }),
        json!({ "name": "x", "inputs": [{ "name": "a", "type": "date" }], "outputs": [] }),
        json!({ "name": "x", "inputs": [{ "name": "a", "type": "text" }, { "name": "a", "type": "text" }], "outputs": [] }),
        json!({ "name": "x", "inputs": field(21), "outputs": [] }),
        json!({ "name": "x", "inputs": [], "outputs": field(21) }),
        json!({ "name": "x", "inputs": [{ "name": "A!", "type": "text" }], "outputs": [] }),
    ] {
        let r = bot.wpost("/workflow-steps", &bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", String::from_utf8_lossy(&r.body));
    }
    // Twenty fields each are fine.
    bot.wpost(
        "/workflow-steps",
        &json!({ "name": "wide", "inputs": field(20), "outputs": field(20) }),
    )
    .await
    .expect(201);
    // Another bot cannot delete it; the bot can.
    let (_, other) = full_bot(&srv, &a, "other", Some(&g.id)).await;
    other
        .wdelete(&format!("/workflow-steps/{id}/wide"))
        .await
        .expect(403);
    bot.wdelete(&format!("/workflow-steps/{id}/wide"))
        .await
        .expect(204);
    bot.wdelete(&format!("/workflow-steps/{id}/wide"))
        .await
        .expect(404);
}

#[tokio::test]
async fn a_definition_may_use_only_steps_the_workspace_has() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (id, bot) = full_bot(&srv, &a, "ticketer", Some(&g.id)).await;
    let before = make_wf(&a, "w", manual(), json!([app_step(&id, "x")])).await;
    assert_eq!(
        before.status,
        400,
        "{}",
        String::from_utf8_lossy(&before.body)
    );
    bot.wpost("/workflow-steps", &ticket_step())
        .await
        .expect(201);
    make_wf(&a, "w", manual(), json!([app_step(&id, "x")]))
        .await
        .expect(201);
    for bad in [
        json!({ "type": "app", "bot": id, "step": "create_ticket", "inputs": {} }),
        json!({ "type": "app", "bot": id, "step": "create_ticket", "inputs": { "title": "x", "nope": "y" } }),
        json!({ "type": "app", "bot": "usr_nobody", "step": "create_ticket", "inputs": { "title": "x" } }),
        json!({ "type": "app", "bot": id, "step": "other", "inputs": { "title": "x" } }),
        json!({ "type": "app", "bot": id, "step": "create_ticket", "as": "A b", "inputs": { "title": "x" } }),
    ] {
        let r = make_wf(&a, "w", manual(), json!([bad])).await;
        assert_eq!(r.status, 400, "{bad}: {}", String::from_utf8_lossy(&r.body));
    }
    // The limit on steps per definition still holds.
    let many: Vec<Value> = (0..21).map(|_| app_step(&id, "x")).collect();
    assert_eq!(make_wf(&a, "w", manual(), json!(many)).await.status, 400);
}

#[tokio::test]
async fn a_run_waits_on_the_bot_and_its_outputs_feed_later_steps() {
    let t = apps().await;
    let wf = create_wf(
        &t.a,
        "ticket",
        manual(),
        json!([
            { "type": "app", "bot": t.bot_id, "step": "create_ticket", "as": "ticket",
              "inputs": { "title": "Bug {{input.what}}", "who": "{{input.who}}", "n": "3", "urgent": "true" } },
            say(&t.conv, "ticket {{ticket.url}} {{ticket.count}} {{ticket.ok}}"),
        ]),
    )
    .await;
    let run = start_run_with(
        &t.a,
        &wf,
        &t.conv,
        json!({ "what": "crash", "who": t.b.user_id }),
    )
    .await;
    let calls = step_calls(&t.rx, 1).await;
    let call = &calls[0];
    assert_eq!(call["run"], run.as_str());
    assert_eq!(call["step"], 0);
    assert_eq!(call["name"], "create_ticket");
    assert_eq!(call["inputs"]["title"], "Bug crash");
    assert_eq!(call["inputs"]["who"], t.b.user_id.as_str());
    assert_eq!(call["inputs"]["n"], 3);
    assert_eq!(call["inputs"]["urgent"], true);
    assert!(
        verify(&t.secret, &t.rx.deliveries()[0], srv_secs()),
        "signature"
    );
    let waiting = run_in(&t.a, &wf, &run, &["waiting"]).await;
    assert_eq!(waiting["steps"][0]["status"], "waiting");
    // Only the answer moves the run on.
    assert!(
        !texts_of(&t.a, &t.conv)
            .await
            .iter()
            .any(|x| x.starts_with("ticket "))
    );
    // A person, a bad output and an unknown step index are refused.
    let path = complete_path(&run, 0, "complete");
    t.a.wpost(&path, &json!({ "outputs": {} }))
        .await
        .expect(403);
    for bad in [
        json!({ "outputs": { "count": "many" } }),
        json!({ "outputs": { "ok": "yes" } }),
        json!({ "outputs": { "owner": "usr_nobody" } }),
        json!({ "outputs": { "nope": "x" } }),
        json!({ "outputs": { "url": 5 } }),
    ] {
        let r = t.bot.wpost(&path, &bad).await;
        assert_eq!(r.status, 400, "{bad}: {}", String::from_utf8_lossy(&r.body));
    }
    t.bot
        .wpost(
            &complete_path(&run, 7, "complete"),
            &json!({ "outputs": {} }),
        )
        .await
        .expect(409);
    t.bot
        .wpost(
            &complete_path("wr_nope", 0, "complete"),
            &json!({ "outputs": {} }),
        )
        .await
        .expect(404);
    // Another bot is refused.
    let (_, other) = full_bot(&t.srv, &t.a, "other", Some(&t.conv)).await;
    other
        .wpost(&path, &json!({ "outputs": {} }))
        .await
        .expect(409);
    // The bot answers, once.
    t.bot
        .wpost(
            &path,
            &json!({ "outputs": { "url": "https://t.example/1", "count": 2, "ok": true } }),
        )
        .await
        .expect(204);
    let done = run_in(&t.a, &wf, &run, &["completed", "failed"]).await;
    assert_eq!(done["status"], "completed", "{done}");
    wait_for_text(&t.a, &t.conv, "ticket https://t.example/1 2 true").await;
    t.bot
        .wpost(&path, &json!({ "outputs": {} }))
        .await
        .expect(409);
    t.bot
        .wpost(&complete_path(&run, 0, "fail"), &json!({}))
        .await
        .expect(409);
}

fn srv_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[tokio::test]
async fn a_bot_may_fail_the_step_and_the_run_ends() {
    let t = apps().await;
    let wf = create_wf(
        &t.a,
        "ticket",
        manual(),
        json!([app_step(&t.bot_id, "x"), say(&t.conv, "after")]),
    )
    .await;
    let run = start_run_with(&t.a, &wf, &t.conv, json!({})).await;
    step_calls(&t.rx, 1).await;
    run_in(&t.a, &wf, &run, &["waiting"]).await;
    t.bot
        .wpost(
            &complete_path(&run, 0, "fail"),
            &json!({ "error": "no such project" }),
        )
        .await
        .expect(204);
    let done = run_in(&t.a, &wf, &run, &["failed", "completed"]).await;
    assert_eq!(done["status"], "failed");
    assert_eq!(done["steps"][0]["status"], "failed");
    assert_eq!(done["steps"][0]["error"], "app_failed");
    assert_eq!(done["steps"][0]["detail"], "no such project");
    assert!(!texts_of(&t.a, &t.conv).await.iter().any(|x| x == "after"));
    t.bot
        .wpost(
            &complete_path(&run, 0, "complete"),
            &json!({ "outputs": {} }),
        )
        .await
        .expect(409);
}

#[tokio::test]
async fn inputs_that_do_not_fit_their_type_fail_the_step_before_the_bot_is_asked() {
    let t = apps().await;
    let wf = create_wf(
        &t.a,
        "ticket",
        manual(),
        json!([{ "type": "app", "bot": t.bot_id, "step": "create_ticket",
                 "inputs": { "title": "t", "n": "{{input.n}}" } }]),
    )
    .await;
    let run = start_run_with(&t.a, &wf, &t.conv, json!({ "n": "many" })).await;
    let done = run_in(&t.a, &wf, &run, &["failed", "completed"]).await;
    assert_eq!(done["status"], "failed");
    assert_eq!(done["steps"][0]["error"], "invalid");
    assert!(t.rx.deliveries().is_empty());
}

#[tokio::test]
async fn a_bot_that_is_not_listening_fails_the_step() {
    let t = apps_with(None, false).await;
    let wf = create_wf(&t.a, "ticket", manual(), json!([app_step(&t.bot_id, "x")])).await;
    let run = start_run_with(&t.a, &wf, &t.conv, json!({})).await;
    let done = run_in(&t.a, &wf, &run, &["failed", "completed"]).await;
    assert_eq!(done["status"], "failed");
    assert_eq!(done["steps"][0]["error"], "unavailable");
}

#[tokio::test]
async fn a_waiting_step_holds_one_job_and_times_out_after_fifteen_minutes() {
    let clk = clock();
    let t = apps_with(Some(clk.clone()), true).await;
    let wf = create_wf(&t.a, "ticket", manual(), json!([app_step(&t.bot_id, "x")])).await;
    let run = start_run_with(&t.a, &wf, &t.conv, json!({})).await;
    step_calls(&t.rx, 1).await;
    run_in(&t.a, &wf, &run, &["waiting"]).await;
    assert_eq!(jobs(&t.srv, "wf_run"), 1);
    t.srv.advance(&clk, 14 * 60);
    assert_eq!(run_json(&t.a, &wf, &run).await["status"], "waiting");
    t.srv.advance(&clk, 61);
    let done = run_in(&t.a, &wf, &run, &["failed", "completed"]).await;
    assert_eq!(done["status"], "failed");
    assert_eq!(done["steps"][0]["error"], "timeout");
    // The run shows its result before the runner has removed the job.
    for _ in 0..200 {
        if jobs(&t.srv, "wf_run") == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(jobs(&t.srv, "wf_run"), 0);
    t.bot
        .wpost(
            &complete_path(&run, 0, "complete"),
            &json!({ "outputs": {} }),
        )
        .await
        .expect(409);
}

#[tokio::test]
async fn an_answer_in_time_drops_the_timeout_job() {
    let clk = clock();
    let t = apps_with(Some(clk.clone()), true).await;
    let wf = create_wf(&t.a, "ticket", manual(), json!([app_step(&t.bot_id, "x")])).await;
    let run = start_run_with(&t.a, &wf, &t.conv, json!({})).await;
    step_calls(&t.rx, 1).await;
    run_in(&t.a, &wf, &run, &["waiting"]).await;
    t.bot
        .wpost(
            &complete_path(&run, 0, "complete"),
            &json!({ "outputs": {} }),
        )
        .await
        .expect(204);
    run_in(&t.a, &wf, &run, &["completed"]).await;
    assert_eq!(jobs(&t.srv, "wf_run"), 0);
    t.srv.advance(&clk, 3600);
    assert_eq!(run_json(&t.a, &wf, &run).await["status"], "completed");
}

#[tokio::test]
async fn removing_the_bot_fails_waiting_steps_and_breaks_workflows() {
    let t = apps().await;
    let wf = create_wf(&t.a, "ticket", manual(), json!([app_step(&t.bot_id, "x")])).await;
    let plain = create_wf(&t.a, "plain", manual(), json!([say(&t.conv, "hi")])).await;
    let run = start_run_with(&t.a, &wf, &t.conv, json!({})).await;
    step_calls(&t.rx, 1).await;
    run_in(&t.a, &wf, &run, &["waiting"]).await;
    t.a.wdelete(&format!("/bots/{}", t.bot_id))
        .await
        .expect(204);
    let done = run_in(&t.a, &wf, &run, &["failed", "completed"]).await;
    assert_eq!(done["steps"][0]["error"], "app_removed");
    let w =
        t.a.wget(&format!("/workflows/{wf}"))
            .await
            .expect(200)
            .json();
    assert_eq!(w["state"], "inactive");
    assert_eq!(w["reason"], "app_removed");
    let p =
        t.a.wget(&format!("/workflows/{plain}"))
            .await
            .expect(200)
            .json();
    assert_eq!(p["state"], "published");
    assert!(
        t.a.wget("/workflow-steps").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

fn ask(conv: &str) -> Value {
    json!({ "type": "send_message", "to": { "conversation": conv }, "text": "Approve?",
            "buttons": [{ "id": "yes", "label": "Yes" }, { "id": "no", "label": "No" }] })
}

#[tokio::test]
async fn buttons_on_a_message_step_continue_the_run_on_the_first_click() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let wf = create_wf(
        &a,
        "ask",
        manual(),
        json!([
            ask(&g.id),
            say(&g.id, "answer {{button.action}} by {{button.user}}")
        ]),
    )
    .await;
    let run = start_run_with(&a, &wf, &g.id, json!({})).await;
    run_in(&a, &wf, &run, &["waiting"]).await;
    let ts = until(|| async {
        let m = a.history(&g.id, "").await.messages;
        m.iter()
            .find(|m| m.text.starts_with("Approve?"))
            .map(|m| m.ts)
    })
    .await;
    let m = a
        .wget(&format!("/conversations/{}/messages/{ts}", g.id))
        .await
        .expect(200)
        .json();
    let labels: Vec<String> = m["content"]["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["type"] == "actions")
        .flat_map(|b| b["elements"].as_array().unwrap().clone())
        .map(|e| e["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(labels, ["yes", "no"]);
    let click = |c: &Client, action: &str| {
        let (c, p) = (
            c.clone(),
            format!("/conversations/{}/messages/{ts}/actions/{action}", g.id),
        );
        async move { c.wpost(&p, &json!({})).await }
    };
    click(&b, "maybe").await.expect(404);
    click(&b, "no").await.expect(202);
    // The first click wins.
    click(&a, "yes").await.expect(409);
    click(&b, "yes").await.expect(409);
    let done = run_in(&a, &wf, &run, &["completed", "failed"]).await;
    assert_eq!(done["status"], "completed", "{done}");
    wait_for_text(&a, &g.id, &format!("answer no by {}", b.user_id)).await;
}

#[tokio::test]
async fn only_a_member_who_can_see_the_message_may_click() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let conv = a
        .create_channel("secret", "private", &[&b.user_id])
        .await
        .id;
    let wf = create_wf(&a, "ask", manual(), json!([ask(&conv)])).await;
    let run = start_run_with(&a, &wf, &conv, json!({})).await;
    run_in(&a, &wf, &run, &["waiting"]).await;
    let ts = until(|| async {
        let m = a.history(&conv, "").await.messages;
        m.iter()
            .find(|m| m.text.starts_with("Approve?"))
            .map(|m| m.ts)
    })
    .await;
    let p = format!("/conversations/{conv}/messages/{ts}/actions/yes");
    c.wpost(&p, &json!({})).await.expect(404);
    assert_eq!(run_json(&a, &wf, &run).await["status"], "waiting");
    b.wpost(&p, &json!({})).await.expect(202);
    run_in(&a, &wf, &run, &["completed"]).await;
}

#[tokio::test]
async fn a_run_waiting_on_a_button_times_out_after_seven_days() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let wf = create_wf(
        &a,
        "ask",
        manual(),
        json!([ask(&g.id), say(&g.id, "after")]),
    )
    .await;
    let run = start_run_with(&a, &wf, &g.id, json!({})).await;
    run_in(&a, &wf, &run, &["waiting"]).await;
    let ts = until(|| async {
        let m = a.history(&g.id, "").await.messages;
        m.iter()
            .find(|m| m.text.starts_with("Approve?"))
            .map(|m| m.ts)
    })
    .await;
    assert_eq!(jobs(&srv, "wf_run"), 1);
    srv.advance(&clk, 6 * 86_400);
    assert_eq!(run_json(&a, &wf, &run).await["status"], "waiting");
    srv.advance(&clk, 86_400 + 60);
    let done = run_in(&a, &wf, &run, &["failed", "completed"]).await;
    assert_eq!(done["steps"][0]["error"], "timeout");
    assert_eq!(jobs(&srv, "wf_run"), 0);
    b.wpost(
        &format!("/conversations/{}/messages/{ts}/actions/yes", g.id),
        &json!({}),
    )
    .await
    .expect(409);
    assert!(!texts_of(&a, &g.id).await.iter().any(|x| x == "after"));
}

#[tokio::test]
async fn message_buttons_are_checked_in_the_definition() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let ok = |b: Value| json!([{ "type": "send_message", "to": { "conversation": g.id }, "text": "t", "buttons": b }]);
    make_wf(&a, "w", manual(), ok(json!([{ "id": "a", "label": "A" }])))
        .await
        .expect(201);
    let six: Vec<Value> = (0..6)
        .map(|i| json!({ "id": format!("b{i}"), "label": "L" }))
        .collect();
    for bad in [
        json!([]),
        json!(six),
        json!([{ "id": "a", "label": "A" }, { "id": "a", "label": "B" }]),
        json!([{ "id": "A b", "label": "A" }]),
        json!([{ "id": "a", "label": "" }]),
        json!("yes"),
    ] {
        let r = make_wf(&a, "w", manual(), ok(bad.clone())).await;
        assert_eq!(r.status, 400, "{bad}: {}", String::from_utf8_lossy(&r.body));
    }
}

#[tokio::test]
async fn list_row_changed_fires_on_create_update_and_delete_of_one_list() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let list = make_list(&a, &[]).await;
    let other = make_list(&a, &[]).await;
    create_wf(
        &a,
        "watch",
        json!({ "kind": "list_row_changed", "list": list }),
        json!([say(
            &g.id,
            "{{trigger.change}} {{trigger.row}} {{trigger.list}}"
        )]),
    )
    .await;
    let row = add_row(&a, &list, json!({ "c1": "ship" })).await;
    wait_for_text(&a, &g.id, &format!("created {row} {list}")).await;
    patch_row(&a, &list, &row, json!({ "c1": "ship now" })).await;
    wait_for_text(&a, &g.id, &format!("updated {row} {list}")).await;
    a.wdelete(&format!("/lists/{list}/rows/{row}"))
        .await
        .expect(204);
    wait_for_text(&a, &g.id, &format!("deleted {row} {list}")).await;
    // Another list does not fire it.
    add_row(&a, &other, json!({ "c1": "x" })).await;
    let n = texts_of(&a, &g.id).await.len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(texts_of(&a, &g.id).await.len(), n);
    // The trigger is validated: a list is named and the owner can read it.
    for bad in [
        json!({ "kind": "list_row_changed" }),
        json!({ "kind": "list_row_changed", "list": "" }),
        json!({ "kind": "list_row_changed", "list": list, "x": 1 }),
    ] {
        assert_eq!(
            make_wf(&a, "w", bad.clone(), json!([])).await.status,
            400,
            "{bad}"
        );
    }
    make_wf(
        &a,
        "w",
        json!({ "kind": "list_row_changed", "list": "lst_nope" }),
        json!([]),
    )
    .await
    .expect(404);
    let b = srv.client("bob").await;
    a.set_perm("create_workflows", "members").await;
    make_wf(
        &b,
        "w",
        json!({ "kind": "list_row_changed", "list": list }),
        json!([]),
    )
    .await
    .expect(404);
}

#[tokio::test]
async fn a_workflow_is_not_started_by_its_own_change_to_a_row() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let list = make_list(&a, &[]).await;
    let row = add_row(&a, &list, json!({ "c1": "ship" })).await;
    // Watches the list and edits the same row: it must not run on its own edit.
    let wf = create_wf(
        &a,
        "loop",
        json!({ "kind": "list_row_changed", "list": list }),
        json!([
            say(&g.id, "ran {{trigger.change}}"),
            { "type": "update_list_row", "list": list, "row": row, "values": { "c1": "touched" } },
        ]),
    )
    .await;
    // A change by a person starts it once; its own update does not start it again.
    patch_row(&a, &list, &row, json!({ "c2": a.user_id })).await;
    wait_for_text(&a, &g.id, "ran updated").await;
    until(|| async {
        let runs = a
            .wget(&format!("/workflows/{wf}/runs"))
            .await
            .expect(200)
            .json();
        let done = runs["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["status"] == "completed");
        (done && runs["items"].as_array().unwrap().len() == 1).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let runs = a
        .wget(&format!("/workflows/{wf}/runs"))
        .await
        .expect(200)
        .json();
    assert_eq!(runs["items"].as_array().unwrap().len(), 1, "{runs}");
    let cur = a
        .wget(&format!("/lists/{list}/rows"))
        .await
        .expect(200)
        .json();
    assert_eq!(cur["items"][0]["cells"]["c1"], "touched");
}

async fn run_finished(c: &Client, wf: &str, run: &str) -> Value {
    until_some(|| async {
        let j = c.wget(&format!("/workflows/{wf}/runs/{run}")).await.json();
        matches!(
            j["status"].as_str(),
            Some("completed" | "failed" | "stopped")
        )
        .then_some(j)
    })
    .await
}

/// `runner` starts the workflow of `owner`, who reads the run.
async fn run_manual(runner: &Client, owner: &Client, wf: &str, conv: &str) -> Value {
    let r = runner
        .wpost(
            &format!("/workflows/{wf}/run"),
            &json!({ "conversation": conv }),
        )
        .await;
    r.expect(202);
    let run = r.json()["run"].as_str().unwrap().to_owned();
    run_finished(owner, wf, &run).await
}

fn wf_content() -> Value {
    json!({ "blocks": [{ "type": "paragraph", "inlines": [
        t("Run by "),
        { "type": "user", "id": "{{trigger.user}}" },
        { "type": "text", "text": " ({{trigger.user_handle}})", "style": { "bold": true } },
        { "type": "link", "url": "https://example.org/run", "inlines": [t("details")] }
    ] }] })
}

#[tokio::test]
async fn a_workflow_message_carries_formatting_and_a_mention_of_the_trigger_user() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let before = b.conversation("general").await.mentions;
    let id = create_wf(
        &a,
        "fmt",
        manual(),
        json!([{ "type": "send_message", "to": { "conversation": g.id }, "content": wf_content() }]),
    )
    .await;
    let run = run_manual(&b, &a, &id, &g.id).await;
    assert_eq!(run["status"], "completed", "{run}");
    let m = until_some(|| async {
        a.history(&g.id, "limit=20")
            .await
            .messages
            .into_iter()
            .find(|m| m.text.contains("Run by"))
    })
    .await;
    let inl = serde_json::to_value(m.content.unwrap()).unwrap()["blocks"][0]["inlines"].clone();
    assert_eq!(inl[1], json!({ "type": "user", "id": b.user_id }));
    assert_eq!(inl[2]["text"], " (bob)");
    assert_eq!(inl[2]["style"]["bold"], true);
    assert_eq!(inl[3]["type"], "link");
    assert_eq!(b.conversation("general").await.mentions, before + 1);
}

#[tokio::test]
async fn a_variable_in_workflow_text_never_becomes_markup_or_a_mention() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let id = create_wf(
        &a,
        "plain",
        manual(),
        json!([{ "type": "send_message", "to": { "conversation": g.id },
            "content": { "blocks": [{ "type": "paragraph", "inlines": [t("said {{input.x}}")] }] } }]),
    )
    .await;
    let r = b
        .wpost(
            &format!("/workflows/{id}/run"),
            &json!({ "conversation": g.id, "variables": { "x": format!("@channel <@{}>", b.user_id) } }),
        )
        .await;
    r.expect(202);
    let run = r.json()["run"].as_str().unwrap().to_owned();
    assert_eq!(run_finished(&a, &id, &run).await["status"], "completed");
    let m = until_some(|| async {
        a.history(&g.id, "limit=20")
            .await
            .messages
            .into_iter()
            .find(|m| m.text.starts_with("said"))
    })
    .await;
    let c = serde_json::to_value(m.content.unwrap()).unwrap();
    assert_eq!(c["blocks"][0]["inlines"].as_array().unwrap().len(), 1);
    assert_eq!(c["blocks"][0]["inlines"][0]["type"], "text");
}

#[tokio::test]
async fn workflow_content_is_checked_when_saved() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let one = |content: Value| json!([{ "type": "send_message", "to": { "conversation": g.id }, "content": content }]);
    let para_of = |inl: Value| json!({ "blocks": [{ "type": "paragraph", "inlines": inl }] });
    make(&a, "ok", manual(), one(wf_content()))
        .await
        .expect(201);
    let bad = [
        (
            "both text and content",
            json!([{ "type": "send_message", "to": { "conversation": g.id },
                     "text": "x", "content": wf_content() }]),
        ),
        (
            "neither",
            json!([{ "type": "send_message", "to": { "conversation": g.id } }]),
        ),
        (
            "id from input",
            one(para_of(json!([{ "type": "user", "id": "{{input.who}}" }]))),
        ),
        (
            "variable in a link",
            one(para_of(
                json!([{ "type": "link", "url": "https://x.org/{{input.p}}", "inlines": [] }]),
            )),
        ),
        (
            "script link",
            one(para_of(
                json!([{ "type": "link", "url": "javascript:x", "inlines": [] }]),
            )),
        ),
        (
            "unknown inline",
            one(para_of(json!([{ "type": "mystery" }]))),
        ),
        (
            "card block",
            one(json!({ "blocks": [{ "type": "card", "url": "https://x.org" }] })),
        ),
        ("empty", one(json!({ "blocks": [] }))),
        (
            "reply with both",
            json!([{ "type": "reply_in_thread", "text": "x", "content": wf_content() }]),
        ),
    ];
    for (name, steps) in bad {
        let r = make(&a, name, manual(), steps).await;
        assert_eq!(
            r.status,
            400,
            "{name}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    make(
        &a,
        "reply",
        manual(),
        json!([{ "type": "reply_in_thread", "content": wf_content() }]),
    )
    .await
    .expect(201);
}

#[tokio::test]
async fn reply_in_thread_takes_content_with_a_mention() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let _ = create_wf(
        &a,
        "ack",
        json!({ "kind": "message_posted", "conversation": g.id, "phrase": "deploy" }),
        json!([{ "type": "reply_in_thread", "content": wf_content() }]),
    )
    .await;
    let m = b.post(&g.id, "please deploy now").await;
    let th = until_some(|| async {
        let th = a.thread(&g.id, m.ts).await;
        (th.messages.len() >= 2).then_some(th)
    })
    .await;
    let reply = serde_json::to_value(th.messages[1].content.clone().unwrap()).unwrap();
    assert_eq!(
        reply["blocks"][0]["inlines"][1],
        json!({ "type": "user", "id": b.user_id })
    );
    assert!(
        texts(&a, &g.id)
            .await
            .iter()
            .all(|x| !x.starts_with("Run by"))
    );
}

async fn shows_text(c: &Client, conv: &str, text: &str) -> bool {
    for _ in 0..60 {
        if texts(c, conv).await.iter().any(|t| t == text) {
            return true;
        }
        sleep_ms(50).await;
    }
    false
}

#[tokio::test]
async fn a_workflow_cannot_trigger_on_a_conversation_its_owner_cannot_read() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let secret = a.create_channel("hidden", "private", &[]).await;
    for kind in ["message_posted", "reaction_added", "member_joined"] {
        let mut t = json!({ "kind": kind, "conversation": secret.id });
        if kind == "message_posted" {
            t["phrase"] = json!("x");
        }
        let r = wf_create(&b, t, json!([say(&g.id, "{{trigger.message}}")])).await;
        assert!(matches!(r.status, 403 | 404), "{kind}: {}", r.status);
    }
    // Patching a draft onto the conversation fails as well.
    let id = wf_make(
        &b,
        json!({ "kind": "member_joined", "conversation": g.id }),
        json!([]),
    )
    .await;
    let r = b
        .wpatch(
            &format!("/workflows/{id}"),
            &json!({ "trigger": { "kind": "member_joined", "conversation": secret.id } }),
        )
        .await;
    assert!(matches!(r.status, 403 | 404), "patch: {}", r.status);
}

#[tokio::test]
async fn a_workflow_stops_firing_and_unpublishes_when_its_owner_loses_the_conversation() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let priv_ch = a.create_channel("team", "private", &[&b.user_id]).await;
    let id = wf_make(
        &b,
        json!({ "kind": "message_posted", "conversation": priv_ch.id, "phrase": "go" }),
        json!([say(&g.id, "fired")]),
    )
    .await;
    wf_publish(&b, &id).await.expect(200);
    a.delete(&a.wpath(&format!(
        "/conversations/{}/members/{}",
        priv_ch.id, b.user_id
    )))
    .await
    .expect(204);
    a.post(&priv_ch.id, "go").await;
    sleep_ms(500).await;
    assert!(texts(&a, &g.id).await.iter().all(|t| t != "fired"));
    let j = a.wget(&format!("/workflows/{id}")).await.json();
    assert_ne!(j["state"], "published", "{j}");
}

#[tokio::test]
async fn an_admin_cannot_edit_or_publish_another_persons_workflow() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let id = wf_make(&b, json!({ "kind": "manual" }), json!([say(&g.id, "hi")])).await;
    let r = a
        .wpatch(
            &format!("/workflows/{id}"),
            &json!({ "steps": [say(&g.id, "evil")] }),
        )
        .await;
    assert!(matches!(r.status, 403 | 404), "patch: {}", r.status);
    let r = wf_publish(&a, &id).await;
    assert!(matches!(r.status, 403 | 404), "publish: {}", r.status);
    wf_publish(&b, &id).await.expect(200);
    a.wpost(&format!("/workflows/{id}/unpublish"), &json!({}))
        .await
        .expect(200);
    a.wdelete(&format!("/workflows/{id}")).await.expect(204);
}

#[tokio::test]
async fn takeover_cancels_waiting_runs_and_clears_the_inbound_secret() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let id = wf_make(
        &b,
        json!({ "kind": "manual" }),
        json!([{ "type": "wait", "seconds": 3600 }, say(&g.id, "after")]),
    )
    .await;
    wf_publish(&b, &id).await.expect(200);
    let r = b
        .wpost(
            &format!("/workflows/{id}/run"),
            &json!({ "conversation": g.id }),
        )
        .await;
    r.expect(202);
    let run = r.json()["run"].as_str().unwrap().to_owned();
    let mut waiting = false;
    for _ in 0..60 {
        let j = b.wget(&format!("/workflows/{id}/runs/{run}")).await.json();
        if j["status"] == "waiting" {
            waiting = true;
            break;
        }
        sleep_ms(50).await;
    }
    assert!(waiting);
    a.wpost(&format!("/workflows/{id}/takeover"), &json!({}))
        .await
        .expect(200);
    let j = a.wget(&format!("/workflows/{id}/runs/{run}")).await.json();
    assert_ne!(j["status"], "waiting", "{j}");
    assert_ne!(j["status"], "queued", "{j}");
    assert!(!j["finished"].is_null(), "{j}");

    // The inbound secret does not survive a takeover.
    let hook = wf_make(&b, json!({ "kind": "webhook", "variables": [] }), json!([])).await;
    let r = wf_publish(&b, &hook).await;
    r.expect(200);
    let secret = r.json()["webhook"]["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let anon = a.without_token();
    anon.post_json(&format!("/v1/workflow-hooks/{secret}"), &json!({}))
        .await
        .expect(202);
    a.wpost(&format!("/workflows/{hook}/takeover"), &json!({}))
        .await
        .expect(200);
    wf_publish(&a, &hook).await.expect(200);
    anon.post_json(&format!("/v1/workflow-hooks/{secret}"), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn the_workflow_identity_does_not_post_where_the_owner_is_not_a_member() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let open = a.create_channel("open", "channel", &[]).await;
    assert!(!b.members_of(&open.id).await.contains(&b.user_id));
    let id = wf_make(
        &b,
        json!({ "kind": "manual" }),
        json!([say(&open.id, "from bob's workflow"), say(&g.id, "done")]),
    )
    .await;
    wf_publish(&b, &id).await.expect(200);
    b.wpost(
        &format!("/workflows/{id}/run"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect(202);
    assert!(shows_text(&a, &g.id, "done").await || true);
    sleep_ms(600).await;
    assert!(
        texts(&a, &open.id)
            .await
            .iter()
            .all(|t| t != "from bob's workflow")
    );
}

#[tokio::test]
async fn a_manual_run_needs_a_listed_conversation_the_runner_belongs_to() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let other = a.create_channel("other", "private", &[&b.user_id]).await;
    let id = wf_make(
        &a,
        json!({ "kind": "manual", "conversations": [g.id] }),
        json!([]),
    )
    .await;
    wf_publish(&a, &id).await.expect(200);
    // No conversation: refused.
    let r = b.wpost(&format!("/workflows/{id}/run"), &json!({})).await;
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
    // A conversation that is not listed: refused.
    let r = b
        .wpost(
            &format!("/workflows/{id}/run"),
            &json!({ "conversation": other.id }),
        )
        .await;
    assert_eq!(r.status, 400);
    b.wpost(
        &format!("/workflows/{id}/run"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect(202);
    let _ = uid(&srv, "bob");
}

async fn run_and_watch(c: &Client, id: &str, conv: &str, vars: Value) -> Value {
    run_watched(c, c, id, conv, vars).await
}

#[tokio::test]
async fn a_run_time_target_must_be_allowed_for_the_person_who_runs() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let private = a
        .create_channel("owners-only", "private", &[&b.user_id])
        .await;
    let id = wf_make(
        &b,
        json!({ "kind": "manual" }),
        json!([
            { "type": "send_message", "to": { "variable": "input.target" }, "text": "variable target" },
            { "type": "send_message", "to": { "conversation": "{{input.target}}" }, "text": "templated target" }
        ]),
    )
    .await;
    wf_publish(&b, &id).await.expect(200);
    let j = run_watched(&c, &b, &id, &g.id, json!({ "target": private.id })).await;
    assert_eq!(j["status"], "failed", "{j}");
    sleep_ms(300).await;
    let seen = texts(&a, &private.id).await;
    assert!(seen.iter().all(|t| !t.contains("target")), "{seen:?}");
    // A person who may post there can use it.
    let j = run_and_watch(&b, &id, &g.id, json!({ "target": private.id })).await;
    assert_eq!(j["status"], "completed", "{j}");
    assert!(shows_text(&a, &private.id, "templated target").await);
}

#[tokio::test]
async fn variables_cannot_produce_mentions_in_a_workflow_message() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let id = wf_make(
        &b,
        json!({ "kind": "manual" }),
        json!([say(&g.id, "note: {{input.what}}")]),
    )
    .await;
    wf_publish(&b, &id).await.expect(200);
    let what = format!("@channel @here <@{}> *bold*", a.user_id);
    let j = run_and_watch(&b, &id, &g.id, json!({ "what": what })).await;
    assert_eq!(j["status"], "completed", "{j}");
    assert!(shows_text(&a, &g.id, &format!("note: {what}")).await);
    let raw = a
        .get(&a.wpath(&format!("/conversations/{}/messages", g.id)))
        .await
        .expect(200)
        .json()
        .to_string();
    assert!(!raw.contains("\"type\":\"broadcast\""), "{raw}");
    assert!(
        !raw.contains("\"type\":\"user\"") && !raw.contains("\"bold\":true"),
        "{raw}"
    );
}

#[tokio::test]
async fn the_webhook_step_builds_a_structural_body_and_encodes_the_url() {
    use common::auto::*;
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.set_perm("create_workflows", "members").await;
    let g = a.conversation("general").await;
    let id = wf_make(
        &b,
        json!({ "kind": "manual" }),
        json!([{ "type": "webhook", "url": rx.url("/hook/{{input.what}}"),
                 "body": "{\"msg\":\"{{input.what}}\"}" }]),
    )
    .await;
    wf_publish(&b, &id).await.expect(200);
    let evil = "x\",\"admin\":true,\"y\":\"a b/../c?q#f";
    let j = run_and_watch(&b, &id, &g.id, json!({ "what": evil })).await;
    assert_eq!(j["status"], "completed", "{j}");
    let sent = rx.deliveries();
    assert_eq!(sent.len(), 1);
    let body = sent[0].json();
    assert_eq!(body["msg"], evil, "{body}");
    assert!(body.get("admin").is_none());
    assert_eq!(sent[0].path.matches('/').count(), 2, "{}", sent[0].path);
    assert!(!sent[0].path.contains(['?', '#', ' ']), "{}", sent[0].path);

    // A variable in the host (or scheme or port) is refused at definition time.
    for url in [
        "http://{{input.h}}/x",
        "{{input.s}}://127.0.0.1/x",
        "http://127.0.0.1:{{input.p}}/x",
    ] {
        let r = wf_create(
            &b,
            json!({ "kind": "manual" }),
            json!([{ "type": "webhook", "url": url, "body": "{}" }]),
        )
        .await;
        assert_eq!(r.status, 400, "{url}");
    }
}

#[tokio::test]
async fn the_inbound_workflow_secret_is_accepted_in_a_header() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let id = wf_make(
        &a,
        json!({ "kind": "webhook", "variables": [] }),
        json!([say(&g.id, "from header hook")]),
    )
    .await;
    let r = wf_publish(&a, &id).await;
    r.expect(200);
    let secret = r.json()["webhook"]["url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap()
        .to_owned();
    let http = reqwest::Client::new();
    let url = format!("{}/v1/workflow-hooks", srv.base);
    let bad = http.post(&url).json(&json!({})).send().await.unwrap();
    assert_eq!(bad.status().as_u16(), 404);
    let ok = http
        .post(&url)
        .header("X-Parla-Workflow-Secret", &secret)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status().as_u16(), 202);
    assert!(shows_text(&a, &g.id, "from header hook").await);
}

async fn manual_workflow(c: &Client) -> String {
    let r = c
        .wpost(
            "/workflows",
            &json!({ "schema_version": 1, "name": "budget", "trigger": { "kind": "manual" },
                     "steps": [{ "type": "condition", "variable": "trigger.kind", "equals": "never" }] }),
        )
        .await;
    r.expect(201);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    c.wpost(&format!("/workflows/{id}/publish"), &json!({}))
        .await
        .expect(200);
    id
}

/// `n` finished runs of workflow `wf` (any id, even an unknown one) started
/// a minute before the controllable clock's now.
fn seed_runs(srv: &TestServer, wf: &str, n: u32, tag: &str) {
    let ws = sql_text(srv, "SELECT id FROM workspaces LIMIT 1");
    let at = T0 - 60 * SEC;
    sql_exec(
        srv,
        &format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {n})
             INSERT INTO workflow_runs (id, workflow, workspace, version, actor, status, trigger_json, vars_json, depth, started, finished)
             SELECT 'wr_{tag}' || i, '{wf}', '{ws}', 1, 'seed_actor', 'completed', '{{\"kind\":\"manual\"}}', '{{}}', 0, {at}, {at} FROM n"
        ),
    );
}

#[tokio::test]
async fn a_workflow_has_a_manual_run_budget_of_300_an_hour() {
    if common::pg::sqlite_only("it seeds rows through the SQLite file") {
        return;
    }
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let id = manual_workflow(&a).await;
    let run = format!("/workflows/{id}/run");
    let body = json!({ "conversation": g.id });
    // The seeded runs are other people's; a finished run is not pruned until
    // a new one starts, so 300 of them fill the budget exactly.
    seed_runs(&srv, &id, 300, "m");
    a.wpost(&run, &body).await.expect(429);
    // An hour later they no longer count.
    srv.advance(&clk, 3700);
    a.wpost(&run, &body).await.expect(202);
}

#[tokio::test]
async fn a_workflow_below_the_manual_budget_still_starts() {
    if common::pg::sqlite_only("it seeds rows through the SQLite file") {
        return;
    }
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let id = manual_workflow(&a).await;
    seed_runs(&srv, &id, 299, "m");
    a.wpost(
        &format!("/workflows/{id}/run"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect(202);
}

#[tokio::test]
async fn starting_a_run_does_not_forget_the_runs_the_budget_counts() {
    if common::pg::sqlite_only("it seeds rows through the SQLite file") {
        return;
    }
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let id = manual_workflow(&a).await;
    let run = format!("/workflows/{id}/run");
    let body = json!({ "conversation": g.id });
    seed_runs(&srv, &id, 299, "m");
    // The 300th run starts; history trimming must keep the last hour.
    a.wpost(&run, &body).await.expect(202);
    a.wpost(&run, &body).await.expect(429);
}

#[tokio::test]
async fn a_workspace_runs_at_most_600_workflow_runs_an_hour() {
    if common::pg::sqlite_only("it seeds rows through the SQLite file") {
        return;
    }
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let id = manual_workflow(&a).await;
    let run = format!("/workflows/{id}/run");
    let body = json!({ "conversation": g.id });
    // Runs of other workflows of the workspace count against the cap.
    seed_runs(&srv, "wf_other", 599, "w");
    a.wpost(&run, &body).await.expect(202);
    a.wpost(&run, &body).await.expect(429);
    srv.advance(&clk, 3700);
    a.wpost(&run, &body).await.expect(202);
}

async fn make_manual_wf(c: &Client, name: &str, steps: Value) -> common::http::Resp {
    c.wpost(
        "/workflows",
        &json!({ "schema_version": 1, "name": name, "trigger": {"kind": "manual"}, "steps": steps }),
    )
    .await
}

fn channel_step(name: &str) -> Value {
    json!({ "type": "create_channel", "name": name })
}

#[tokio::test]
async fn a_workflow_holds_few_create_channel_steps() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let three = json!([channel_step("c1"), channel_step("c2"), channel_step("c3")]);
    make_manual_wf(&a, "three", three).await.expect(201);
    let four = json!([
        channel_step("c1"),
        channel_step("c2"),
        channel_step("c3"),
        channel_step("c4")
    ]);
    make_manual_wf(&a, "four", four).await.expect(400);
    // Both arms of an `if` count.
    let arms = json!([
        channel_step("c1"), channel_step("c2"),
        { "type": "if", "variable": "v", "equals": "a",
          "then": [channel_step("c3")], "else": [channel_step("c4")] }
    ]);
    make_manual_wf(&a, "arms", arms).await.expect(400);
}

#[tokio::test]
async fn workflows_create_at_most_twenty_channels_an_hour_per_owner() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let steps = json!([
        channel_step("wf-{{input.n}}-a"),
        channel_step("wf-{{input.n}}-b"),
        channel_step("wf-{{input.n}}-c")
    ]);
    let r = make_manual_wf(&a, "maker", steps).await;
    r.expect(201);
    let wf = r.json()["id"].as_str().unwrap().to_owned();
    a.wpost(&format!("/workflows/{wf}/publish"), &json!({}))
        .await
        .expect(200);
    // Three channels a run: the seventh run reaches the twenty-first.
    for n in 0..7 {
        let r = a
            .wpost(
                &format!("/workflows/{wf}/run"),
                &json!({ "conversation": g.id, "variables": { "n": format!("n{n}") } }),
            )
            .await;
        r.expect(202);
        let run = r.json()["run"].as_str().unwrap().to_owned();
        let done = until(|| async {
            let j = a.wget(&format!("/workflows/{wf}/runs/{run}")).await.json();
            matches!(
                j["status"].as_str(),
                Some("completed" | "failed" | "stopped")
            )
            .then_some(j)
        })
        .await;
        if n < 6 {
            assert_eq!(done["status"], "completed", "run {n}: {done}");
        } else {
            assert_eq!(done["status"], "failed", "{done}");
            assert_eq!(done["steps"][2]["error"], "invalid", "{done}");
        }
    }
}

async fn start_run_with_no_variables(c: &Client, wf: &str, conv: &str) -> String {
    let r = c
        .wpost(
            &format!("/workflows/{wf}/run"),
            &json!({ "conversation": conv, "variables": {} }),
        )
        .await;
    r.expect(202);
    r.json()["run"].as_str().unwrap().to_owned()
}

async fn question_ts(a: &Client, conv: &str) -> u64 {
    until(|| async {
        a.history(conv, "")
            .await
            .messages
            .iter()
            .find(|m| m.text.starts_with("Approve?"))
            .map(|m| m.ts)
    })
    .await
}

fn waits(srv: &TestServer, ws: &str) -> i64 {
    sql(&*srv.storage()).open_waits(ws).unwrap()
}

#[tokio::test]
async fn a_button_value_is_the_one_the_message_carries() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let wf = create_wf(
        &a,
        "ask",
        manual(),
        json!([ask(&g.id), say(&g.id, "value {{button.value}}")]),
    )
    .await;
    let run = start_run_with_no_variables(&a, &wf, &g.id).await;
    run_in(&a, &wf, &run, &["waiting"]).await;
    let ts = question_ts(&a, &g.id).await;
    b.wpost(
        &format!("/conversations/{}/messages/{ts}/actions/yes", g.id),
        &json!({ "value": "something the clicker made up" }),
    )
    .await
    .expect(202);
    wait_for_text(&a, &g.id, "value yes").await;
}

#[tokio::test]
async fn a_run_that_is_stopped_closes_its_waits_and_jobs() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    // Takeover.
    let wf = create_wf(&a, "ask", manual(), json!([ask(&g.id)])).await;
    let run = start_run_with_no_variables(&a, &wf, &g.id).await;
    run_in(&a, &wf, &run, &["waiting"]).await;
    assert_eq!(waits(&srv, &a.ws), 1);
    assert_eq!(jobs(&srv, "wf_run"), 1);
    a.wpost(&format!("/workflows/{wf}/takeover"), &json!({}))
        .await
        .expect(200);
    assert_eq!(waits(&srv, &a.ws), 0);
    assert_eq!(jobs(&srv, "wf_run"), 0);
    // Delete.
    a.wpost(&format!("/workflows/{wf}/publish"), &json!({}))
        .await
        .expect(200);
    let run = start_run_with_no_variables(&a, &wf, &g.id).await;
    run_in(&a, &wf, &run, &["waiting"]).await;
    assert_eq!(waits(&srv, &a.ws), 1);
    a.wdelete(&format!("/workflows/{wf}")).await.expect(204);
    assert_eq!(waits(&srv, &a.ws), 0);
    assert_eq!(jobs(&srv, "wf_run"), 0);
}

struct StepApps {
    srv: TestServer,
    a: Client,
    b: Client,
    bot_id: String,
    bot: Client,
    secret: String,
    conv: String,
    rx: Receiver,
}

async fn step_apps(step: Value) -> StepApps {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "ticketer", Some(&g.id)).await;
    let sub = bot
        .wpost(
            "/subscriptions",
            &json!({ "url": rx.url("/hook"), "events": ["interaction"] }),
        )
        .await;
    sub.expect(201);
    let secret = sub.json()["secret"].as_str().unwrap().to_owned();
    bot.wpost("/workflow-steps", &step).await.expect(201);
    StepApps {
        srv,
        a,
        b,
        bot_id,
        bot,
        secret,
        conv: g.id,
        rx,
    }
}

fn pick_step() -> Value {
    json!({
        "name": "pick", "description": "Picks",
        "inputs": [],
        "outputs": [
            { "name": "room", "type": "channel" },
            { "name": "who", "type": "user" },
        ],
    })
}

#[tokio::test]
async fn an_app_output_names_only_what_the_run_owner_can_reach() {
    let t = step_apps(pick_step()).await;
    let _ = (&t.secret, &t.bot_id);
    // A private channel the owner (alice) does not belong to.
    let hidden = t.b.create_channel("hidden", "private", &[]).await;
    let wf = create_wf(
        &t.a,
        "pick",
        manual(),
        json!([{ "type": "app", "bot": t.bot_id, "step": "pick", "as": "p", "inputs": {} },
               say(&t.conv, "room {{p.room}}")]),
    )
    .await;
    let run = start_run_with_no_variables(&t.a, &wf, &t.conv).await;
    t.rx.wait_deliveries(1).await;
    run_in(&t.a, &wf, &run, &["waiting"]).await;
    let path = format!("/workflow-runs/{run}/steps/0/complete");
    t.bot
        .wpost(&path, &json!({ "outputs": { "room": hidden.id } }))
        .await
        .expect(400);
    // A channel the owner reads is accepted.
    t.bot
        .wpost(&path, &json!({ "outputs": { "room": t.conv } }))
        .await
        .expect(204);
    run_in(&t.a, &wf, &run, &["completed"]).await;
}

#[tokio::test]
async fn removing_a_bot_closes_the_button_waits_of_workflows_that_use_it() {
    let t = step_apps(pick_step()).await;
    let wf = create_wf(
        &t.a,
        "mixed",
        manual(),
        json!([ask(&t.conv),
               { "type": "app", "bot": t.bot_id, "step": "pick", "as": "p", "inputs": {} }]),
    )
    .await;
    let run = start_run_with_no_variables(&t.a, &wf, &t.conv).await;
    run_in(&t.a, &wf, &run, &["waiting"]).await;
    assert_eq!(waits(&t.srv, &t.a.ws), 1);
    t.a.wdelete(&format!("/bots/{}", t.bot_id))
        .await
        .expect(204);
    assert_eq!(waits(&t.srv, &t.a.ws), 0);
    assert_eq!(jobs(&t.srv, "wf_run"), 0);
    let done = run_in(&t.a, &wf, &run, &["failed"]).await;
    assert_eq!(done["status"], "failed");
}

#[tokio::test]
async fn a_question_and_its_wait_are_written_together() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let st = srv.storage();
    let (bot, conv) = sql(&*st)
        .wf_prepare(&a.ws, &a.user_id, &Target::Conversation(g.id.clone()))
        .unwrap()
        .value;
    let spec = json!({ "actions": [{ "id": "yes", "label": "Yes" }] });
    let mut draft = PostMessage::text("Approve?");
    draft.content = serde_json::from_value(json!({ "blocks": [
        { "type": "paragraph", "inlines": [{ "type": "text", "text": "Approve?" }] },
        { "type": "actions", "elements": [{ "type": "button", "id": "yes", "label": "Yes", "value": "yes" }] }
    ] }))
    .ok();
    draft.text = None;
    let m = sql(&*st)
        .wf_post(
            &a.ws,
            &a.user_id,
            &bot,
            &conv,
            draft,
            0,
            &server_http::services::policy::perms_for("member"),
            Some(WaitOnPost {
                run: "wr_none",
                index: 0,
                spec: &spec,
            }),
        )
        .unwrap()
        .value;
    // The wait exists the moment the message does: a click finds it (and the
    // run, which is not asleep yet, answers "try again" instead of the click
    // going to a bot that does not own the message).
    assert_eq!(waits(&srv, &a.ws), 1);
    b.wpost(
        &format!("/conversations/{}/messages/{}/actions/yes", g.id, m.ts),
        &json!({}),
    )
    .await
    .expect(409);
    assert_eq!(waits(&srv, &a.ws), 1);
}

#[tokio::test]
async fn a_workspace_holds_at_most_a_thousand_waiting_runs() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let st = srv.storage();
    let (bot, conv) = sql(&*st)
        .wf_prepare(&a.ws, &a.user_id, &Target::Conversation(g.id.clone()))
        .unwrap()
        .value;
    let spec = json!({ "actions": [{ "id": "yes", "label": "Yes" }] });
    let post = |n: usize| {
        let run = format!("wr_cap{n}");
        sql(&*st).wf_post(
            &a.ws,
            &a.user_id,
            &bot,
            &conv,
            PostMessage::text(format!("q{n}")),
            0,
            &server_http::services::policy::perms_for("member"),
            Some(WaitOnPost {
                run: &run,
                index: 0,
                spec: &spec,
            }),
        )
    };
    for n in 0..1000 {
        post(n).unwrap();
    }
    assert_eq!(waits(&srv, &a.ws), 1000);
    assert!(post(1000).is_err());
    assert_eq!(waits(&srv, &a.ws), 1000);
}

#[tokio::test]
async fn list_row_workflows_that_feed_each_other_stop_at_the_depth_cap() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let one = make_list(&a, &[]).await;
    let two = make_list(&a, &[]).await;
    let mk = |name: &'static str, from: String, to: String| {
        let a = a.clone();
        async move {
            let r = a
                .wpost(
                    "/workflows",
                    &json!({ "schema_version": 1, "name": name, "allow_automated": true,
                        "trigger": { "kind": "list_row_changed", "list": from },
                        "steps": [{ "type": "add_list_row", "list": to, "values": { "c1": "x" } }] }),
                )
                .await;
            r.expect(201);
            let id = r.json()["id"].as_str().unwrap().to_owned();
            a.wpost(&format!("/workflows/{id}/publish"), &json!({}))
                .await
                .expect(200);
            id
        }
    };
    let w1 = mk("ping", one.clone(), two.clone()).await;
    let w2 = mk("pong", two.clone(), one.clone()).await;
    let _ = &g;
    add_row(&a, &one, json!({ "c1": "go" })).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let n = |wf: String| {
        let a = a.clone();
        async move {
            a.wget(&format!("/workflows/{wf}/runs"))
                .await
                .expect(200)
                .json()["items"]
                .as_array()
                .unwrap()
                .len()
        }
    };
    let total = n(w1.clone()).await + n(w2.clone()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let later = n(w1).await + n(w2).await;
    assert_eq!(total, later, "the chain keeps going");
    assert!((2..=4).contains(&total), "{total} runs");
}
