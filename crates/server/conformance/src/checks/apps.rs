//! Apps and bots: named token scopes (P5.3.1), webhook posts in a thread
//! (P5.5.2), event subscriptions (P9.9.6), blocks, names and icons of app
//! messages (P9.9.8) and user tokens of apps (P9.13a).

use serde_json::{Value, json};

use crate::ctx::Ctx;
use crate::{Check, Res, chk, ensure, skip};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P9.13a-app-user-tokens",
        Must,
        Some("app_user_tokens"),
        2,
        "an app registers documented user scopes, an admin approves it, a member lists their grants",
        app_user_tokens
    );
    chk!(
        v,
        "P9.9.6-more-app-events",
        Must,
        Some("more_app_events"),
        1,
        "user_group_changed, conversation_topic_changed, user_status_changed and conversation_deleted are known event types",
        more_app_events
    );
    chk!(
        v,
        "P5.3.1-named-scopes",
        Must,
        Some("named_scopes"),
        1,
        "a bot token holds the named scopes asked for (an unknown name is 400), a call without its scope is 403 naming it, and PATCH of the bot removes scopes but never adds them",
        named_scopes
    );
    chk!(
        v,
        "P9.9.8-app-message-blocks",
        Must,
        Some("app_message_blocks"),
        1,
        "a bot posts section, context and image-by-address blocks and a name and icon of its own; a person may not; a bad image address is 400",
        app_message_blocks
    );
    chk!(
        v,
        "P5.5.2-webhook-thread-root",
        Must,
        Some("app_message_blocks"),
        1,
        "a webhook post may carry thread_root and lands in that thread; an unknown root is 404",
        webhook_thread_root
    );
}

async fn app_user_tokens(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin, so may not register apps");
    }
    let body = |scopes: Value| {
        json!({"name": c.uniq("app"), "redirect_uris": ["https://app.example.org/cb"],
               "scopes": [], "user_scopes": scopes})
    };
    let bad = c
        .post(0, &c.w("/integrations/clients"), body(json!(["admin"])))
        .await?;
    ensure!(
        bad.status == 400,
        "an undocumented scope answered {}",
        bad.status
    );
    let made = c
        .post(
            0,
            &c.w("/integrations/clients"),
            body(json!(["status_write", "post_as_user"])),
        )
        .await?
        .ok(201)?;
    let id = made["id"].as_str().unwrap_or("").to_owned();
    let res = app_user_tokens_inner(c, &id, &made).await;
    let _ = c
        .delete(0, &c.w(&format!("/integrations/clients/{id}")))
        .await;
    res
}

async fn app_user_tokens_inner(c: &Ctx, id: &str, made: &Value) -> Res {
    ensure!(
        made["user_scopes"] == json!(["status_write", "post_as_user"]),
        "user_scopes: {made}"
    );
    let p = c
        .put(
            0,
            &c.w(&format!("/integrations/clients/{id}/approval")),
            json!({"approved": true}),
        )
        .await?
        .ok(200)?;
    ensure!(p["approved"] == true, "approval: {p}");
    let mine = c.get(0, "/v1/me/app-grants").await?.ok(200)?;
    ensure!(mine["items"].is_array(), "grants: {mine}");
    let all = c.get(0, &c.w("/app-grants")).await?.ok(200)?;
    ensure!(all["items"].is_array(), "workspace grants: {all}");
    Ok(())
}

async fn more_app_events(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin, so cannot create a bot");
    }
    let bot = c
        .post(
            0,
            &c.w("/bots"),
            json!({"handle": c.uniq("evbot"), "display_name": "events"}),
        )
        .await?
        .ok(201)?;
    let bot_id = bot["id"].as_str().unwrap_or("").to_owned();
    let res = more_app_events_inner(c, &bot_id).await;
    let _ = c.delete(0, &c.w(&format!("/bots/{bot_id}"))).await;
    res
}

async fn more_app_events_inner(c: &Ctx, bot: &str) -> Res {
    let t = c
        .post(
            0,
            &c.w(&format!("/bots/{bot}/tokens")),
            json!({"name": "conf", "scopes": ([&super::BOT_SCOPES[..], &["subscriptions"][..]].concat())}),
        )
        .await?
        .ok(201)?;
    let token = t["token"].as_str().unwrap_or("").to_owned();
    let path = c.w("/subscriptions");
    let post = |events: Value| {
        let (token, path) = (token.clone(), path.clone());
        async move {
            c.send_token(
                &token,
                "POST",
                &path,
                Some(json!({"url": "https://127.0.0.1:9/unreachable", "events": events})),
            )
            .await
        }
    };
    // An event type nobody defined is refused for the events themselves ...
    let r = post(json!(["conversation_deleted", "no_such_event"])).await?;
    ensure!(r.status == 400, "an unknown type answered {}", r.status);
    ensure!(
        r.json()["error"]["detail"]["field"] == "events",
        "the error is not about the events: {}",
        r.text()
    );
    // ... while the new ones pass that check (the address then fails).
    let r = post(json!([
        "user_group_changed",
        "conversation_topic_changed",
        "user_status_changed",
        "conversation_deleted"
    ]))
    .await?;
    ensure!(
        r.status != 400 || r.json()["error"]["detail"]["field"] != "events",
        "a new event type is not known: {}",
        r.text()
    );
    Ok(())
}

async fn app_message_blocks(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin, so cannot create a bot");
    }
    let conv = c.channel(0, "channel", &[]).await?;
    let bot = c
        .post(
            0,
            &c.w("/bots"),
            json!({"handle": c.uniq("blkbot"), "display_name": "blocks"}),
        )
        .await?
        .ok(201)?;
    let bot_id = bot["id"].as_str().unwrap_or("").to_owned();
    let res = app_message_blocks_inner(c, &bot_id, &conv).await;
    let _ = c.delete(0, &c.w(&format!("/bots/{bot_id}"))).await;
    res
}

async fn app_message_blocks_inner(c: &Ctx, bot: &str, conv: &str) -> Res {
    c.post(
        0,
        &c.w(&format!("/conversations/{conv}/members")),
        json!({"user_ids": [bot]}),
    )
    .await?
    .ok(200)?;
    let t = c
        .post(
            0,
            &c.w(&format!("/bots/{bot}/tokens")),
            json!({"name": "conf", "scopes": super::BOT_SCOPES}),
        )
        .await?
        .ok(201)?;
    let token = t["token"].as_str().unwrap_or("").to_owned();
    let path = c.w(&format!("/conversations/{conv}/messages"));
    let blocks = json!([
        {"type": "paragraph", "inlines": [{"type": "text", "text": "report"}]},
        {"type": "section", "text": "Deploy done", "fields": [{"text": "Env: prod"}]},
        {"type": "context", "elements": [{"type": "text", "text": "by CI"}]},
        {"type": "image", "url": "https://img.example.org/chart.png", "alt": "chart"}
    ]);
    let post = |body: Value| {
        let (token, path) = (token.clone(), path.clone());
        async move { c.send_token(&token, "POST", &path, Some(body)).await }
    };
    let r = post(json!({"text": "report", "content": {"blocks": blocks.clone()}, "display_name": "Release Bot", "icon_emoji": "\u{1F680}"})).await?;
    let m = r.ok(201)?;
    ensure!(
        m["content"]["blocks"][1]["type"] == "section"
            && m["content"]["blocks"][3]["url"] == "https://img.example.org/chart.png",
        "the blocks did not come back: {m}"
    );
    ensure!(
        m["author"] == bot && m["app_override"]["app"] == true,
        "the author is not the bot or the message is not marked as an app's: {m}"
    );
    ensure!(
        m["app_override"]["display_name"] == "Release Bot",
        "the name did not come back: {m}"
    );
    for bad in [
        json!({"type": "image", "url": "javascript:alert(1)"}),
        json!({"type": "section"}),
        json!({"type": "context", "elements": []}),
    ] {
        let r = post(json!({"text": "x", "content": {"blocks": [bad.clone()]}})).await?;
        ensure!(r.status == 400, "{bad} answered {}", r.status);
    }
    let r = post(json!({"text": "x", "icon_emoji": "not an emoji"})).await?;
    ensure!(r.status == 400, "a bad icon answered {}", r.status);
    // A person may post neither the blocks nor a name of their own.
    let r = c
        .post(
            0,
            &path,
            json!({"text": "x", "content": {"blocks": blocks}}),
        )
        .await?;
    ensure!(r.status == 403, "a person's blocks answered {}", r.status);
    let r = c
        .post(0, &path, json!({"text": "x", "display_name": "Mallory"}))
        .await?;
    ensure!(r.status == 403, "a person's name answered {}", r.status);
    Ok(())
}

async fn webhook_thread_root(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let root = c.say(0, &conv, "root").await?;
    let hook = c
        .post(
            0,
            &c.w("/webhooks"),
            json!({"conversation": conv, "name": "conf"}),
        )
        .await?;
    if hook.status == 403 {
        skip!("user 0 may not create webhooks");
    }
    let hook = hook.ok(201)?;
    let id = hook["id"].as_str().unwrap_or("").to_owned();
    let res = async {
        let url = hook["url"].as_str().unwrap_or("");
        let path = url.strip_prefix(c.api.as_str()).unwrap_or(url).to_owned();
        let r = c
            .send(
                None,
                "POST",
                &path,
                Some(json!({"text": "in thread", "thread_root": root["ts"]})),
            )
            .await?
            .ok(201)?;
        let m = c
            .get(
                0,
                &c.w(&format!("/conversations/{conv}/messages/{}", r["ts"])),
            )
            .await?
            .ok(200)?;
        ensure!(
            m["thread_root"] == root["ts"],
            "the post is not in the thread: {m}"
        );
        let r = c
            .send(
                None,
                "POST",
                &path,
                Some(json!({"text": "x", "thread_root": 1})),
            )
            .await?;
        ensure!(r.status == 404, "an unknown root answered {}", r.status);
        Ok(())
    }
    .await;
    let _ = c.delete(0, &c.w(&format!("/webhooks/{id}"))).await;
    res
}

async fn named_scopes(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin, so cannot create a bot");
    }
    let bot = c
        .post(
            0,
            &c.w("/bots"),
            json!({"handle": c.uniq("scopebot"), "display_name": "scopes"}),
        )
        .await?
        .ok(201)?;
    let bot_id = bot["id"].as_str().unwrap_or("").to_owned();
    let res = named_scopes_inner(c, &bot_id).await;
    let _ = c.delete(0, &c.w(&format!("/bots/{bot_id}"))).await;
    res
}

async fn named_scopes_inner(c: &Ctx, bot: &str) -> Res {
    // The coarse names of earlier drafts are not scopes.
    for old in ["read", "write", "files", "chat"] {
        let r = c
            .post(
                0,
                &c.w(&format!("/bots/{bot}/tokens")),
                json!({"name": "conf", "scopes": [old]}),
            )
            .await?;
        ensure!(r.status == 400, "`{old}` as a scope answered {}", r.status);
    }
    let t = c
        .post(
            0,
            &c.w(&format!("/bots/{bot}/tokens")),
            json!({"name": "conf", "scopes": ["users_read", "history_read"]}),
        )
        .await?
        .ok(201)?;
    let held: Vec<&str> = t["scopes"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    ensure!(
        held == ["history_read", "users_read"],
        "the token does not hold exactly the named scopes asked for: {held:?}"
    );
    let token = t["token"].as_str().unwrap_or("").to_owned();
    let path = c.w("/user-groups");
    let r = c
        .send_token(
            &token,
            "POST",
            &path,
            Some(json!({"handle": "x", "name": "x"})),
        )
        .await?;
    ensure!(
        r.status == 403,
        "a write without its scope answered {}",
        r.status
    );
    ensure!(
        r.json()["error"]["detail"]["scope"] == "usergroups_write",
        "the refusal does not name the scope: {}",
        r.json()
    );
    let r = c.send_token(&token, "GET", &c.w("/members"), None).await?;
    ensure!(
        r.status == 200,
        "a read with its scope answered {}",
        r.status
    );
    let bp = c.w(&format!("/bots/{bot}"));
    let r = c
        .patch(0, &bp, json!({"scopes": ["history_read", "chat_write"]}))
        .await?;
    ensure!(r.status == 400, "adding a scope answered {}", r.status);
    c.patch(0, &bp, json!({"scopes": ["history_read"]}))
        .await?
        .ok(200)?;
    let r = c.send_token(&token, "GET", &c.w("/members"), None).await?;
    ensure!(
        r.status == 403,
        "a narrowed token still read members: {}",
        r.status
    );
    Ok(())
}
