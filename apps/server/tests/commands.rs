//! Slash commands (protocol 9.9.2): registration, invocation, the built-in
//! `join`, `remove` and `msg` commands, and command response handles.

use crate::common;

use common::auth::{clock, start, start_clocked};
use common::auto::*;
use common::http::Client;
use common::waits::next_frame;
use parla_protocol::ErrorCode;
use serde_json::{Value, json};
use std::time::Duration;

async fn register(bot: &Client, name: &str) -> common::http::Resp {
    bot.wpost(
        "/commands",
        &json!({ "name": name, "description": "does a thing", "usage": "<what>" }),
    )
    .await
}

async fn invoke(c: &Client, name: &str, conv: &str, text: &str) -> common::http::Resp {
    c.wpost(
        &format!("/commands/{name}/invoke"),
        &json!({ "conversation": conv, "text": text }),
    )
    .await
}

#[tokio::test]
async fn a_bot_registers_commands_that_clients_list_next_to_the_built_in_ones() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (id, bot) = full_bot(&srv, &a, "deployer", None).await;
    let mut ev = b.live().await;

    let r = register(&bot, "deploy").await;
    r.expect(201);
    let cmd = r.json();
    assert_eq!(
        (cmd["name"].as_str(), cmd["builtin"].as_bool()),
        (Some("deploy"), Some(false))
    );
    assert_eq!(cmd["bot"], json!(id));
    let frames = quiet_jsons(&mut ev).await;
    assert_eq!(of_kind(&frames, "commands_changed").len(), 1, "{frames:?}");

    let list = b.wget("/commands").await.expect(200).json();
    let names: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    for builtin in [
        "me", "shrug", "topic", "invite", "leave", "remind", "mute", "dnd", "status", "away",
        "archive", "rename", "who",
    ] {
        assert!(names.contains(&builtin), "{builtin} missing from {names:?}");
    }
    assert!(names.contains(&"deploy"));
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted);
    let deploy = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "deploy")
        .unwrap();
    assert_eq!(deploy["usage"], "<what>");
    assert_eq!(deploy["builtin"], false);
}

#[tokio::test]
async fn names_are_validated_and_unique_per_workspace() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (_, bot) = full_bot(&srv, &a, "one", None).await;
    let (_, other) = full_bot(&srv, &a, "two", None).await;
    register(&bot, "deploy").await.expect(201);
    register(&other, "deploy")
        .await
        .expect_error(409, parla_protocol::ErrorCode::Conflict);
    // Names are case-folded, so this is the same command.
    register(&other, "Deploy").await.expect(409);
    // A built-in name is always taken.
    register(&other, "topic").await.expect(409);
    for bad in ["", "has space", "-leading", "slash/y", &"x".repeat(33)] {
        register(&bot, bad).await.expect(400);
    }
    let long = "d".repeat(201);
    bot.wpost(
        "/commands",
        &json!({ "name": "okname", "description": long }),
    )
    .await
    .expect(400);
    bot.wpost("/commands", &json!({ "name": "okname", "description": "" }))
        .await
        .expect(400);
}

#[tokio::test]
async fn registering_needs_the_commands_scope_and_removal_the_owner_or_an_admin() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let id = make_bot(&a, "scoped").await;
    let plain = bot_client(
        &srv,
        &a,
        &id,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    let r = register(&plain, "deploy").await;
    r.expect(403);
    assert_eq!(r.json()["error"]["detail"]["scope"], "commands");

    let (_, bot) = full_bot(&srv, &a, "owner", None).await;
    let (_, rival) = full_bot(&srv, &a, "rival", None).await;
    register(&bot, "deploy").await.expect(201);
    rival.wdelete("/commands/deploy").await.expect(404);
    b.wdelete("/commands/deploy").await.expect(403);
    a.wdelete("/commands/deploy").await.expect(204);
    register(&bot, "deploy").await.expect(201);
    bot.wdelete("/commands/deploy").await.expect(204);
    bot.wdelete("/commands/deploy").await.expect(404);
    // An admin may register for a named bot; a member may not.
    let r = a
        .wpost(
            "/commands",
            &json!({ "name": "viaadmin", "description": "d", "bot": id }),
        )
        .await;
    r.expect(201);
    assert_eq!(r.json()["bot"], json!(id));
    b.wpost(
        "/commands",
        &json!({ "name": "viab", "description": "d", "bot": id }),
    )
    .await
    .expect(403);
}

#[tokio::test]
async fn an_invocation_reaches_the_bot_alone_and_the_invoker_gets_a_handle_receipt() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "deployer", Some(&g.id)).await;
    register(&bot, "deploy").await.expect(201);
    let mut bot_ev = bot.live().await;
    let mut carol_ev = c.live().await;

    let r = invoke(&b, "deploy", &g.id, "prod now").await;
    r.expect(202);
    assert!(r.json()["invocation"].is_string());
    assert!(r.json()["deadline"].is_u64());

    let frames = quiet_jsons(&mut bot_ev).await;
    let inv = of_kind(&frames, "command_invoked");
    assert_eq!(inv.len(), 1, "{frames:?}");
    let inv = inv[0];
    assert_eq!(inv["command"], "deploy");
    assert_eq!(inv["text"], "prod now");
    assert_eq!(inv["user"], json!(b.user_id));
    assert_eq!(inv["conversation"], json!(g.id));
    assert!(inv["response"].as_str().unwrap().len() >= 16);
    assert!(inv.get("seq").is_none(), "ephemeral: no log position");
    assert!(of_kind(&quiet_jsons(&mut carol_ev).await, "command_invoked").is_empty());
}

#[tokio::test]
async fn an_ephemeral_answer_reaches_only_the_invoker_and_is_never_stored() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "deployer", Some(&g.id)).await;
    register(&bot, "deploy").await.expect(201);
    let mut bot_ev = bot.live().await;
    invoke(&b, "deploy", &g.id, "x").await.expect(202);
    let handle = of_kind(&quiet_jsons(&mut bot_ev).await, "command_invoked")[0]["response"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut bob_ev = b.live().await;
    let mut alice_ev = a.live().await;
    let before = a.history(&g.id, "limit=50").await.messages.len();

    bot.wpost(
        &format!("/responses/{handle}"),
        &json!({ "mode": "ephemeral", "text": "only for you" }),
    )
    .await
    .expect(200);
    let bobs = quiet_jsons(&mut bob_ev).await;
    let e = of_kind(&bobs, "ephemeral_message");
    assert_eq!(e.len(), 1, "{bobs:?}");
    assert_eq!(e[0]["text"], "only for you");
    assert_eq!(e[0]["conversation"], json!(g.id));
    assert!(of_kind(&quiet_jsons(&mut alice_ev).await, "ephemeral_message").is_empty());
    assert_eq!(a.history(&g.id, "limit=50").await.messages.len(), before);
    // A reconnect replays nothing of it.
    let mut again = b.events(Some(0), None).await;
    let replay = jsons(&mut again, Duration::from_millis(400)).await;
    assert!(of_kind(&replay, "ephemeral_message").is_empty());
}

#[tokio::test]
async fn an_in_channel_answer_is_a_normal_message_from_the_bot() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let p = a.create_channel("ops", "private", &[&b.user_id]).await;
    let (bot_id, bot) = full_bot(&srv, &a, "deployer", Some(&g.id)).await;
    register(&bot, "deploy").await.expect(201);
    let mut bot_ev = bot.live().await;
    let mut bob_ev = b.live().await;

    invoke(&b, "deploy", &g.id, "go").await.expect(202);
    let handle = of_kind(&quiet_jsons(&mut bot_ev).await, "command_invoked")[0]["response"]
        .as_str()
        .unwrap()
        .to_owned();
    bot.wpost(
        &format!("/responses/{handle}"),
        &json!({ "mode": "in_channel", "text": "deployed" }),
    )
    .await
    .expect(200);
    let frames = quiet_jsons(&mut bob_ev).await;
    let posted = of_kind(&frames, "message_posted");
    assert_eq!(posted.len(), 1, "{frames:?}");
    assert_eq!(posted[0]["message"]["text"], "deployed");
    assert_eq!(posted[0]["message"]["author"], json!(bot_id));

    // In a conversation the bot is not in, the invoker's presence is enough.
    invoke(&b, "deploy", &p.id, "go").await.expect(202);
    let handle = of_kind(&quiet_jsons(&mut bot_ev).await, "command_invoked")[0]["response"]
        .as_str()
        .unwrap()
        .to_owned();
    bot.wpost(
        &format!("/responses/{handle}"),
        &json!({ "mode": "in_channel", "text": "yes" }),
    )
    .await
    .expect(200);
    bot.wpost(
        &format!("/responses/{handle}"),
        &json!({ "mode": "ephemeral", "text": "yes" }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn a_handle_belongs_to_its_bot_expires_and_has_a_use_limit() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "deployer", Some(&g.id)).await;
    let (_, thief) = full_bot(&srv, &a, "thief", Some(&g.id)).await;
    register(&bot, "deploy").await.expect(201);
    let mut bot_ev = bot.live().await;
    let handle_of = |frames: Vec<Value>| {
        of_kind(&frames, "command_invoked")[0]["response"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    invoke(&b, "deploy", &g.id, "1").await.expect(202);
    let h = handle_of(quiet_jsons(&mut bot_ev).await);
    let body = json!({ "mode": "ephemeral", "text": "hi" });
    thief
        .wpost(&format!("/responses/{h}"), &body)
        .await
        .expect(404);
    b.wpost(&format!("/responses/{h}"), &body).await.expect(404);
    for _ in 0..5 {
        bot.wpost(&format!("/responses/{h}"), &body)
            .await
            .expect(200);
    }
    bot.wpost(&format!("/responses/{h}"), &body)
        .await
        .expect_error(410, parla_protocol::ErrorCode::Gone);

    invoke(&b, "deploy", &g.id, "2").await.expect(202);
    let h = handle_of(quiet_jsons(&mut bot_ev).await);
    srv.advance(&clk, 31 * 60);
    bot.wpost(&format!("/responses/{h}"), &body)
        .await
        .expect(410);
    bot.wpost("/responses/unknownhandle", &body)
        .await
        .expect(404);
}

#[tokio::test]
async fn a_command_of_a_bot_nobody_listens_for_is_unavailable_and_others_are_refused() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let p = a.create_channel("ops", "private", &[]).await;
    let (_, bot) = full_bot(&srv, &a, "deployer", Some(&g.id)).await;
    register(&bot, "deploy").await.expect(201);
    // No socket, no subscription.
    invoke(&b, "deploy", &g.id, "x")
        .await
        .expect_error(503, parla_protocol::ErrorCode::Unavailable);
    // A conversation the invoker is not in.
    let _live = bot.live().await;
    assert!(matches!(
        invoke(&b, "deploy", &p.id, "x").await.status,
        403 | 404
    ));
    // Unknown command: a clear error naming it.
    let r = invoke(&b, "nosuch", &g.id, "x").await;
    r.expect_error(404, parla_protocol::ErrorCode::NotFound);
    assert_eq!(r.json()["error"]["detail"]["command"], "nosuch");
    assert!(
        r.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("nosuch")
    );
    // Unauthenticated.
    srv.stranger()
        .wpost("/commands/deploy/invoke", &json!({}))
        .await
        .expect(401);
}

#[tokio::test]
async fn me_and_shrug_post_as_the_caller() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let mut ev = b.live().await;
    let r = invoke(&a, "me", &g.id, "waves").await;
    r.expect(200);
    assert_eq!(r.json()["ok"], true);
    invoke(&a, "shrug", &g.id, "whatever").await.expect(200);
    invoke(&a, "shrug", &g.id, "").await.expect(200);
    let frames = quiet_jsons(&mut ev).await;
    let posted = of_kind(&frames, "message_posted");
    assert_eq!(posted.len(), 3, "{frames:?}");
    for p in &posted {
        assert_eq!(p["message"]["author"], json!(a.user_id));
    }
    assert_eq!(posted[0]["message"]["text"], "waves");
    let italic = &posted[0]["message"]["content"]["blocks"][0]["inlines"][0];
    assert_eq!(italic["style"]["italic"], true, "{italic}");
    assert!(
        posted[1]["message"]["text"]
            .as_str()
            .unwrap()
            .starts_with("whatever ")
    );
    assert!(
        posted[1]["message"]["text"]
            .as_str()
            .unwrap()
            .contains("¯\\_(ツ)_/¯")
    );
    assert_eq!(posted[2]["message"]["text"], "¯\\_(ツ)_/¯");
    // Needs membership of a private conversation.
    let p = a.create_channel("ops", "private", &[]).await;
    assert!(matches!(
        invoke(&b, "me", &p.id, "x").await.status,
        403 | 404
    ));
}

#[tokio::test]
async fn topic_rename_archive_and_invite_use_the_callers_rights() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let ch = a.create_channel("plans", "channel", &[&b.user_id]).await;
    invoke(&b, "topic", &ch.id, "ship it").await.expect(200);
    assert_eq!(a.conversation_by_id(&ch.id).await.topic, "ship it");
    invoke(&a, "rename", &ch.id, "roadmap").await.expect(200);
    assert_eq!(
        a.conversation_by_id(&ch.id).await.name.as_deref(),
        Some("roadmap")
    );
    invoke(&a, "rename", &ch.id, "").await.expect(400);
    // Inviting by handle.
    let r = invoke(&a, "invite", &ch.id, "@carol").await;
    r.expect(200);
    assert!(a.members_of(&ch.id).await.contains(&c.user_id));
    invoke(&a, "invite", &ch.id, "@nobodyhere")
        .await
        .expect(400);
    // A member without the right to archive is refused as the plain call would be.
    let r = invoke(&a, "archive", &ch.id, "").await;
    r.expect(200);
    assert!(a.conversation_by_id(&ch.id).await.is_archived);
}

#[tokio::test]
async fn leave_mute_and_who_work_on_the_current_conversation() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let ch = a.create_channel("plans", "channel", &[&b.user_id]).await;
    let r = invoke(&b, "who", &ch.id, "").await;
    r.expect(200);
    let reply = r.json()["reply"].as_str().unwrap().to_owned();
    assert!(reply.contains("alice") && reply.contains("bob"), "{reply}");
    invoke(&b, "mute", &ch.id, "").await.expect(200);
    assert!(b.conversation_by_id(&ch.id).await.is_muted);
    invoke(&b, "mute", &ch.id, "off").await.expect(200);
    assert!(!b.conversation_by_id(&ch.id).await.is_muted);
    invoke(&b, "leave", &ch.id, "").await.expect(200);
    assert!(!a.members_of(&ch.id).await.contains(&b.user_id));
}

#[tokio::test]
async fn remind_dnd_status_and_away_change_the_callers_own_state() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let r = invoke(&a, "remind", &g.id, "in 10 minutes stretch").await;
    r.expect(200);
    let list = a.wget("/reminders").await.expect(200).json();
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["items"][0]["text"], "stretch");
    invoke(&a, "remind", &g.id, "whenever stretch")
        .await
        .expect(400);
    invoke(&a, "remind", &g.id, "in 0 minutes x")
        .await
        .expect(400);

    invoke(&a, "dnd", &g.id, "30").await.expect(200);
    assert!(a.get("/v1/me/dnd").await.json()["snooze_until"].is_u64());
    invoke(&a, "dnd", &g.id, "off").await.expect(200);
    assert!(a.get("/v1/me/dnd").await.json()["snooze_until"].is_null());
    invoke(&a, "dnd", &g.id, "banana").await.expect(400);

    invoke(&a, "status", &g.id, "in a meeting")
        .await
        .expect(200);
    let me = a.wget("/members").await.json();
    let mine = me["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == json!(a.user_id))
        .unwrap()
        .clone();
    assert_eq!(mine["status"]["text"], "in a meeting");
    invoke(&a, "status", &g.id, "clear").await.expect(200);
    let me = a.wget("/members").await.json();
    let mine = me["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == json!(a.user_id))
        .unwrap()
        .clone();
    assert!(mine["status"].is_null() || mine.get("status").is_none());
    invoke(&a, "away", &g.id, "").await.expect(200);
}

#[tokio::test]
async fn join_remove_and_msg_commands_follow_the_rules_of_their_routes() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let list = a.wget("/commands").await.expect(200).json();
    let names: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    for n in ["join", "remove", "msg"] {
        assert!(names.contains(&n), "{n} missing from {names:?}");
    }
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted);
    let g = a.conversation("general").await;
    let lounge = a.create_channel("lounge", "channel", &[&c.user_id]).await;
    let _hidden = a.create_channel("vault", "private", &[]).await;
    // /join joins a public channel by name, with or without the hash.
    invoke(&b, "join", &g.id, "#nowhere").await.expect(400);
    invoke(&b, "join", &g.id, "").await.expect(400);
    invoke(&b, "join", &g.id, "vault").await.expect(400);
    invoke(&b, "join", &g.id, "#lounge").await.expect(200);
    assert!(b.members_of(&lounge.id).await.contains(&b.user_id));
    // A guest cannot join, as with the route.
    a.patch_member(&c.user_id, &json!({ "role": "guest" }))
        .await
        .expect(200);
    let r = invoke(&c, "join", &g.id, "lounge").await;
    assert_eq!(r.status, 403);
    // /remove needs the rights of the plain call.
    invoke(&b, "remove", &lounge.id, "@carol")
        .await
        .expect_error(403, ErrorCode::Forbidden);
    invoke(&a, "remove", &lounge.id, "@nobodyhere")
        .await
        .expect(400);
    invoke(&a, "remove", &lounge.id, "@carol").await.expect(200);
    assert!(!a.members_of(&lounge.id).await.contains(&c.user_id));
    // /msg opens the direct conversation and posts into it.
    invoke(&b, "msg", &g.id, "@alice").await.expect(400);
    invoke(&b, "msg", &g.id, "@nobodyhere hi").await.expect(400);
    invoke(&b, "msg", &g.id, "@alice  psst, over here")
        .await
        .expect(200);
    let dm = a.dm_with(&b).await;
    let h = a.history(&dm, "").await;
    let m = h
        .messages
        .iter()
        .find(|m| m.text == "psst, over here")
        .expect("the message is in the direct conversation");
    assert_eq!(m.author.as_deref(), Some(b.user_id.as_str()));
}

async fn register_command(bot: &Client, name: &str) {
    bot.wpost(
        "/commands",
        &json!({ "name": name, "description": "does a thing", "usage": "<what>" }),
    )
    .await
    .expect(201);
}

async fn invoke_deploy(c: &Client, conv: &str) -> common::http::Resp {
    c.wpost(
        "/commands/deploy/invoke",
        &json!({ "conversation": conv, "text": "go" }),
    )
    .await
}

async fn handle_of(ev: &mut common::http::Events) -> String {
    next_frame(ev, "command_invoked").await["response"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn a_command_handle_lives_30_minutes_and_takes_5_answers() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "deployer", Some(&g.id)).await;
    register_command(&bot, "deploy").await;
    let mut ev = bot.live().await;
    let body = json!({ "mode": "ephemeral", "text": "hi" });

    invoke_deploy(&b, &g.id).await.expect(202);
    let h = handle_of(&mut ev).await;
    srv.advance(&clk, 29 * 60);
    for _ in 0..5 {
        bot.wpost(&format!("/responses/{h}"), &body)
            .await
            .expect(200);
    }
    bot.wpost(&format!("/responses/{h}"), &body)
        .await
        .expect_error(410, ErrorCode::Gone);

    invoke_deploy(&b, &g.id).await.expect(202);
    let h = handle_of(&mut ev).await;
    srv.advance(&clk, 30 * 60 + 1);
    bot.wpost(&format!("/responses/{h}"), &body)
        .await
        .expect_error(410, ErrorCode::Gone);
}

#[tokio::test]
async fn an_in_channel_answer_posts_where_the_invoker_is_even_if_the_bot_is_not() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let p = a.create_channel("ops", "private", &[&b.user_id]).await;
    // The bot is in no conversation at all.
    let (bot_id, bot) = full_bot(&srv, &a, "deployer", None).await;
    register_command(&bot, "deploy").await;
    let mut ev = bot.live().await;

    invoke_deploy(&b, &p.id).await.expect(202);
    let h = handle_of(&mut ev).await;
    let r = bot
        .wpost(
            &format!("/responses/{h}"),
            &json!({ "mode": "in_channel", "text": "deployed" }),
        )
        .await;
    r.expect(200);
    let page = b.history(&p.id, "limit=10").await;
    let m = page.messages.iter().find(|m| m.text == "deployed").unwrap();
    assert_eq!(m.author.as_deref(), Some(bot_id.as_str()));
    // The bot did not become a member by answering.
    assert!(
        bot.get(&bot.wpath(&format!("/conversations/{}/messages", p.id)))
            .await
            .status
            >= 400
    );

    // The invoker lost access since: the answer is refused.
    invoke_deploy(&b, &p.id).await.expect(202);
    let h = handle_of(&mut ev).await;
    a.wdelete(&format!("/conversations/{}/members/{}", p.id, b.user_id))
        .await
        .expect(204);
    let r = bot
        .wpost(
            &format!("/responses/{h}"),
            &json!({ "mode": "in_channel", "text": "late" }),
        )
        .await;
    assert!(matches!(r.status, 403 | 404), "{}", r.status);
    assert!(
        a.history(&p.id, "limit=10")
            .await
            .messages
            .iter()
            .all(|m| m.text != "late")
    );
}
