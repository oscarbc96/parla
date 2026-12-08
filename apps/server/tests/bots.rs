//! Bot users (protocol 9.9.1): tokens, owners and takeover, ephemeral
//! messages, name and icon overrides, message metadata for apps, automatic
//! replies, and the bot list per workspace.

use crate::common;

use common::accounts::new_ws;
use common::adm::uid;
use common::apps::{add_member, channel, hook_path, raw_message};
use common::auth::{start, start_with};
use common::auto::*;
use common::blocks::meta;
use common::db::sql_one;
use common::files_search::png;
use common::http::{Client, TestServer};
use common::waits::until_some;
use parla_protocol::ErrorCode;
use parla_server::store::sql;
use serde_json::{Value, json};
use std::time::Duration;

#[tokio::test]
async fn an_admin_creates_a_bot_that_is_a_member_with_is_bot() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let mut ev = srv.client("bob").await.live().await;
    let r = a
        .wpost(
            "/bots",
            &json!({ "handle": "deploybot", "display_name": "Deploy bot", "description": "ships things" }),
        )
        .await;
    r.expect(201);
    let bot = r.json();
    let id = bot["id"].as_str().unwrap().to_owned();
    assert_eq!(bot["handle"], "deploybot");
    assert_eq!(bot["description"], "ships things");
    assert_eq!(bot["owner"], json!(a.user_id));
    assert_eq!(bot["deactivated"], false);

    let members = a.wget("/members").await.expect(200).json();
    let m = members["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == json!(id))
        .expect("the bot is listed as a member")
        .clone();
    assert_eq!(m["is_bot"], true);
    assert_eq!(m["role"], "member");
    // Everyone hears about the new member.
    let frames = quiet_jsons(&mut ev).await;
    assert!(
        of_kind(&frames, "member_updated")
            .iter()
            .any(|f| f["member"]["id"] == json!(id)),
        "{frames:?}"
    );
    // A taken handle is a conflict.
    a.wpost(
        "/bots",
        &json!({ "handle": "deploybot", "display_name": "x" }),
    )
    .await
    .expect_error(409, parla_protocol::ErrorCode::Conflict);
    // Handles follow the user rules.
    a.wpost(
        "/bots",
        &json!({ "handle": "Bad Handle!", "display_name": "x" }),
    )
    .await
    .expect(400);
}

#[tokio::test]
async fn members_create_bots_only_when_the_permission_allows_and_manage_only_their_own() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let r = b
        .wpost("/bots", &json!({ "handle": "bobbot", "display_name": "B" }))
        .await;
    r.expect(403);
    assert_eq!(r.json()["error"]["detail"]["policy"], "create_bots");

    a.set_perm("create_bots", "members").await;
    let mine = b
        .wpost("/bots", &json!({ "handle": "bobbot", "display_name": "B" }))
        .await;
    mine.expect(201);
    let id = mine.json()["id"].as_str().unwrap().to_owned();

    // A member lists and edits only their own bots; an admin all of them.
    let alice_bot = make_bot(&a, "alicebot").await;
    let listed = b.wget("/bots").await.expect(200).json();
    let ids: Vec<&str> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![id.as_str()]);
    assert_eq!(
        a.wget("/bots").await.json()["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    b.wget(&format!("/bots/{alice_bot}")).await.expect(404);
    c.wpatch(&format!("/bots/{id}"), &json!({ "description": "x" }))
        .await
        .expect(404);
    b.wpatch(&format!("/bots/{id}"), &json!({ "description": "mine" }))
        .await
        .expect(200);
    a.wpatch(
        &format!("/bots/{id}"),
        &json!({ "display_name": "Renamed" }),
    )
    .await
    .expect(200);
    assert_eq!(
        a.wget(&format!("/bots/{id}")).await.json()["display_name"],
        "Renamed"
    );
}

#[tokio::test]
async fn a_bot_posts_in_conversations_it_is_in_and_nowhere_else() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let random = a.conversation("random").await;
    let (id, bot) = full_bot(&srv, &a, "helper", Some(&g.id)).await;

    let m = bot.post(&g.id, "hello from the bot").await;
    assert_eq!(m.author.as_deref(), Some(id.as_str()));
    // It reads its own conversation.
    assert_eq!(bot.history(&g.id, "limit=5").await.messages[0].ts, m.ts);
    // A public channel it has not joined is invisible to it, unlike to a person.
    bot.get(&bot.wpath(&format!("/conversations/{}/messages", random.id)))
        .await
        .expect(404);
    a.get(&a.wpath(&format!("/conversations/{}/messages", random.id)))
        .await
        .expect(200);
    let r = bot
        .post_resp(&random.id, &json!({ "text": "sneaky" }))
        .await;
    assert!(matches!(r.status, 403 | 404), "{}", r.status);
    // It may join a public channel itself.
    bot.wpost(&format!("/conversations/{}/join", random.id), &json!({}))
        .await
        .expect(200);
    bot.post(&random.id, "now allowed").await;
    // Editing and reacting work on its own message; it cannot edit a person's.
    bot.edit_resp(&g.id, m.ts, &json!({ "text": "edited" }))
        .await
        .expect(200);
    let theirs = a.post(&g.id, "from alice").await;
    assert!(
        bot.edit_resp(&g.id, theirs.ts, &json!({ "text": "no" }))
            .await
            .status
            >= 400
    );
    bot.react(&g.id, theirs.ts, "👍").await.expect(204);
}

#[tokio::test]
async fn a_private_conversation_stays_closed_to_a_bot_until_it_is_added() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let p = a.create_channel("secret", "private", &[]).await;
    let (id, bot) = full_bot(&srv, &a, "peeker", None).await;
    bot.get(&bot.wpath(&format!("/conversations/{}/messages", p.id)))
        .await
        .expect(404);
    let mut ev = bot.live().await;
    a.post(&p.id, "before").await;
    assert!(
        quiet_jsons(&mut ev).await.is_empty(),
        "no events from outside"
    );
    a.wpost(
        &format!("/conversations/{}/members", p.id),
        &json!({ "user_ids": [id] }),
    )
    .await
    .expect(200);
    bot.history(&p.id, "limit=5").await;
}

#[tokio::test]
async fn the_bots_socket_gets_only_the_events_of_its_conversations() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let p = a.create_channel("hidden", "private", &[]).await;
    let (_, bot) = full_bot(&srv, &a, "listener", Some(&g.id)).await;
    let mut ev = bot.live().await;
    a.post(&g.id, "visible").await;
    a.post(&p.id, "invisible").await;
    let frames = quiet_jsons(&mut ev).await;
    let posted = of_kind(&frames, "message_posted");
    assert_eq!(posted.len(), 1, "{frames:?}");
    assert_eq!(posted[0]["message"]["text"], "visible");
}

#[tokio::test]
async fn a_bot_cannot_be_an_admin_create_bots_or_mint_tokens() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (id, bot) = full_bot(&srv, &a, "limited", None).await;
    a.patch_member(&id, &json!({ "role": "admin" }))
        .await
        .expect(400);
    a.patch_member(&id, &json!({ "role": "owner" }))
        .await
        .expect(400);
    bot.wpost("/bots", &json!({ "handle": "child", "display_name": "x" }))
        .await
        .expect(403);
    bot.make_pat(&crate::common::sc::of(&[crate::common::sc::READS]))
        .await
        .expect(403);
    // A bot token never carries admin.
    a.wpost(
        &format!("/bots/{id}/tokens"),
        &json!({ "name": "x", "scopes": ["admin"] }),
    )
    .await
    .expect(400);
}

#[tokio::test]
async fn tokens_are_hashed_listed_without_secrets_rotated_and_revoked() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let id = make_bot(&a, "tokenbot").await;
    a.wpost(
        &format!("/conversations/{}/members", g.id),
        &json!({ "user_ids": [id] }),
    )
    .await
    .expect(200);
    let created = a
        .wpost(
            &format!("/bots/{id}/tokens"),
            &json!({ "name": "main", "scopes": crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]) }),
        )
        .await;
    created.expect(201);
    let tid = created.json()["id"].as_str().unwrap().to_owned();
    let token = created.json()["token"].as_str().unwrap().to_owned();
    let bot = parla_server_client(&srv, &token).await;
    bot.post(&g.id, "works").await;

    let listed = a
        .wget(&format!("/bots/{id}/tokens"))
        .await
        .expect(200)
        .json();
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert!(listed["items"][0].get("token").is_none());
    assert!(!listed.to_string().contains(&token));

    // Rotation: a new secret at once, the old one dead.
    let mut sock = bot.live().await;
    let rot = a
        .wpost(&format!("/bots/{id}/tokens/{tid}/rotate"), &json!({}))
        .await;
    rot.expect(200);
    let new_token = rot.json()["token"].as_str().unwrap().to_owned();
    assert_ne!(new_token, token);
    assert_eq!(
        sock.close_code().await,
        Some(4003),
        "the old token's socket closes"
    );
    bot.get("/v1/session").await.expect(401);
    parla_server_client(&srv, &new_token)
        .await
        .post(&g.id, "still works")
        .await;

    // Revocation.
    let list = a.wget(&format!("/bots/{id}/tokens")).await.json();
    let live_id = list["items"][0]["id"].as_str().unwrap().to_owned();
    a.wdelete(&format!("/bots/{id}/tokens/{live_id}"))
        .await
        .expect(204);
    Client::raw(&srv.base, &new_token)
        .get("/v1/session")
        .await
        .expect(401);
    // Another member cannot touch the bot's tokens.
    srv.client("carol")
        .await
        .wpost(&format!("/bots/{id}/tokens"), &json!({ "name": "x" }))
        .await
        .expect(404);
}

async fn parla_server_client(srv: &common::http::TestServer, token: &str) -> Client {
    Client::new(&srv.base, token).await
}

#[tokio::test]
async fn deleting_a_bot_ends_its_access_and_keeps_its_messages() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (id, bot) = full_bot(&srv, &a, "shortlived", Some(&g.id)).await;
    let m = bot.post(&g.id, "I was here").await;
    let mut sock = bot.live().await;
    let mut watcher = srv.client("bob").await.live().await;
    a.wdelete(&format!("/bots/{id}")).await.expect(204);
    assert_eq!(sock.close_code().await, Some(4003));
    bot.get("/v1/session").await.expect(401);
    // Its message stays, with its name; it is no longer a member of anything.
    let kept = a.message(&g.id, m.ts).await;
    assert_eq!(kept.text, "I was here");
    assert_eq!(kept.author.as_deref(), Some(id.as_str()));
    assert!(!a.members_of(&g.id).await.contains(&id));
    let frames = quiet_jsons(&mut watcher).await;
    assert!(
        of_kind(&frames, "member_updated")
            .iter()
            .any(|f| f["member"]["id"] == json!(id))
    );
    // Gone from the bot list for the manager; a second delete is not found.
    a.wdelete(&format!("/bots/{id}")).await.expect(404);
}

#[tokio::test]
async fn broadcast_mentions_do_not_count_for_bots_but_do_for_people() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "quiet", Some(&g.id)).await;
    let broadcast = json!({ "content": { "blocks": [{ "type": "paragraph", "inlines": [
        { "type": "broadcast", "scope": "channel" }, { "type": "text", "text": " standup" }] }] } });
    a.post_resp(&g.id, &broadcast).await.expect(201);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let bobs = b
        .counts()
        .await
        .into_iter()
        .find(|c| c.conversation == g.id)
        .unwrap();
    assert_eq!(bobs.mentions, 1);
    let bots = bot
        .counts()
        .await
        .into_iter()
        .find(|c| c.conversation == g.id)
        .unwrap();
    assert_eq!(bots.mentions, 0, "a bot is not counted in @channel");
}

#[tokio::test]
async fn a_bot_cannot_sign_in_interactively_even_with_a_credential() {
    use common::auth::{Browser, GOOD_PASSWORD, auth_req, authorize_path, give_password};
    let srv = start().await;
    let a = srv.client("alice").await;
    make_bot(&a, "nopass").await;
    // Force a password into the store: the sign-in must still refuse the bot.
    give_password(&srv, "nopass", GOOD_PASSWORD);
    let mut b = Browser::new(&srv);
    let p = b.get(&authorize_path(&auth_req())).await;
    let csrf = p.csrf();
    let r = b
        .post(
            "/signin",
            &[
                ("csrf", &csrf),
                ("identifier", "nopass"),
                ("password", GOOD_PASSWORD),
            ],
        )
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
}

#[tokio::test]
async fn a_bot_does_not_see_public_channels_it_is_not_in_when_browsing_or_searching() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let random = a.conversation("random").await;
    let (_id, bot) = full_bot(&srv, &a, "browser", Some(&g.id)).await;
    // A person sees the channel in both listings.
    let joinable = srv
        .client("carol")
        .await
        .wget("/conversations?filter=joinable")
        .await
        .expect(200)
        .json();
    assert!(joinable.to_string().contains(&random.id), "{joinable}");
    let by_bot = bot
        .wget("/conversations?filter=joinable")
        .await
        .expect(200)
        .json();
    assert!(by_bot["items"].as_array().unwrap().is_empty(), "{by_bot}");
    let found = bot
        .wget("/search/conversations?q=random")
        .await
        .expect(200)
        .json();
    let listed = found
        .as_array()
        .cloned()
        .or_else(|| found["items"].as_array().cloned())
        .unwrap_or_default();
    assert!(
        listed.iter().all(|c| c["id"] != json!(random.id)),
        "{found}"
    );
    // A person still finds it.
    let found = a
        .wget("/search/conversations?q=random")
        .await
        .expect(200)
        .json();
    assert!(found.to_string().contains(&random.id), "{found}");
}

#[tokio::test]
async fn a_bot_token_without_scopes_gets_the_reads_and_the_plain_writes() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let id = make_bot(&a, "defaultbot").await;
    let made = a
        .wpost(&format!("/bots/{id}/tokens"), &json!({ "name": "plain" }))
        .await;
    made.expect(201);
    let scopes: Vec<String> = made.json()["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_owned())
        .collect();
    let want = crate::common::sc::owned(&[crate::common::sc::READS, crate::common::sc::WRITES]);
    assert_eq!(scopes, want, "the default scopes are stored");
    // An explicit empty list is still refused.
    a.wpost(
        &format!("/bots/{id}/tokens"),
        &json!({ "name": "none", "scopes": [] }),
    )
    .await
    .expect(400);
}

#[tokio::test]
async fn an_app_sends_a_message_only_one_person_sees_and_nothing_is_stored() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let private = channel(&a, "closed", "private", &[]).await;
    let (bot_id, bot) = full_bot(&srv, &a, "whisper", Some(&g.id)).await;
    add_member(&a, &private, &bot_id).await;
    add_member(&a, &private, &b.user_id).await;
    let (mut bob_ev, mut alice_ev) = (b.live().await, a.live().await);
    let before = a.history(&g.id, "limit=50").await.messages.len();
    let path = format!("/conversations/{}/ephemeral", g.id);
    bot.wpost(&path, &json!({ "user": b.user_id, "text": "just for you" }))
        .await
        .expect(200);
    let got = quiet_jsons(&mut bob_ev).await;
    let e = of_kind(&got, "ephemeral_message");
    assert_eq!(e.len(), 1, "{got:?}");
    assert_eq!(e[0]["text"], "just for you");
    assert_eq!(e[0]["conversation"], json!(g.id));
    assert_eq!(e[0]["bot"], json!(bot_id));
    assert!(of_kind(&quiet_jsons(&mut alice_ev).await, "ephemeral_message").is_empty());
    assert_eq!(a.history(&g.id, "limit=50").await.messages.len(), before);
    // A reconnect replays nothing of it.
    let mut again = b.events(Some(0), None).await;
    let replay = jsons(&mut again, std::time::Duration::from_millis(400)).await;
    assert!(of_kind(&replay, "ephemeral_message").is_empty());
    // Rich content with controls follows the rules of other bot messages.
    bot.wpost(
        &path,
        &json!({ "user": b.user_id, "content": { "blocks": [
            { "type": "paragraph", "inlines": [{ "type": "text", "text": "pick" }] },
            { "type": "actions", "elements": [{ "type": "button", "id": "go", "label": "Go" }] } ] } }),
    )
    .await
    .expect(200);
    bot.wpost(&path, &json!({ "user": b.user_id, "text": " " }))
        .await
        .expect(400);
    bot.wpost(&path, &json!({ "user": b.user_id }))
        .await
        .expect(400);
    // Both must be in the conversation: not a person outside it.
    let closed = format!("/conversations/{private}/ephemeral");
    bot.wpost(&closed, &json!({ "user": c.user_id, "text": "x" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    bot.wpost(&closed, &json!({ "user": b.user_id, "text": "x" }))
        .await
        .expect(200);
    let other = channel(&a, "elsewhere", "channel", &[]).await;
    bot.wpost(
        &format!("/conversations/{other}/ephemeral"),
        &json!({ "user": b.user_id, "text": "x" }),
    )
    .await
    .expect_error(403, ErrorCode::NotMember);
    // A person, a bot without the scope and a message to the bot itself.
    a.wpost(&path, &json!({ "user": b.user_id, "text": "x" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let weak = bot_client(
        &srv,
        &a,
        &bot_id,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    weak.wpost(&path, &json!({ "user": b.user_id, "text": "x" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    bot.wpost(&path, &json!({ "user": bot_id, "text": "x" }))
        .await
        .expect(400);
}

#[tokio::test]
async fn ephemeral_messages_are_rate_limited_per_app_and_per_person() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "chatty", Some(&g.id)).await;
    let path = format!("/conversations/{}/ephemeral", g.id);
    let mut limited = 0;
    for _ in 0..8 {
        let r = bot
            .wpost(&path, &json!({ "user": b.user_id, "text": "x" }))
            .await;
        if r.status == 429 {
            limited += 1;
        } else {
            r.expect(200);
        }
    }
    assert!(limited >= 3, "per person: {limited}");
    // Another person is not affected by that bucket.
    bot.wpost(&path, &json!({ "user": c.user_id, "text": "x" }))
        .await
        .expect(200);
}

#[tokio::test]
async fn a_bot_message_may_carry_a_name_and_an_icon() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "deployer", Some(&g.id)).await;
    let r = bot
        .post_resp(
            &g.id,
            &json!({ "text": "shipped", "display_name": "Release Bot", "icon_emoji": "🚀" }),
        )
        .await;
    r.expect(201);
    let m = r.json();
    // The real bot stays the author; the wire says it is an app.
    assert_eq!(m["author"], bot_id.as_str());
    assert_eq!(m["app_override"]["app"], true);
    assert_eq!(m["app_override"]["display_name"], "Release Bot");
    assert_eq!(m["app_override"]["icon_emoji"], "🚀");
    let ts = m["ts"].as_u64().unwrap();
    let again = raw_message(&a, &g.id, ts).await;
    assert_eq!(again["app_override"], m["app_override"]);
    assert_eq!(again["author"], bot_id.as_str());
    // Only a name is fine too; a plain post has no override.
    let only = bot
        .post_resp(&g.id, &json!({ "text": "n", "display_name": "Alias" }))
        .await;
    only.expect(201);
    assert!(only.json()["app_override"]["icon_emoji"].is_null());
    let plain = bot.post_resp(&g.id, &json!({ "text": "p" })).await;
    plain.expect(201);
    assert!(plain.json().get("app_override").is_none());
    // A person may not.
    a.post_resp(&g.id, &json!({ "text": "x", "display_name": "Mallory" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Text limits like a display name, and a known emoji.
    for bad in [
        json!({ "display_name": "" }),
        json!({ "display_name": "x".repeat(101) }),
        json!({ "display_name": "a\u{7}b" }),
        json!({ "icon_emoji": "rocket" }),
        json!({ "icon_emoji": ":nosuchemoji:" }),
        json!({ "icon_emoji": "" }),
        json!({ "icon_emoji": "🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀" }),
    ] {
        let mut b = json!({ "text": "t" });
        b.as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        let r = bot.post_resp(&g.id, &b).await;
        assert_eq!(r.status, 400, "{bad}: {}", String::from_utf8_lossy(&r.body));
    }
}

#[tokio::test]
async fn a_custom_emoji_is_a_known_icon() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "iconic", Some(&g.id)).await;
    let f = a.upload("parrot.png", "image/png", png(32, 32)).await;
    a.emoji_new(&json!({ "name": "parrot", "file": f.id }))
        .await
        .expect(201);
    let r = bot
        .post_resp(
            &g.id,
            &json!({ "text": "t", "display_name": "P", "icon_emoji": ":parrot:" }),
        )
        .await;
    r.expect(201);
    assert_eq!(r.json()["app_override"]["icon_emoji"], ":parrot:");
}

#[tokio::test]
async fn a_webhook_message_may_carry_a_name_and_an_icon() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let path = hook_path(&a, &g.id).await;
    let hook = a.without_token();
    let r = hook
        .post_json(
            &path,
            &json!({ "text": "built", "display_name": "Builder", "icon_emoji": "🔨" }),
        )
        .await;
    r.expect(201);
    let ts = r.json()["ts"].as_u64().unwrap();
    let m = raw_message(&a, &g.id, ts).await;
    assert_eq!(m["kind"], "webhook");
    assert_eq!(m["app_override"]["app"], true);
    assert_eq!(m["app_override"]["display_name"], "Builder");
    // The webhook itself is still named as created.
    assert_eq!(m["webhook"]["name"], "CI");
    hook.post_json(&path, &json!({ "text": "x", "icon_emoji": "nope" }))
        .await
        .expect(400);
}

#[tokio::test]
async fn the_workspace_may_turn_overrides_off() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    assert_eq!(a.settings().await["app_name_override"], true);
    let (_, bot) = full_bot(&srv, &a, "quiet", Some(&g.id)).await;
    let path = hook_path(&a, &g.id).await;
    a.patch_settings(&json!({ "app_name_override": false }))
        .await
        .expect(200);
    assert_eq!(a.settings().await["app_name_override"], false);
    let e = bot
        .post_resp(&g.id, &json!({ "text": "x", "display_name": "N" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "app_name_override");
    a.without_token()
        .post_json(&path, &json!({ "text": "x", "display_name": "N" }))
        .await
        .expect(403);
    // Plain posts are unaffected.
    bot.post_resp(&g.id, &json!({ "text": "x" }))
        .await
        .expect(201);
    a.patch_settings(&json!({ "app_name_override": true }))
        .await
        .expect(200);
    bot.post_resp(&g.id, &json!({ "text": "x", "display_name": "N" }))
        .await
        .expect(201);
}

#[tokio::test]
async fn an_app_attaches_metadata_apps_read_it_people_do_not() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "builder", Some(&g.id)).await;
    let r = bot
        .post_resp(&g.id, &json!({ "text": "built", "metadata": meta() }))
        .await;
    r.expect(201);
    assert_eq!(r.json()["metadata"], meta());
    let ts = r.json()["ts"].as_u64().unwrap();
    // The app reads it back from the message and from history.
    let one = bot
        .wget(&format!("/conversations/{}/messages/{ts}", g.id))
        .await
        .json();
    assert_eq!(one["metadata"], meta());
    let page = bot
        .wget(&format!("/conversations/{}/messages?limit=5", g.id))
        .await
        .json();
    assert_eq!(page["messages"][0]["metadata"], meta());
    // People never get it.
    for c in [&a, &b] {
        let one = c
            .wget(&format!("/conversations/{}/messages/{ts}", g.id))
            .await
            .json();
        assert!(one.get("metadata").is_none(), "{one}");
    }
    // A message without metadata has none.
    let plain = bot
        .post_resp(&g.id, &json!({ "text": "plain" }))
        .await
        .json();
    assert!(plain.get("metadata").is_none());
}

#[tokio::test]
async fn metadata_is_for_apps_and_bounded() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "builder", Some(&g.id)).await;
    a.post_resp(&g.id, &json!({ "text": "x", "metadata": meta() }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let big = json!({ "event_type": "x", "payload": { "k": "v".repeat(8192) } });
    let edge = |n: usize| {
        let overhead = serde_json::to_string(&json!({ "k": "" })).unwrap().len();
        json!({ "event_type": "x", "payload": { "k": "v".repeat(8192 - overhead - n) } })
    };
    for bad in [
        big,
        json!({ "event_type": "", "payload": {} }),
        json!({ "event_type": "Has Space", "payload": {} }),
        json!({ "event_type": "x".repeat(65), "payload": {} }),
        json!({ "event_type": "x", "payload": [1] }),
        json!({ "event_type": "x" }),
        json!({ "event_type": "x", "payload": {}, "extra": 1 }),
        json!("text"),
    ] {
        let r = bot
            .post_resp(&g.id, &json!({ "text": "m", "metadata": bad }))
            .await;
        assert_eq!(r.status, 400, "{bad}");
    }
    bot.post_resp(&g.id, &json!({ "text": "m", "metadata": edge(0) }))
        .await
        .expect(201);
}

#[tokio::test]
async fn metadata_is_delivered_in_events() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, poster) = full_bot(&srv, &a, "builder", Some(&g.id)).await;
    let (_, hear) = full_bot(&srv, &a, "listener", Some(&g.id)).await;
    hear.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/in"), "include_bots": true,
                 "events": ["message_posted", "message_metadata_posted"] }),
    )
    .await
    .expect(201);
    poster
        .post_resp(&g.id, &json!({ "text": "built", "metadata": meta() }))
        .await
        .expect(201);
    poster
        .post_resp(&g.id, &json!({ "text": "no meta" }))
        .await
        .expect(201);
    let hits = until_some(|| async {
        let h: Vec<Value> = rx
            .deliveries()
            .iter()
            .map(|h| h.json())
            .filter(|j| j["type"] != "url_verification")
            .collect();
        (h.len() >= 3).then_some(h)
    })
    .await;
    let posted: Vec<&Value> = hits
        .iter()
        .filter(|j| j["type"] == "message_posted")
        .collect();
    assert_eq!(posted.len(), 2);
    assert!(
        posted
            .iter()
            .any(|j| j["data"]["message"]["metadata"] == meta())
    );
    let derived: Vec<&Value> = hits
        .iter()
        .filter(|j| j["type"] == "message_metadata_posted")
        .collect();
    assert_eq!(derived.len(), 1, "{hits:?}");
    assert_eq!(derived[0]["data"]["event_type"], "deploy.finished");
    assert_eq!(derived[0]["data"]["payload"]["build"], 42);
    assert_eq!(derived[0]["data"]["conversation"], g.id.as_str());
}

/// Bob (a member allowed to create bots) owns a bot with a full token.
async fn bobs_bot(srv: &TestServer, a: &Client, b: &Client) -> (String, Client) {
    a.set_perm("create_bots", "members").await;
    let id = make_bot(b, "bobbot").await;
    let c = bot_client(
        srv,
        b,
        &id,
        &crate::common::sc::of(&[
            crate::common::sc::READS,
            crate::common::sc::WRITES,
            &["commands"],
            &["subscriptions"],
        ]),
    )
    .await;
    (id, c)
}

#[tokio::test]
async fn bots_stop_when_their_owner_is_deactivated_and_an_admin_can_take_them_over() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (id, bot) = bobs_bot(&srv, &a, &b).await;
    bot.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/in"), "events": ["message_posted"] }),
    )
    .await
    .expect(201);
    bot.get("/v1/session").await.expect(200);
    let mut ev = bot.live().await;

    a.patch_member(&uid(&srv, "bob"), &json!({ "deactivated": true }))
        .await
        .expect(200);

    assert_eq!(bot.get("/v1/session").await.status, 401, "token is dead");
    assert!(ev.close_code().await.is_some(), "socket closed");
    assert_eq!(
        sql_one(&srv, "SELECT state FROM subscriptions"),
        "disabled",
        "subscription disabled"
    );
    let got = a.wget(&format!("/bots/{id}")).await.expect(200).json();
    assert_eq!(got["deactivated"], true);

    let r = a.wpost(&format!("/bots/{id}/takeover"), &json!({})).await;
    r.expect(200);
    assert_eq!(r.json()["owner"], json!(a.user_id));
    assert_eq!(r.json()["deactivated"], false);
    assert_eq!(
        bot.get("/v1/session").await.status,
        401,
        "old tokens stay dead"
    );
}

#[tokio::test]
async fn bots_stop_when_their_owner_is_removed_from_the_workspace() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (_, bot) = bobs_bot(&srv, &a, &b).await;
    bot.get("/v1/session").await.expect(200);
    a.wdelete(&format!("/admin/members/{}", b.user_id))
        .await
        .expect(204);
    assert_eq!(bot.get("/v1/session").await.status, 401);
}

#[tokio::test]
async fn an_admin_cannot_mint_tokens_or_subscriptions_for_another_persons_bot() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let srv = start_with(allow_receiver(&rx)).await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (id, bot) = bobs_bot(&srv, &a, &b).await;
    let tok = b
        .wget(&format!("/bots/{id}/tokens"))
        .await
        .expect(200)
        .json()["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let sub = bot
        .wpost(
            "/subscriptions",
            &json!({ "url": rx.url("/in"), "events": ["message_posted"] }),
        )
        .await;
    sub.expect(201);
    let sid = sub.json()["id"].as_str().unwrap().to_owned();

    a.wpost(
        &format!("/bots/{id}/tokens"),
        &json!({ "name": "x", "scopes": crate::common::sc::of(&[crate::common::sc::READS]) }),
    )
    .await
    .expect(403);
    a.wpost(&format!("/bots/{id}/tokens/{tok}/rotate"), &json!({}))
        .await
        .expect(403);
    a.wpost(
        "/subscriptions",
        &json!({ "bot": id, "url": rx.url("/in2"), "events": ["message_posted"] }),
    )
    .await
    .expect(403);
    a.wpost(&format!("/subscriptions/{sid}/rotate"), &json!({}))
        .await
        .expect(403);
    // Revoking, disabling and deactivating stay with admins.
    a.wdelete(&format!("/bots/{id}/tokens/{tok}"))
        .await
        .expect(204);
    a.wdelete(&format!("/subscriptions/{sid}"))
        .await
        .expect(204);
}

#[tokio::test]
async fn taking_a_bot_over_removes_it_from_private_conversations_the_new_owner_is_not_in() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (id, _) = bobs_bot(&srv, &a, &b).await;
    let secret = b.create_channel("secret", "private", &[&id]).await;
    let open = b.create_channel("openish", "channel", &[&id]).await;
    assert!(b.members_of(&secret.id).await.contains(&id));
    a.wpost(&format!("/bots/{id}/takeover"), &json!({}))
        .await
        .expect(200);
    assert!(!b.members_of(&secret.id).await.contains(&id));
    assert!(b.members_of(&open.id).await.contains(&id), "public stays");
}

#[tokio::test]
async fn an_automatic_reply_is_a_real_post_with_mentions_and_search() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    a.wpost(
        "/auto-replies",
        &json!({ "phrase": "wifi", "reply": "ask zebrafish" }),
    )
    .await
    .expect(201);
    b.post(&g.id, "what is the wifi").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let hits = b.hit_texts("zebrafish").await;
    assert!(hits.iter().any(|t| t.contains("ask zebrafish")), "{hits:?}");
}

#[tokio::test]
async fn bots_are_listed_per_workspace() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let w2 = new_ws(&a, "W2").await;
    for c in [&a, &w2] {
        c.post_json(
            &c.wpath("/bots"),
            &json!({ "handle": format!("bot{}", if c.ws == a.ws { "a" } else { "b" }), "display_name": "B" }),
        )
        .await
        .expect(201);
    }
    let st = srv.storage();
    let all = sql(&*st).bots_owned_by(&a.user_id, None).unwrap();
    let one = sql(&*st).bots_owned_by(&a.user_id, Some(&w2.ws)).unwrap();
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(one.len(), 1, "{one:?}");
}

#[tokio::test]
async fn a_name_override_may_not_copy_a_member_or_claim_authority() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "announcer", Some(&g.id)).await;
    for name in [
        "alice",
        "  ALICE ",
        "bob",
        "Admin",
        "system",
        "OWNER",
        "Parla",
        "Administrator",
    ] {
        let r = bot
            .post_resp(&g.id, &json!({ "text": "x", "display_name": name }))
            .await;
        assert_eq!(
            r.status,
            400,
            "{name}: {}",
            String::from_utf8_lossy(&r.body)
        );
    }
    bot.post_resp(
        &g.id,
        &json!({ "text": "x", "display_name": "Release Bot" }),
    )
    .await
    .expect(201);
    // The app's own name is its own.
    bot.post_resp(&g.id, &json!({ "text": "x", "display_name": "announcer" }))
        .await
        .expect(201);
}
