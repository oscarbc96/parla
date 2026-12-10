//! Automatic replies (protocol 9.9.5).

use test_support as common;

use common::auth::start;
use common::auto::*;
use common::http::Client;
use serde_json::json;

async fn rule(a: &Client, phrase: &str, reply: &str) -> common::http::Resp {
    a.wpost(
        "/auto-replies",
        &json!({ "phrase": phrase, "reply": reply }),
    )
    .await
}

#[tokio::test]
async fn admins_manage_rules_and_members_read_them() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let r = rule(&a, "wifi password", "It is on the fridge.").await;
    r.expect(201);
    let id = r.json()["id"].as_str().unwrap().to_owned();
    assert_eq!(r.json()["created_by"], json!(a.user_id));
    rule(&b, "x", "y").await.expect(403);
    assert_eq!(
        b.wget("/auto-replies").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    b.wpatch(&format!("/auto-replies/{id}"), &json!({ "reply": "no" }))
        .await
        .expect(403);
    b.wdelete(&format!("/auto-replies/{id}")).await.expect(403);
    a.wpatch(
        &format!("/auto-replies/{id}"),
        &json!({ "reply": "Ask reception." }),
    )
    .await
    .expect(200);
    assert_eq!(
        a.wget("/auto-replies").await.json()["items"][0]["reply"],
        "Ask reception."
    );
    // Duplicates ignore case; fields are bounded.
    rule(&a, "WiFi Password", "again").await.expect(409);
    for (p, r) in [
        ("", "r"),
        ("p", ""),
        (&"x".repeat(101) as &str, "r"),
        ("p2", &"y".repeat(2001)),
    ] {
        rule(&a, p, r).await.expect(400);
    }
    a.wdelete(&format!("/auto-replies/{id}")).await.expect(204);
    a.wdelete(&format!("/auto-replies/{id}")).await.expect(404);
    srv.stranger().wget("/auto-replies").await.expect(401);
}

#[tokio::test]
async fn at_most_one_hundred_rules() {
    let srv = start().await;
    let a = srv.client("alice").await;
    for i in 0..100 {
        rule(&a, &format!("phrase number {i}"), "r")
            .await
            .expect(201);
    }
    rule(&a, "one too many", "r")
        .await
        .expect_error(413, protocol::ErrorCode::TooLarge);
}

#[tokio::test]
async fn a_matching_message_gets_one_thread_reply_from_the_assistant() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    rule(&a, "wifi password", "It is on the fridge.")
        .await
        .expect(201);
    let mut ev = a.live().await;

    let m = b.post(&g.id, "Hi all, what is the WiFi Password?").await;
    let frames = quiet_jsons(&mut ev).await;
    let posted: Vec<_> = of_kind(&frames, "message_posted");
    assert_eq!(posted.len(), 2, "{frames:?}");
    let reply = &posted[1]["message"];
    assert_eq!(reply["text"], "It is on the fridge.");
    assert_eq!(reply["thread_root"], m.ts);
    let assistant = reply["author"].as_str().unwrap().to_owned();
    assert_ne!(assistant, b.user_id);
    let members = a.wget("/members").await.json();
    let me = members["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == json!(assistant))
        .unwrap()
        .clone();
    assert_eq!(
        (me["is_bot"].as_bool(), me["handle"].as_str()),
        (Some(true), Some("assistant"))
    );
    // It need not be a member of the conversation.
    assert!(!a.members_of(&g.id).await.contains(&assistant));
    // The same assistant answers the next time.
    b.post(&g.id, "wifi password again").await;
    let again = quiet_jsons(&mut ev).await;
    assert_eq!(
        of_kind(&again, "message_posted")[1]["message"]["author"],
        json!(assistant)
    );
}

#[tokio::test]
async fn the_phrase_must_match_whole_and_the_first_rule_wins() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    rule(&a, "help", "first").await.expect(201);
    rule(&a, "help me", "second").await.expect(201);
    rule(&a, "parking", "park").await.expect(201);
    let mut ev = a.live().await;
    let replies = |frames: &[serde_json::Value]| -> Vec<String> {
        of_kind(frames, "message_posted")
            .iter()
            .skip(1)
            .map(|f| f["message"]["text"].as_str().unwrap().to_owned())
            .collect()
    };
    for (text, expect) in [
        ("please help me", vec!["first"]),
        ("helpful tips", vec![]),
        ("a parking, please", vec!["park"]),
        ("carparking", vec![]),
        ("can someone HELP?", vec!["first"]),
        ("nothing relevant", vec![]),
    ] {
        b.post(&g.id, text).await;
        let frames = quiet_jsons(&mut ev).await;
        let got = if of_kind(&frames, "message_posted").is_empty() {
            vec![]
        } else {
            replies(&frames)
        };
        assert_eq!(got, expect, "{text}");
    }
}

#[tokio::test]
async fn bots_webhooks_the_assistant_itself_and_edits_never_trigger() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    // The reply itself holds the phrase: it must not answer itself.
    rule(&a, "ping", "ping back").await.expect(201);
    let (_, bot) = full_bot(&srv, &a, "chatty", Some(&g.id)).await;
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
    let mut ev = a.live().await;

    bot.post(&g.id, "ping from a bot").await;
    a.without_token()
        .post_json(&path, &json!({ "text": "ping from a hook" }))
        .await
        .expect(201);
    let frames = quiet_jsons(&mut ev).await;
    assert_eq!(
        of_kind(&frames, "message_posted").len(),
        2,
        "no replies: {frames:?}"
    );

    // A person's message gets exactly one reply, and that reply gets none.
    b.post(&g.id, "ping").await;
    let frames = quiet_jsons(&mut ev).await;
    assert_eq!(of_kind(&frames, "message_posted").len(), 2, "{frames:?}");
    // An edit that adds the phrase does not trigger.
    let m = b.post(&g.id, "nothing").await;
    quiet_jsons(&mut ev).await;
    b.edit_resp(&g.id, m.ts, &json!({ "text": "ping" }))
        .await
        .expect(200);
    let frames = quiet_jsons(&mut ev).await;
    assert!(of_kind(&frames, "message_posted").is_empty(), "{frames:?}");
}

#[tokio::test]
async fn a_thread_reply_is_answered_in_its_thread_and_deleted_rules_stop() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let id = rule(&a, "standup", "At ten.").await.json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let root = a.post(&g.id, "root").await;
    let mut ev = a.live().await;
    b.reply(&g.id, root.ts, "when is standup?").await;
    let frames = quiet_jsons(&mut ev).await;
    let posted = of_kind(&frames, "message_posted");
    assert_eq!(posted.len(), 2, "{frames:?}");
    assert_eq!(posted[1]["message"]["thread_root"], root.ts);
    a.wdelete(&format!("/auto-replies/{id}")).await.expect(204);
    b.post(&g.id, "standup?").await;
    assert_eq!(
        of_kind(&quiet_jsons(&mut ev).await, "message_posted").len(),
        1
    );
}

#[tokio::test]
async fn direct_messages_between_people_are_answered_too_but_only_for_people() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    rule(&a, "hello assistant", "Hi!").await.expect(201);
    let dm = b.dm_with(&a).await;
    let mut ev = a.live().await;
    b.post(&dm, "hello assistant").await;
    let frames = quiet_jsons(&mut ev).await;
    assert_eq!(of_kind(&frames, "message_posted").len(), 2, "{frames:?}");
}
