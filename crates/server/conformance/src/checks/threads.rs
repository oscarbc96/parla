//! P8.4 threads.

use serde_json::json;

use super::messages::mpath;
use crate::ctx::{Ctx, ts_of};
use crate::{Check, Res, chk, ensure};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P8.4-reply",
        Must,
        Some("threads"),
        2,
        "a reply updates the root and sends thread_updated",
        reply
    );
    chk!(
        v,
        "P8.4-top-level-view",
        Must,
        Some("threads"),
        1,
        "replies are not in the top-level history unless broadcast",
        top_level
    );
    chk!(
        v,
        "P8.4-thread-listing",
        Must,
        Some("threads"),
        1,
        "GET thread: root first, replies oldest first, after pages",
        listing
    );
    chk!(
        v,
        "P8.4-reply-to-reply",
        Must,
        Some("threads"),
        1,
        "a reply to a reply attaches to the root",
        reply_to_reply
    );
    chk!(
        v,
        "P8.4-bad-root",
        Must,
        Some("threads"),
        1,
        "an unknown root is 404; broadcast without a root is 400",
        bad_root
    );
    chk!(
        v,
        "P8.4-reply-users",
        Must,
        Some("threads"),
        3,
        "reply_users holds recent distinct authors, newest first",
        reply_users
    );
    chk!(
        v,
        "P8.4-tombstone",
        Must,
        Some("threads"),
        1,
        "a deleted root with replies is a tombstone; the last reply removes it",
        tombstone
    );
    chk!(
        v,
        "P8.4-follow",
        Must,
        Some("thread_inbox"),
        2,
        "following, the inbox and thread_inbox_changed",
        follow
    );
    chk!(
        v,
        "P8.4-thread-read",
        Must,
        Some("threads"),
        2,
        "thread read moves the user's marker and sends thread_read_marker",
        thread_read
    );
}

fn tpath(c: &Ctx, conv: &str, root: u64, rest: &str) -> String {
    c.w(&format!("/conversations/{conv}/threads/{root}{rest}"))
}

async fn reply(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let root = ts_of(&c.say(0, &conv, "root").await?);
    let mut s = c.live(0).await?;
    let r = c
        .post_body(1, &conv, json!({"text": "reply", "thread_root": root}))
        .await?
        .ok(201)?;
    ensure!(
        r["thread_root"] == root,
        "thread_root of the reply {}",
        r["thread_root"]
    );
    let e = s
        .wait_ty("thread_updated", |f| f["root_ts"] == root)
        .await?;
    ensure!(
        e["conversation"] == conv.as_str() && e["reply_count"] == 1,
        "event {e}"
    );
    ensure!(
        e["latest_reply"] == r["ts"],
        "latest_reply {}",
        e["latest_reply"]
    );
    ensure!(
        e["reply_users"] == json!([c.uid(1)]),
        "reply_users {}",
        e["reply_users"]
    );
    let g = c.get(0, &mpath(c, &conv, root)).await?.ok(200)?;
    ensure!(
        g["reply_count"] == 1 && g["latest_reply"] == r["ts"],
        "root counts {g}"
    );
    Ok(())
}

async fn top_level(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let root = ts_of(&c.say(0, &conv, "root").await?);
    let quiet = ts_of(
        &c.post_body(0, &conv, json!({"text": "quiet", "thread_root": root}))
            .await?
            .ok(201)?,
    );
    let loud = ts_of(
        &c.post_body(
            0,
            &conv,
            json!({"text": "loud", "thread_root": root, "broadcast": true}),
        )
        .await?
        .ok(201)?,
    );
    let h = c.history(0, &conv, "").await?;
    let got: Vec<u64> = h["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ts_of)
        .collect();
    ensure!(
        got.contains(&loud) && !got.contains(&quiet),
        "top-level view {got:?}"
    );
    let b = h["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|m| ts_of(m) == loud);
    ensure!(
        b.is_some_and(|m| m["broadcast"] == true),
        "broadcast flag lost"
    );
    Ok(())
}

async fn listing(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let root = ts_of(&c.say(0, &conv, "root").await?);
    let mut rs = vec![];
    for i in 0..3 {
        rs.push(ts_of(
            &c.post_body(
                0,
                &conv,
                json!({"text": format!("r{i}"), "thread_root": root}),
            )
            .await?
            .ok(201)?,
        ));
    }
    let j = c.get(0, &tpath(c, &conv, root, "")).await?.ok(200)?;
    let got: Vec<u64> = j["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ts_of)
        .collect();
    ensure!(
        got == vec![root, rs[0], rs[1], rs[2]],
        "thread order {got:?}"
    );
    let j = c
        .get(0, &tpath(c, &conv, root, &format!("?after={}", rs[0])))
        .await?
        .ok(200)?;
    let got: Vec<u64> = j["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ts_of)
        .collect();
    ensure!(got == vec![rs[1], rs[2]], "after={} gave {got:?}", rs[0]);
    Ok(())
}

async fn reply_to_reply(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let root = ts_of(&c.say(0, &conv, "root").await?);
    let r1 = ts_of(
        &c.post_body(0, &conv, json!({"text": "one", "thread_root": root}))
            .await?
            .ok(201)?,
    );
    let r2 = c
        .post_body(0, &conv, json!({"text": "two", "thread_root": r1}))
        .await?
        .ok(201)?;
    ensure!(
        r2["thread_root"] == root,
        "reply to a reply has thread_root {}",
        r2["thread_root"]
    );
    Ok(())
}

async fn bad_root(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let r = c
        .post_body(0, &conv, json!({"text": "x", "thread_root": 12345}))
        .await?;
    ensure!(r.status == 404, "unknown root answered {}", r.status);
    let r = c
        .post_body(0, &conv, json!({"text": "x", "broadcast": true}))
        .await?;
    ensure!(
        r.status == 400,
        "broadcast without a root answered {}",
        r.status
    );
    Ok(())
}

async fn reply_users(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1, 2]).await?;
    let root = ts_of(&c.say(0, &conv, "root").await?);
    for u in [1, 2, 1] {
        c.post_body(u, &conv, json!({"text": "r", "thread_root": root}))
            .await?
            .ok(201)?;
    }
    let g = c.get(0, &mpath(c, &conv, root)).await?.ok(200)?;
    ensure!(g["reply_count"] == 3, "reply_count {}", g["reply_count"]);
    ensure!(
        g["reply_users"] == json!([c.uid(1), c.uid(2)]),
        "reply_users {}",
        g["reply_users"]
    );
    Ok(())
}

async fn tombstone(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let root = ts_of(&c.say(0, &conv, "root").await?);
    let r1 = ts_of(
        &c.post_body(0, &conv, json!({"text": "one", "thread_root": root}))
            .await?
            .ok(201)?,
    );
    c.delete(0, &mpath(c, &conv, root)).await?;
    let g = c.get(0, &mpath(c, &conv, root)).await?;
    ensure!(g.status == 200, "tombstone root answered {}", g.status);
    let g = g.json();
    ensure!(g["kind"] == "deleted" && g["text"] == "", "tombstone {g}");
    ensure!(g["content"].is_null(), "tombstone has content");
    c.post_body(0, &conv, json!({"text": "two", "thread_root": root}))
        .await?
        .ok(201)?;
    let r = c.delete(0, &mpath(c, &conv, r1)).await?;
    ensure!(r.status == 204, "reply delete answered {}", r.status);
    let g = c.get(0, &mpath(c, &conv, root)).await?;
    ensure!(
        g.json()["reply_count"] == 1,
        "reply_count after a reply delete {}",
        g.json()["reply_count"]
    );
    Ok(())
}

async fn follow(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let root = ts_of(&c.say(0, &conv, "root").await?);
    let mut s = c.live(1).await?;
    for _ in 0..2 {
        let r = c
            .put(1, &tpath(c, &conv, root, "/follow"), json!({}))
            .await?;
        ensure!(r.status == 204, "follow answered {}", r.status);
    }
    s.wait_ty("thread_inbox_changed", |_| true).await.ok();
    c.post_body(0, &conv, json!({"text": "reply", "thread_root": root}))
        .await?
        .ok(201)?;
    s.wait_ty("thread_inbox_changed", |_| true).await?;
    let j = c.get(1, &c.w("/threads")).await?.ok(200)?;
    let item = j["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| ts_of(&i["root"]) == root);
    ensure!(
        item.is_some_and(|i| i["conversation"] == conv.as_str() && i["unread_count"] == 1),
        "inbox {j}"
    );
    for _ in 0..2 {
        let r = c.delete(1, &tpath(c, &conv, root, "/follow")).await?;
        ensure!(r.status == 204, "unfollow answered {}", r.status);
    }
    let j = c.get(1, &c.w("/threads")).await?.ok(200)?;
    ensure!(
        !j["items"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|i| ts_of(&i["root"]) == root),
        "an unfollowed thread is still listed"
    );
    Ok(())
}

async fn thread_read(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let root = ts_of(&c.say(0, &conv, "root").await?);
    let r1 = ts_of(
        &c.post_body(0, &conv, json!({"text": "r", "thread_root": root}))
            .await?
            .ok(201)?,
    );
    let mut s = c.live(1).await?;
    let r = c
        .post(1, &tpath(c, &conv, root, "/read"), json!({"ts": r1}))
        .await?;
    ensure!(r.status / 100 == 2, "thread read answered {}", r.status);
    let e = s
        .wait_ty("thread_read_marker", |f| f["root_ts"] == root)
        .await?;
    ensure!(
        e["ts"] == r1 && e["conversation"] == conv.as_str(),
        "event {e}"
    );
    Ok(())
}
