//! The typed wire structs of `parla_protocol` read what the real server sends:
//! every body below is a response or frame of a running server, parsed into
//! its type and written back to JSON equal to the original.

use crate::common;

use std::time::Duration;

use common::auth::start;
use common::auto::*;
use parla_protocol as p;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

/// Parses `v` as `T` and checks that writing it back gives the same JSON
/// (fields the type does not model would show up as a difference).
fn round_trip<T: DeserializeOwned + Serialize + std::fmt::Debug>(v: &Value) -> T {
    let t: T = serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{e}: {v}"));
    let back = serde_json::to_value(&t).unwrap();
    let strip = |x: &Value| {
        let mut x = x.clone();
        if let Some(o) = x.as_object_mut() {
            o.retain(|_, v| !v.is_null());
        }
        x
    };
    assert_eq!(strip(&back), strip(v), "{t:?}");
    t
}

fn para(t: &str) -> Value {
    json!({ "type": "paragraph", "inlines": [{ "type": "text", "text": t }] })
}

/// The summary inside an ops answer without its null fields (the typed
/// struct leaves them out, the server writes `conversation: null`).
fn no_nulls(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(d) = v["document"].as_object_mut() {
        d.retain(|_, x| !x.is_null());
    }
    v
}

#[tokio::test]
async fn documents_comments_and_their_events_parse_into_typed_structs() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let mut b_ev = b.live().await;
    let r = a
        .wpost(
            "/documents",
            &json!({ "title": "Plan", "content": { "blocks": [para("one")] } }),
        )
        .await;
    r.expect(201);
    let created = r.json();
    let doc: p::Document = round_trip(&created);
    assert_eq!(doc.summary.revision, 1);
    let id = doc.summary.id.clone();
    let list = a.wget("/documents").await.expect(200).json();
    for item in list["items"].as_array().unwrap() {
        let _: p::DocumentSummary = round_trip(item);
    }
    let share = a
        .wpost(
            &format!("/documents/{id}/shares"),
            &json!({ "user": b.user_id, "permission": "read" }),
        )
        .await
        .expect(201)
        .json();
    let _: p::DocumentShare = round_trip(&share);
    let ops = a
        .wpatch(
            &format!("/documents/{id}/blocks"),
            &serde_json::to_value(p::PatchDocumentBlocks {
                revision: 1,
                ops: vec![p::BlockOp::Insert {
                    index: 1,
                    block: serde_json::from_value(para("two")).unwrap(),
                }],
            })
            .unwrap(),
        )
        .await
        .expect(200)
        .json();
    let _: p::Document = round_trip(&ops);
    // Block operations: the request and the answer as typed structs, a
    // merge, a conflict and the event of the batch.
    let meta = p::Document::deserialize(&ops).unwrap().block_meta;
    assert_eq!(meta.len(), 2);
    let body = |op_id: &str, ops: Vec<p::DocOp>| {
        serde_json::to_value(p::PostDocumentOps {
            op_id: op_id.into(),
            ops,
        })
        .unwrap()
    };
    let block = |t: &str| -> p::Block { serde_json::from_value(para(t)).unwrap() };
    let first = a
        .wpost(
            &format!("/documents/{id}/ops"),
            &body(
                "o1",
                vec![
                    p::DocOp::Update {
                        id: meta[0].id.clone(),
                        base: meta[0].revision,
                        block: block("zero one"),
                    },
                    p::DocOp::Insert {
                        id: None,
                        after: Some(meta[1].id.clone()),
                        block: block("tail"),
                    },
                    p::DocOp::Move {
                        id: meta[1].id.clone(),
                        after: None,
                    },
                    p::DocOp::Delete {
                        id: "gone".into(),
                        base: None,
                    },
                ],
            ),
        )
        .await
        .expect(200)
        .json();
    let res: p::DocumentOpsResult = round_trip(&no_nulls(&first));
    assert_eq!(
        (res.revision, res.applied.len(), res.replayed),
        (3, 3, false)
    );
    let again = a
        .wpost(
            &format!("/documents/{id}/ops"),
            &body(
                "o1",
                vec![p::DocOp::Delete {
                    id: "gone".into(),
                    base: None,
                }],
            ),
        )
        .await
        .expect(200)
        .json();
    assert!(round_trip::<p::DocumentOpsResult>(&no_nulls(&again)).replayed);
    let merged = a
        .wpost(
            &format!("/documents/{id}/ops"),
            &body(
                "o2",
                vec![p::DocOp::Update {
                    id: meta[0].id.clone(),
                    base: meta[0].revision,
                    block: block("one two"),
                }],
            ),
        )
        .await;
    // Edited from revision 1 in another place than the first update: merges.
    merged.expect(200);
    let res: p::DocumentOpsResult = round_trip(&no_nulls(&merged.json()));
    assert!(matches!(
        res.applied[0],
        p::AppliedOp::Update { merged: true, .. }
    ));
    let clash = a
        .wpost(
            &format!("/documents/{id}/ops"),
            &body(
                "o3",
                vec![p::DocOp::Update {
                    id: meta[0].id.clone(),
                    base: meta[0].revision,
                    block: block("one TWO"),
                }],
            ),
        )
        .await;
    clash.expect(409);
    let detail: p::DocumentOpsConflict = round_trip(&clash.json()["error"]["detail"]);
    assert_eq!(detail.conflicts[0].reason, "overlap");
    assert!(detail.conflicts[0].current.is_some());
    let revs = a
        .wget(&format!("/documents/{id}/revisions"))
        .await
        .expect(200)
        .json();
    for item in revs["items"].as_array().unwrap() {
        let _: p::DocumentRevision = round_trip(item);
    }
    let rev = a
        .wget(&format!("/documents/{id}/revisions/1"))
        .await
        .expect(200)
        .json();
    let _: p::DocumentRevisionContent = round_trip(&rev);
    let c = b
        .wpost(
            &format!("/documents/{id}/comments"),
            &json!({ "text": "nice" }),
        )
        .await
        .expect(201)
        .json();
    let comment: p::DocumentComment = round_trip(&c);
    a.wpatch(
        &format!("/documents/{id}/comments/{}", comment.id),
        &json!({ "resolved": true }),
    )
    .await
    .expect(200);
    let listed = a
        .wget(&format!("/documents/{id}/comments"))
        .await
        .expect(200)
        .json();
    let _: p::DocumentComment = round_trip(&listed["items"][0]);
    b.wdelete(&format!("/documents/{id}/comments/{}", comment.id))
        .await
        .expect(204);
    a.wput(
        &format!("/documents/{id}/presence"),
        &serde_json::to_value(p::DocumentPresenceBody {
            state: "viewing".into(),
            block: Some(meta[0].id.clone()),
        })
        .unwrap(),
    )
    .await
    .expect(204);
    a.wdelete(&format!("/documents/{id}")).await.expect(204);

    // The events bob received, as typed events.
    let frames = jsons(&mut b_ev, Duration::from_millis(600)).await;
    let mut seen = std::collections::BTreeSet::new();
    for f in &frames {
        match f["type"].as_str().unwrap_or_default() {
            "document_updated" | "document_removed" | "document_comment" | "document_ops" => {
                let t: p::DurableEvent = serde_json::from_value(f.clone()).unwrap();
                match (&t.event, f["type"].as_str().unwrap()) {
                    (p::Event::DocumentUpdated { .. }, "document_updated")
                    | (p::Event::DocumentOps { .. }, "document_ops")
                    | (p::Event::DocumentRemoved { .. }, "document_removed")
                    | (p::Event::DocumentCommentChanged { .. }, "document_comment") => {}
                    (e, t) => panic!("{t} parsed as {e:?}: {f}"),
                }
                seen.insert(f["type"].as_str().unwrap().to_owned());
            }
            "document_presence" => {
                let e: p::Ephemeral = serde_json::from_value(f.clone()).unwrap();
                assert!(matches!(e, p::Ephemeral::DocumentPresence { .. }), "{f}");
                seen.insert("document_presence".to_owned());
            }
            _ => {}
        }
    }
    for want in [
        "document_ops",
        "document_updated",
        "document_removed",
        "document_comment",
        "document_presence",
    ] {
        assert!(seen.contains(want), "no {want} in {frames:?}");
    }
}

#[tokio::test]
async fn bots_commands_auto_replies_and_exports_parse_into_typed_structs() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "typed", Some(&g.id)).await;
    let got = a.wget(&format!("/bots/{bot_id}")).await.expect(200).json();
    let _: p::Bot = round_trip(&got);
    let toks = a
        .wget(&format!("/bots/{bot_id}/tokens"))
        .await
        .expect(200)
        .json();
    for t in toks["items"].as_array().unwrap() {
        let _: p::AccessToken = round_trip(t);
    }
    let minted = a
        .wpost(
            &format!("/bots/{bot_id}/tokens"),
            &json!({ "name": "again", "scopes": crate::common::sc::of(&[crate::common::sc::READS]) }),
        )
        .await
        .expect(201)
        .json();
    let t: p::AccessToken = serde_json::from_value(minted).unwrap();
    assert!(t.token.is_some());

    // Commands: register, list, invoke a bot command and answer it.
    let reg = bot
        .wpost(
            "/commands",
            &json!({ "name": "deploy", "description": "ships it", "usage": "<env>" }),
        )
        .await
        .expect(201)
        .json();
    let _: p::Command = round_trip(&reg);
    let listed = a.wget("/commands").await.expect(200).json();
    for c in listed["items"].as_array().unwrap() {
        let _: p::Command = round_trip(c);
    }
    let mut bot_ev = bot.live().await;
    let mut a_ev = a.live().await;
    let accepted = a
        .wpost(
            "/commands/deploy/invoke",
            &serde_json::to_value(p::InvokeCommand {
                conversation: g.id.clone(),
                thread_ts: None,
                text: "prod".into(),
            })
            .unwrap(),
        )
        .await
        .expect(202)
        .json();
    let _: p::CommandAccepted = round_trip(&accepted);
    let bot_frames = jsons(&mut bot_ev, Duration::from_millis(600)).await;
    let inv = bot_frames
        .iter()
        .find(|f| f["type"] == "command_invoked")
        .expect("command_invoked");
    let e: p::Ephemeral = serde_json::from_value(inv.clone()).unwrap();
    let p::Ephemeral::CommandInvoked { response, .. } = &e else {
        panic!("{inv}")
    };
    let _: p::CommandInvocation = round_trip(&json!({
        "invocation": inv["invocation"], "command": inv["command"], "text": inv["text"],
        "conversation": inv["conversation"], "user": inv["user"],
        "response": inv["response"], "deadline": inv["deadline"],
    }));
    let _ = response;
    let ok = a
        .wpost(
            "/commands/shrug/invoke",
            &json!({ "conversation": g.id, "text": "hm" }),
        )
        .await
        .expect(200)
        .json();
    let _: p::CommandOk = round_trip(&ok);
    let changed = jsons(&mut a_ev, Duration::from_millis(400)).await;
    assert!(
        changed
            .iter()
            .filter(|f| f["type"] == "commands_changed")
            .all(|f| matches!(
                serde_json::from_value::<p::DurableEvent>(f.clone())
                    .unwrap()
                    .event,
                p::Event::CommandsChanged {}
            ))
    );

    // Automatic replies.
    let rule = a
        .wpost(
            "/auto-replies",
            &serde_json::to_value(p::CreateAutoReply {
                phrase: "help".into(),
                reply: "see the docs".into(),
            })
            .unwrap(),
        )
        .await
        .expect(201)
        .json();
    let _: p::AutoReply = round_trip(&rule);

    // Export jobs.
    let started = a
        .post_json("/v1/admin/exports", &json!({ "no_files": true }))
        .await
        .expect(202)
        .json();
    let s: p::ExportStarted = round_trip(&started);
    for _ in 0..100 {
        let j = a
            .get(&format!("/v1/admin/exports/{}", s.id))
            .await
            .expect(200)
            .json();
        let job: p::ExportJob = round_trip(&j);
        if job.state == "done" {
            let l = a.get("/v1/admin/exports").await.expect(200).json();
            let _: p::ExportList = round_trip(&l);
            let link = a
                .post_json(&format!("/v1/admin/exports/{}/link", s.id), &json!({}))
                .await
                .expect(200)
                .json();
            let _: p::ExportLink = round_trip(&link);
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("export did not finish");
}

#[test]
fn bodies_with_no_server_here_round_trip_from_their_documented_json() {
    // Passkey bodies (the sign-in ceremony needs an authenticator).
    round_trip::<p::Passkey>(
        &json!({ "id": "abc", "name": "Laptop", "created": 5, "last_used": null, "user_verified": true }),
    );
    round_trip::<p::PasskeyAssertion>(
        &json!({ "id": "a", "client_data_json": "x", "authenticator_data": "y", "signature": "z" }),
    );
    round_trip::<p::PasskeySigninOptions>(
        &json!({ "challenge": "c", "rp_id": "h", "user_verification": "required", "timeout": 300000, "allow": [] }),
    );
    round_trip::<p::PasskeyLink>(
        &json!({ "url": "https://h/security/passkeys?t=x", "expires_in_s": 600 }),
    );
    // The `call_state` frame travels as a typed ephemeral and back.
    let e = p::CallStateEvent {
        call: "k".into(),
        conversation: "c".into(),
        user: "u".into(),
        flags: p::CallFlags {
            muted: true,
            ..Default::default()
        },
    };
    let eph = e.clone().into_ephemeral();
    assert_eq!(p::CallStateEvent::from_ephemeral(&eph), Some(e));
    round_trip::<p::Ephemeral>(
        &json!({ "type": "call_state", "call": "k", "conversation": "c", "user": "u", "muted": true, "camera": false, "screen": false, "hand": false }),
    );
    round_trip::<p::Ephemeral>(
        &json!({ "type": "ephemeral_message", "conversation": "c", "bot": "b", "text": "hi" }),
    );
    round_trip::<p::Event>(
        &json!({ "type": "subscription_disabled", "subscription": "s", "bot": "b", "reason": "timeout" }),
    );
    let int = json!({
        "type": "interaction", "interaction": "int_1", "user": "u", "conversation": "c",
        "message": { "ts": 5 }, "action": { "id": "ok", "kind": "button", "value": "1" },
        "response": "h", "deadline": 9
    });
    let e: p::Ephemeral = serde_json::from_value(int.clone()).unwrap();
    assert!(matches!(e, p::Ephemeral::InteractionReceived { .. }));
    let _: p::Interaction = serde_json::from_value(int).unwrap();
    round_trip::<p::Subscription>(
        &json!({ "id": "s", "bot": "b", "url": "https://x/", "events": ["message_posted"], "state": "active", "failures": 0, "dropped": 0, "created": 1 }),
    );
}

/// Parses a durable frame, checks the round trip and returns its event.
fn durable(f: &Value) -> p::Event {
    round_trip::<p::DurableEvent>(f).event
}

#[tokio::test]
async fn lists_rows_comments_and_their_events_parse_into_typed_structs() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let mut b_ev = b.live().await;
    let cols = json!([
        { "name": "Task", "type": "text" },
        { "name": "State", "type": "select", "options": ["todo", "done"] }
    ]);
    let r = a
        .wpost("/lists", &json!({ "title": "Sprint", "columns": cols }))
        .await;
    r.expect(201);
    let list: p::TrackerList = round_trip(&r.json());
    assert_eq!(list.columns.len(), 2);
    assert_eq!(list.columns[1].options, vec!["todo", "done"]);
    let id = list.id.clone();
    a.wpost(
        &format!("/lists/{id}/shares"),
        &json!({ "user": b.user_id, "permission": "read" }),
    )
    .await
    .expect(201);
    a.wput(
        &format!("/lists/{id}/views/v1"),
        &json!({ "name": "Open", "sort": { "column": "c1", "dir": "asc" },
                 "filter": [{ "column": "c2", "op": "neq", "value": "done" },
                            { "column": "c1", "op": "not_empty" }] }),
    )
    .await
    .expect(200);
    let got: p::TrackerList = round_trip(&a.wget(&format!("/lists/{id}")).await.expect(200).json());
    assert_eq!(got.views[0].filter.len(), 2);
    let page = a.wget("/lists").await.expect(200).json();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    for item in page["items"].as_array().unwrap() {
        let _: p::TrackerList = round_trip(item);
    }
    let r = a
        .wpost(
            &format!("/lists/{id}/rows"),
            &json!({ "cells": { "c1": "write it" } }),
        )
        .await;
    r.expect(201);
    let row: p::ListRow = round_trip(&r.json());
    assert_eq!(row.comment_count, 0);
    let path = format!("/lists/{id}/rows/{}/comments", row.id);
    let r = b
        .wpost(
            &path,
            &serde_json::to_value(p::ListRowCommentBody { text: "hm".into() }).unwrap(),
        )
        .await;
    r.expect(201);
    let comment: p::ListRowComment = round_trip(&r.json());
    assert_eq!(comment.author, b.user_id);
    b.wpatch(
        &format!("{path}/{}", comment.id),
        &json!({ "text": "better" }),
    )
    .await
    .expect(200);
    let comments = b.wget(&path).await.expect(200).json();
    for item in comments["items"].as_array().unwrap() {
        let c: p::ListRowComment = round_trip(item);
        assert!(c.edited.is_some());
    }
    let rows = b
        .wget(&format!("/lists/{id}/rows"))
        .await
        .expect(200)
        .json();
    for item in rows["items"].as_array().unwrap() {
        let r: p::ListRow = round_trip(item);
        assert_eq!(r.comment_count, 1);
    }
    b.wdelete(&format!("{path}/{}", comment.id))
        .await
        .expect(204);
    a.wdelete(&format!("/lists/{id}")).await.expect(204);

    let frames = jsons(&mut b_ev, Duration::from_millis(600)).await;
    let mut seen = std::collections::BTreeSet::new();
    for f in &frames {
        let ty = f["type"].as_str().unwrap_or_default();
        match (ty, durable_or_none(f)) {
            ("list_updated", Some(p::Event::ListUpdated { list })) => {
                assert_eq!(list.id, id);
            }
            ("list_removed", Some(p::Event::ListRemoved { list })) => assert_eq!(list, id),
            (
                "list_row_comment",
                Some(p::Event::ListRowCommentChanged {
                    action,
                    comment,
                    comment_count,
                    ..
                }),
            ) => {
                assert_eq!(comment.list, id);
                if action == "deleted" {
                    assert_eq!(comment_count, 0);
                    assert!(comment.author.is_empty());
                }
            }
            ("list_updated" | "list_removed" | "list_row_comment", other) => {
                panic!("{ty} parsed as {other:?}: {f}")
            }
            _ => continue,
        }
        seen.insert(ty.to_owned());
    }
    for want in ["list_updated", "list_removed", "list_row_comment"] {
        assert!(seen.contains(want), "no {want} in {frames:?}");
    }
}

fn durable_or_none(f: &Value) -> Option<p::Event> {
    f.get("seq").map(|_| durable(f))
}

#[tokio::test]
async fn activity_settings_workflow_template_and_invite_events_parse_into_typed_structs() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let mut a_ev = a.live().await;
    let mut b_ev = b.live().await;

    // Activity: an invitation lands in bob's activity, then he reads it.
    let ch = a.create_channel("typed-room", "channel", &[]).await;
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", ch.id)),
        &json!({ "user_ids": [b.user_id] }),
    )
    .await
    .expect(200);
    b.wpost("/activity/read", &json!({ "all": true }))
        .await
        .expect(200);
    // Settings of the person.
    b.put_json(
        "/v1/me/notification-settings",
        &json!({ "level": "all", "thread_replies": false }),
    )
    .await
    .expect(200);
    // A workflow, a template.
    // A workflow whose owner loses its conversation is switched off and its
    // owner is told.
    let secret = a
        .create_channel("typed-secret", "private", &[b.user_id.as_str()])
        .await;
    let w = a
        .wpost(
            "/workflows",
            &json!({ "schema_version": 1, "name": "w",
                     "trigger": { "kind": "message_posted", "conversation": secret.id, "phrase": "go" },
                     "steps": [{ "type": "send_message", "to": { "conversation": secret.id }, "text": "x" }] }),
        )
        .await;
    w.expect(201);
    let wid = w.json()["id"].as_str().unwrap().to_owned();
    a.wpost(&format!("/workflows/{wid}/publish"), &json!({}))
        .await
        .expect(200);
    a.wdelete(&format!(
        "/conversations/{}/members/{}",
        secret.id, a.user_id
    ))
    .await
    .expect(204);
    b.post(&secret.id, "go").await;
    a.wpost(
        "/templates",
        &json!({ "kind": "document", "name": "tpl", "spec": { "title": "T", "blocks": [] } }),
    )
    .await
    .expect(201);
    // Invite requests, with direct invitations closed to members.
    a.patch_settings(&json!({"permissions": {"invite_workspace": "admins"}}))
        .await
        .expect(200);
    let r = b
        .wpost(
            "/invite-requests",
            &json!({ "email": "friend@example.org" }),
        )
        .await;
    r.expect(201);
    let rid = r.json()["id"].as_str().unwrap().to_owned();
    a.wpost(&format!("/invite-requests/{rid}/deny"), &json!({}))
        .await
        .expect(200);

    let mut seen = std::collections::BTreeSet::new();
    let mut frames = jsons(&mut a_ev, Duration::from_millis(600)).await;
    let a_types: Vec<String> = frames.iter().map(|f| f["type"].to_string()).collect();
    frames.extend(jsons(&mut b_ev, Duration::from_millis(600)).await);
    for f in &frames {
        let ty = f["type"].as_str().unwrap_or_default();
        let ok = match (ty, durable_or_none(f)) {
            ("activity_added", Some(p::Event::ActivityAdded { item, unread })) => {
                assert_eq!(item.ty, "invite");
                assert_eq!(unread, 1);
                true
            }
            ("activity_read", Some(p::Event::ActivityRead { all, unread, .. })) => {
                assert!(all);
                assert_eq!(unread, 0);
                true
            }
            (
                "notification_settings_changed",
                Some(p::Event::NotificationSettingsChanged { settings }),
            ) => {
                assert_eq!(settings.level, "all");
                true
            }
            ("workflow_changed", Some(p::Event::WorkflowChanged { .. }))
            | ("templates_changed", Some(p::Event::TemplatesChanged {}))
            | ("invite_request_added", Some(p::Event::InviteRequestAdded { .. })) => true,
            ("invite_request_decided", Some(p::Event::InviteRequestDecided { state, .. })) => {
                assert_eq!(state, "denied");
                true
            }
            (
                "activity_added"
                | "activity_read"
                | "notification_settings_changed"
                | "workflow_changed"
                | "templates_changed"
                | "invite_request_added"
                | "invite_request_decided",
                other,
            ) => panic!("{ty} parsed as {other:?}: {f}"),
            _ => false,
        };
        if ok {
            seen.insert(ty.to_owned());
        }
    }
    for want in [
        "activity_added",
        "activity_read",
        "notification_settings_changed",
        "workflow_changed",
        "templates_changed",
        "invite_request_added",
        "invite_request_decided",
    ] {
        assert!(seen.contains(want), "no {want}; saw {seen:?} {a_types:?}");
    }
}

#[tokio::test]
async fn shortcut_and_form_events_parse_into_typed_structs() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_bot_id, bot) = full_bot(&srv, &a, "typedsc", Some(&g.id)).await;
    let mut a_ev = a.live().await;
    bot.wpost(
        "/shortcuts",
        &json!({ "id": "go", "kind": "global", "name": "Go", "description": "d" }),
    )
    .await
    .expect(201);
    let w = a
        .wpost(
            "/workflows",
            &json!({ "schema_version": 1, "name": "ask", "trigger": { "kind": "manual" },
                     "steps": [{ "type": "form", "title": "Request", "submit_label": "Send",
                                 "fields": [{ "name": "note", "label": "Note", "type": "short_text", "required": true }] }] }),
        )
        .await;
    w.expect(201);
    let wid = w.json()["id"].as_str().unwrap().to_owned();
    a.wpost(&format!("/workflows/{wid}/publish"), &json!({}))
        .await
        .expect(200);
    a.wpost(
        &format!("/workflows/{wid}/run"),
        &json!({ "conversation": g.id }),
    )
    .await
    .expect(202);
    let mut seen = std::collections::BTreeSet::new();
    for f in jsons(&mut a_ev, Duration::from_millis(800)).await {
        match f["type"].as_str().unwrap_or_default() {
            "shortcuts_changed" => {
                assert!(matches!(durable(&f), p::Event::ShortcutsChanged {}));
                seen.insert("shortcuts_changed");
            }
            "form_opened" => {
                let e: p::Ephemeral = round_trip(&f);
                let p::Ephemeral::FormOpened { title, source, .. } = e else {
                    panic!("{f}")
                };
                assert_eq!(title, "Request");
                assert_eq!(source.unwrap()["kind"], "workflow");
                seen.insert("form_opened");
            }
            _ => {}
        }
    }
    assert!(
        seen.contains("shortcuts_changed") && seen.contains("form_opened"),
        "{seen:?}"
    );
    // The bot's reopened form after a submission with errors has no server
    // path here without a modal exchange; its documented shape round-trips.
    round_trip::<p::Ephemeral>(&json!({
        "type": "form_errors", "form": "wfm_1", "errors": { "note": "required" },
        "title": "Request", "fields": [], "submit_label": "Send", "expires": 9
    }));
}
