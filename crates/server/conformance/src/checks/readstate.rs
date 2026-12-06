//! P8.5 read state and P8.7 mentions.

use serde_json::{Value, json};

use super::messages::mpath;
use crate::ctx::{Ctx, ts_of};
use crate::{Check, Res, chk, ensure, skip};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P8.5-unread",
        Must,
        None,
        2,
        "another member's post makes the conversation unread; reading clears it",
        unread
    );
    chk!(
        v,
        "P8.5-read-marker-event",
        Must,
        None,
        2,
        "read_marker reaches the user's own sockets only, with unread and mentions",
        marker_event
    );
    chk!(
        v,
        "P8.5-mark-unread",
        Must,
        None,
        2,
        "a marker can move backwards",
        mark_unread
    );
    chk!(
        v,
        "P8.5-clamp",
        Must,
        None,
        1,
        "a marker past the newest message is clamped",
        clamp
    );
    chk!(
        v,
        "P8.5-own-post-caught-up",
        Must,
        None,
        2,
        "the poster's own post keeps them caught up",
        own_post
    );
    chk!(
        v,
        "P8.5-reply-not-unread",
        Must,
        Some("threads"),
        2,
        "a thread reply that is not broadcast leaves the conversation read",
        reply_not_unread
    );
    chk!(
        v,
        "P8.5-counts",
        Must,
        None,
        2,
        "GET /counts lists every conversation with its read state",
        counts
    );
    chk!(
        v,
        "P8.7-mention-user",
        Must,
        None,
        2,
        "a user inline counts as a mention and sends mentions_changed to that user only",
        mention_user
    );
    chk!(
        v,
        "P8.7-mention-lifecycle",
        Must,
        None,
        2,
        "edits, deletes and read markers keep mentions equal to the unread mentioning messages",
        mention_lifecycle
    );
    chk!(
        v,
        "P8.7-mention-not-author",
        Must,
        None,
        1,
        "the author is never mentioned by their own message",
        mention_self
    );
    chk!(
        v,
        "P8.7-mention-no-join",
        Must,
        None,
        3,
        "a mention does not add anyone to the conversation",
        mention_no_join
    );
    chk!(
        v,
        "P8.7-broadcast-channel",
        Must,
        None,
        3,
        "a channel broadcast mentions every other member",
        broadcast_channel
    );
    chk!(
        v,
        "P8.7-everyone-only-general",
        Must,
        None,
        1,
        "an everyone mention outside the general channel is 400",
        everyone
    );
}

fn mention(u: &str, text: &str) -> Value {
    json!({"content": {"blocks": [{"type": "paragraph", "inlines": [
        {"type": "user", "id": u}, {"type": "text", "text": text}]}]}})
}

async fn unread(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let m = c.say(0, &conv, "new").await?;
    let x = c.conv(1, &conv).await?;
    ensure!(x["unread"] == true && x["latest"] == m["ts"], "unread {x}");
    let r = c
        .post(
            1,
            &c.w(&format!("/conversations/{conv}/read")),
            json!({"ts": m["ts"]}),
        )
        .await?;
    ensure!(r.status / 100 == 2, "read answered {}", r.status);
    let x = c.conv(1, &conv).await?;
    ensure!(
        x["unread"] == false && x["last_read"] == m["ts"],
        "after read {x}"
    );
    Ok(())
}

async fn marker_event(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let m = c.say(0, &conv, "new").await?;
    let mut other_device = c.live(1).await?;
    let mut author = c.live(0).await?;
    c.post(
        1,
        &c.w(&format!("/conversations/{conv}/read")),
        json!({"ts": m["ts"]}),
    )
    .await?;
    let e = other_device
        .wait_ty("read_marker", |f| f["conversation"] == conv.as_str())
        .await?;
    ensure!(
        e["ts"] == m["ts"] && e["unread"] == false && e["mentions"] == 0,
        "event {e}"
    );
    let s = c.say(1, &conv, "sentinel").await?;
    author.wait_posted(ts_of(&s)).await?;
    ensure!(
        !author.seen.iter().any(|f| f["type"] == "read_marker"),
        "another user's read marker was delivered"
    );
    Ok(())
}

async fn mark_unread(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let a = c.say(0, &conv, "a").await?;
    let b = c.say(0, &conv, "b").await?;
    let p = c.w(&format!("/conversations/{conv}/read"));
    c.post(1, &p, json!({"ts": b["ts"]})).await?;
    ensure!(c.conv(1, &conv).await?["unread"] == false, "not read");
    c.post(1, &p, json!({"ts": a["ts"]})).await?;
    let x = c.conv(1, &conv).await?;
    ensure!(
        x["unread"] == true && x["last_read"] == a["ts"],
        "mark unread {x}"
    );
    Ok(())
}

async fn clamp(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let m = c.say(0, &conv, "a").await?;
    let r = c
        .post(
            0,
            &c.w(&format!("/conversations/{conv}/read")),
            json!({"ts": ts_of(&m) + 1_000_000_000}),
        )
        .await?;
    ensure!(r.status / 100 == 2, "read answered {}", r.status);
    let x = c.conv(0, &conv).await?;
    ensure!(
        x["last_read"].as_u64().unwrap_or(0) <= ts_of(&m),
        "marker {} past latest {}",
        x["last_read"],
        m["ts"]
    );
    Ok(())
}

async fn own_post(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let m = c.say(0, &conv, "mine").await?;
    let x = c.conv(0, &conv).await?;
    ensure!(
        x["unread"] == false,
        "own post is unread for the author: {x}"
    );
    ensure!(
        x["last_read"] == m["ts"],
        "the author's marker did not follow their post: {x}"
    );
    Ok(())
}

async fn reply_not_unread(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let root = c.say(0, &conv, "root").await?;
    c.post(
        1,
        &c.w(&format!("/conversations/{conv}/read")),
        json!({"ts": root["ts"]}),
    )
    .await?;
    c.post_body(
        0,
        &conv,
        json!({"text": "reply", "thread_root": root["ts"]}),
    )
    .await?
    .ok(201)?;
    let x = c.conv(1, &conv).await?;
    ensure!(
        x["unread"] == false && x["latest"] == root["ts"],
        "reply moved the conversation state {x}"
    );
    Ok(())
}

async fn counts(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let m = c.say(0, &conv, "x").await?;
    let j = c.get(1, &c.w("/counts")).await?.ok(200)?;
    let item = j
        .as_array()
        .and_then(|a| a.iter().find(|i| i["conversation"] == conv.as_str()));
    ensure!(
        item.is_some_and(|i| i["latest"] == m["ts"]
            && i["unread"] == true
            && i["mentions"] == 0
            && i["last_read"].is_u64()),
        "counts entry {item:?}"
    );
    Ok(())
}

async fn mention_user(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let mut sb = c.live(1).await?;
    let mut sa = c.live(0).await?;
    let m = c
        .post_body(0, &conv, mention(c.uid(1), " hi"))
        .await?
        .ok(201)?;
    let e = sb
        .wait_ty("mentions_changed", |f| f["conversation"] == conv.as_str())
        .await?;
    ensure!(e["mentions"] == 1 && e["ts"] == m["ts"], "event {e}");
    ensure!(
        c.conv(1, &conv).await?["mentions"] == 1,
        "mention count of the target"
    );
    ensure!(
        c.conv(0, &conv).await?["mentions"] == 0,
        "the author has a mention"
    );
    let s = c.say(1, &conv, "sentinel").await?;
    sa.wait_posted(ts_of(&s)).await?;
    ensure!(
        !sa.seen.iter().any(|f| f["type"] == "mentions_changed"),
        "mentions_changed went to the author"
    );
    Ok(())
}

async fn mention_lifecycle(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let m1 = c
        .post_body(0, &conv, mention(c.uid(1), " one"))
        .await?
        .ok(201)?;
    let m2 = c
        .post_body(0, &conv, mention(c.uid(1), " two"))
        .await?
        .ok(201)?;
    ensure!(
        c.conv(1, &conv).await?["mentions"] == 2,
        "two mentions expected"
    );
    c.patch(
        0,
        &mpath(c, &conv, ts_of(&m2)),
        json!({"text": "no mention now"}),
    )
    .await?
    .ok(200)?;
    ensure!(
        c.conv(1, &conv).await?["mentions"] == 1,
        "an edit that removes a mention did not lower the count"
    );
    c.patch(0, &mpath(c, &conv, ts_of(&m2)), mention(c.uid(1), " again"))
        .await?
        .ok(200)?;
    ensure!(
        c.conv(1, &conv).await?["mentions"] == 2,
        "an edit that adds a mention did not raise the count"
    );
    c.delete(0, &mpath(c, &conv, ts_of(&m2))).await?;
    ensure!(
        c.conv(1, &conv).await?["mentions"] == 1,
        "a delete did not lower the count"
    );
    c.post(
        1,
        &c.w(&format!("/conversations/{conv}/read")),
        json!({"ts": m1["ts"]}),
    )
    .await?;
    let x = c.conv(1, &conv).await?;
    ensure!(x["mentions"] == 0, "reading did not clear mentions: {x}");
    // Marking unread brings the mention back.
    c.post(
        1,
        &c.w(&format!("/conversations/{conv}/read")),
        json!({"ts": ts_of(&m1) - 1}),
    )
    .await?;
    ensure!(
        c.conv(1, &conv).await?["mentions"] == 1,
        "mark unread did not recompute mentions"
    );
    Ok(())
}

async fn mention_self(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    c.post_body(0, &conv, mention(c.uid(0), " me"))
        .await?
        .ok(201)?;
    ensure!(
        c.conv(0, &conv).await?["mentions"] == 0,
        "self mention counted"
    );
    Ok(())
}

async fn mention_no_join(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    c.post_body(0, &conv, mention(c.uid(2), " you"))
        .await?
        .ok(201)?;
    let b = c.get(2, &c.w("/bootstrap")).await?.ok(200)?;
    ensure!(
        !b["conversations"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|x| x["id"] == conv.as_str()),
        "a mention added the user to the conversation"
    );
    Ok(())
}

async fn broadcast_channel(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1, 2]).await?;
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    if b["policies"]["can"]["use_broadcast"] == false {
        skip!("broadcast mentions are not allowed for this user");
    }
    let body = json!({"content": {"blocks": [{"type": "paragraph", "inlines": [
        {"type": "broadcast", "scope": "channel"}, {"type": "text", "text": " all"}]}]}});
    c.post_body(0, &conv, body).await?.ok(201)?;
    for u in [1, 2] {
        ensure!(
            c.conv(u, &conv).await?["mentions"] == 1,
            "member {u} was not mentioned"
        );
    }
    ensure!(
        c.conv(0, &conv).await?["mentions"] == 0,
        "the author was mentioned"
    );
    Ok(())
}

async fn everyone(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    if b["policies"]["can"]["use_broadcast"] == false {
        skip!("broadcast mentions are not allowed for this user");
    }
    let body = json!({"content": {"blocks": [{"type": "paragraph", "inlines": [
        {"type": "broadcast", "scope": "everyone"}]}]}});
    let r = c.post_body(0, &conv, body).await?;
    ensure!(
        r.status == 400,
        "everyone in an ordinary channel answered {}",
        r.status
    );
    Ok(())
}
