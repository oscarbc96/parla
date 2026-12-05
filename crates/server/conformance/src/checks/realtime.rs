//! P10 realtime: hello, the log, resume, reset, visibility.

use serde_json::json;

use crate::ctx::{Ctx, Got, QUIET, WAIT, ts_of};
use crate::{Check, Res, chk, ensure};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P10.1-hello",
        Must,
        None,
        1,
        "the first frame is hello with the current seq and the epoch",
        hello
    );
    chk!(
        v,
        "P10.1-hello-without-after",
        Must,
        None,
        1,
        "a socket opened without after still gets hello",
        hello_plain
    );
    chk!(
        v,
        "P10.2-live-seq-increasing",
        Must,
        None,
        2,
        "live durable events carry a strictly increasing seq; ephemeral ones carry none",
        live_seq
    );
    chk!(
        v,
        "P10.3-resume-after",
        Must,
        None,
        1,
        "after=N replays exactly the events with seq > N, in order, once",
        resume_after
    );
    chk!(
        v,
        "P10.3-resume-no-repeat",
        Must,
        None,
        1,
        "resuming at the last applied seq repeats nothing",
        resume_no_repeat
    );
    chk!(
        v,
        "P10.3-replay-equals-live",
        Must,
        None,
        2,
        "the replay of a span equals what a live socket saw",
        replay_equals_live
    );
    chk!(
        v,
        "P10.3-state-at-delivery",
        Must,
        None,
        1,
        "a replayed event carries the state at delivery time; deleted content is never replayed",
        state_at_delivery
    );
    chk!(
        v,
        "P10.3-resume-after-removal",
        Must,
        None,
        2,
        "after removal, replay hides the conversation's events but delivers conversation_removed",
        after_removal
    );
    chk!(
        v,
        "P10.3-epoch-reset",
        Must,
        None,
        1,
        "an unknown epoch gets hello and then reset",
        epoch_reset
    );
    chk!(
        v,
        "P10.2-no-event-to-non-member",
        Must,
        None,
        3,
        "events of a private conversation reach only its members",
        non_member
    );
    chk!(
        v,
        "P10.2-membership-live",
        Must,
        None,
        2,
        "joining starts delivery and leaving stops it",
        membership_live
    );
    chk!(
        v,
        "P10.4-ping-pong",
        Must,
        None,
        1,
        "a ping frame is answered with pong",
        ping_pong
    );
    chk!(
        v,
        "P10.4-unknown-client-frame",
        Must,
        None,
        1,
        "an unknown client frame is ignored and the socket stays open",
        unknown_frame
    );
    chk!(
        v,
        "P10.5-idle-open",
        Should,
        None,
        1,
        "an idle socket stays open and keeps working",
        idle_open
    );
    chk!(
        v,
        "P10.2-two-sockets-same-seq",
        Must,
        None,
        1,
        "two sockets of one user see the same seq for the same event",
        two_sockets
    );
}

async fn hello(c: &Ctx) -> Res {
    let (seq, epoch) = c.head(0).await?;
    let mut s = c.connect(0, Some(seq), Some(&epoch)).await?;
    let h = s.hello().await?;
    ensure!(
        h["seq"].is_u64() && h["seq"].as_u64().unwrap_or(0) >= seq,
        "hello.seq {} < bootstrap seq {seq}",
        h["seq"]
    );
    ensure!(
        h["epoch"] == epoch.as_str(),
        "hello.epoch {} != bootstrap epoch {epoch}",
        h["epoch"]
    );
    Ok(())
}

async fn hello_plain(c: &Ctx) -> Res {
    let mut s = c.connect(0, None, None).await?;
    let h = s.hello().await?;
    ensure!(h["seq"].is_u64() && h["epoch"].is_string(), "hello {h}");
    Ok(())
}

async fn live_seq(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let mut s = c.live(1).await?;
    let mut last = 0;
    for i in 0..4 {
        let m = c.say(0, &conv, &format!("e{i}")).await?;
        let e = s.wait_posted(ts_of(&m)).await?;
        let seq = e["seq"].as_u64().unwrap_or(0);
        ensure!(seq > last, "seq {seq} did not exceed {last}");
        last = seq;
    }
    c.post(0, &c.w(&format!("/conversations/{conv}/typing")), json!({}))
        .await
        .ok();
    let all = s.drain().await;
    ensure!(
        all.iter()
            .filter(|f| f["type"] == "typing")
            .all(|f| f.get("seq").is_none()),
        "an ephemeral frame has a seq"
    );
    Ok(())
}

async fn resume_after(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let (seq, epoch) = c.head(0).await?;
    let mut posted = vec![];
    for i in 0..3 {
        posted.push(ts_of(&c.say(0, &conv, &format!("r{i}")).await?));
    }
    let mut s = c.connect(0, Some(seq), Some(&epoch)).await?;
    let h = s.hello().await?;
    ensure!(
        h["seq"].as_u64().unwrap_or(0) >= seq + 3,
        "hello seq {} should cover the three posts",
        h["seq"]
    );
    let mut got = vec![];
    while got.len() < 3 {
        let e = s
            .wait_ty("message_posted", |f| {
                f["message"]["conversation"] == conv.as_str()
            })
            .await?;
        ensure!(
            e["seq"].as_u64().unwrap_or(0) > seq,
            "an event at or below after was replayed"
        );
        got.push(ts_of(&e["message"]));
    }
    ensure!(got == posted, "replay {got:?}, wanted {posted:?}");
    let rest = s.drain().await;
    ensure!(
        !rest.iter().any(|f| f["type"] == "message_posted" && f["message"]["conversation"] == conv.as_str()),
        "a post was replayed twice"
    );
    let live = c.say(0, &conv, "live").await?;
    s.wait_posted(ts_of(&live)).await?;
    Ok(())
}

async fn resume_no_repeat(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let mut s = c.live(0).await?;
    let a = c.say(0, &conv, "a").await?;
    let ea = s.wait_posted(ts_of(&a)).await?;
    let applied = ea["seq"].as_u64().unwrap_or(0);
    drop(s);
    let b = c.say(0, &conv, "b").await?;
    let epoch = c.head(0).await?.1;
    let mut s = c.connect(0, Some(applied), Some(&epoch)).await?;
    s.hello().await?;
    s.wait_posted(ts_of(&b)).await?;
    let rest = s.drain().await;
    ensure!(
        !rest
            .iter()
            .any(|f| f["type"] == "message_posted" && f["message"]["ts"] == ts_of(&a)),
        "the applied event was replayed"
    );
    Ok(())
}

async fn replay_equals_live(c: &Ctx) -> Res {
    let (seq, epoch) = c.head(1).await?;
    let conv = c.channel(0, "channel", &[1]).await?;
    let mut live = c.connect(1, Some(seq), Some(&epoch)).await?;
    live.hello().await?;
    let m = c.say(0, &conv, "one").await?;
    let ts = ts_of(&m);
    c.patch(
        0,
        &c.w(&format!("/conversations/{conv}/messages/{ts}")),
        json!({"text": "two"}),
    )
    .await
    .ok();
    c.put(
        0,
        &c.w(&format!(
            "/conversations/{conv}/messages/{ts}/reactions/%3Aok%3A"
        )),
        json!({}),
    )
    .await?;
    let end = c.say(0, &conv, "end").await?;
    live.wait_posted(ts_of(&end)).await?;
    let live_seqs: Vec<(u64, String)> = live
        .seen
        .iter()
        .filter(|f| f["seq"].is_u64())
        .map(|f| {
            (
                f["seq"].as_u64().unwrap_or(0),
                f["type"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    let mut replay = c.connect(1, Some(seq), Some(&epoch)).await?;
    replay.hello().await?;
    replay.wait_posted(ts_of(&end)).await?;
    let replayed: Vec<(u64, String)> = replay
        .seen
        .iter()
        .filter(|f| f["seq"].is_u64())
        .map(|f| {
            (
                f["seq"].as_u64().unwrap_or(0),
                f["type"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    let last = live_seqs.last().map(|l| l.0).unwrap_or(0);
    let replayed: Vec<_> = replayed.into_iter().filter(|r| r.0 <= last).collect();
    // A replay may fold history (the state at delivery time), but each seq it
    // sends must be one the live socket saw, in the same order.
    ensure!(
        replayed
            .iter()
            .all(|r| live_seqs.iter().any(|l| l.0 == r.0)),
        "replay sent a seq the live socket never saw: {replayed:?} vs {live_seqs:?}"
    );
    ensure!(
        replayed.windows(2).all(|w| w[0].0 < w[1].0),
        "replay is not in seq order"
    );
    ensure!(
        replayed.iter().any(|r| r.1 == "message_posted")
            && replayed.last().map(|r| r.0) == Some(last),
        "replay lost the end of the span: {replayed:?} vs {live_seqs:?}"
    );
    Ok(())
}

async fn state_at_delivery(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let (seq, epoch) = c.head(0).await?;
    let keep = c.say(0, &conv, "v1").await?;
    c.patch(
        0,
        &c.w(&format!("/conversations/{conv}/messages/{}", ts_of(&keep))),
        json!({"text": "v2"}),
    )
    .await
    .ok();
    let gone = c.say(0, &conv, "secret words").await?;
    c.delete(
        0,
        &c.w(&format!("/conversations/{conv}/messages/{}", ts_of(&gone))),
    )
    .await?;
    let end = c.say(0, &conv, "end").await?;
    let mut s = c.connect(0, Some(seq), Some(&epoch)).await?;
    s.hello().await?;
    s.wait_posted(ts_of(&end)).await?;
    let frames = s.seen.clone();
    if c.has_cap("edit") {
        let k = frames
            .iter()
            .find(|f| f["type"] == "message_posted" && f["message"]["ts"] == keep["ts"]);
        if let Some(k) = k {
            ensure!(
                k["message"]["text"] == "v2",
                "replayed post shows `{}`, not the current text",
                k["message"]["text"]
            );
        }
    }
    ensure!(
        !frames
            .iter()
            .any(|f| f["type"] == "message_posted" && f["message"]["ts"] == gone["ts"]),
        "deleted content was replayed as a post"
    );
    ensure!(
        !frames
            .to_vec()
            .iter()
            .any(|f| f.to_string().contains("secret words")),
        "deleted text was sent again"
    );
    Ok(())
}

async fn after_removal(c: &Ctx) -> Res {
    let conv = c.channel(0, "private", &[1]).await?;
    let (seq, epoch) = c.head(1).await?;
    let m = c.say(0, &conv, "while a member").await?;
    let r = c
        .delete(
            0,
            &c.w(&format!("/conversations/{conv}/members/{}", c.uid(1))),
        )
        .await?;
    ensure!(r.status == 204, "removal answered {}", r.status);
    let after = c.say(0, &conv, "after removal").await?;
    let mut s = c.connect(1, Some(seq), Some(&epoch)).await?;
    s.hello().await?;
    s.wait_ty("conversation_removed", |f| {
        f["conversation"] == conv.as_str()
    })
    .await?;
    let rest = s.drain().await;
    let all: Vec<_> = s.seen.iter().chain(rest.iter()).collect();
    ensure!(
        !all.iter().any(|f| f["type"] == "message_posted"
            && (f["message"]["ts"] == m["ts"] || f["message"]["ts"] == after["ts"])
            && f["message"]["kind"] == "user"),
        "a removed member's replay carried the conversation's messages"
    );
    Ok(())
}

async fn epoch_reset(c: &Ctx) -> Res {
    let mut s = c
        .connect(0, Some(1), Some("e_not_this_servers_epoch"))
        .await?;
    s.hello().await?;
    let r = s.wait_ty("reset", |_| true).await?;
    ensure!(r["reason"].is_string(), "reset has no reason: {r}");
    ensure!(
        r.get("seq").is_none(),
        "reset is ephemeral and carries no seq"
    );
    let none = s.drain().await;
    ensure!(
        !none.iter().any(|f| f["type"] == "message_posted"),
        "events followed a reset"
    );
    Ok(())
}

async fn non_member(c: &Ctx) -> Res {
    let conv = c.channel(0, "private", &[1]).await?;
    let open = c.channel(0, "channel", &[2]).await?;
    let mut outsider = c.live(2).await?;
    let m = c.say(0, &conv, "hidden words").await?;
    let ts = ts_of(&m);
    c.patch(
        0,
        &c.w(&format!("/conversations/{conv}/messages/{ts}")),
        json!({"text": "hidden edit"}),
    )
    .await
    .ok();
    c.put(
        1,
        &c.w(&format!(
            "/conversations/{conv}/messages/{ts}/reactions/%3Aok%3A"
        )),
        json!({}),
    )
    .await?;
    c.post_body(1, &conv, json!({"text": "reply", "thread_root": ts}))
        .await
        .ok();
    c.post(1, &c.w(&format!("/conversations/{conv}/typing")), json!({}))
        .await
        .ok();
    c.patch(
        0,
        &c.w(&format!("/conversations/{conv}")),
        json!({"topic": "private topic"}),
    )
    .await?;
    c.delete(0, &c.w(&format!("/conversations/{conv}/messages/{ts}")))
        .await?;
    // Everything above is ordered before the sentinel in the log.
    let s = c.say(0, &open, "sentinel").await?;
    outsider.wait_posted(ts_of(&s)).await?;
    let leaked: Vec<_> = outsider
        .seen
        .iter()
        .filter(|f| {
            let t = f.to_string();
            t.contains(&conv) || t.contains("hidden") || t.contains("private topic")
        })
        .collect();
    ensure!(
        leaked.is_empty(),
        "a non-member received {} frames of a private conversation: {:?}",
        leaked.len(),
        leaked.first()
    );
    Ok(())
}

async fn membership_live(c: &Ctx) -> Res {
    let conv = c.channel(0, "private", &[]).await?;
    let mut s = c.live(1).await?;
    c.say(0, &conv, "before").await?;
    c.post(
        0,
        &c.w(&format!("/conversations/{conv}/members")),
        json!({"user_ids": [c.uid(1)]}),
    )
    .await?;
    s.wait_ty("conversation_updated", |f| {
        f["conversation"]["id"] == conv.as_str()
    })
    .await?;
    let m = c.say(0, &conv, "while in").await?;
    s.wait_posted(ts_of(&m)).await?;
    c.delete(
        0,
        &c.w(&format!("/conversations/{conv}/members/{}", c.uid(1))),
    )
    .await?;
    s.wait_ty("conversation_removed", |f| {
        f["conversation"] == conv.as_str()
    })
    .await?;
    let open = c.channel(0, "channel", &[1]).await?;
    c.say(0, &conv, "after removal").await?;
    let sent = c.say(0, &open, "sentinel").await?;
    s.wait_posted(ts_of(&sent)).await?;
    let late = s
        .seen
        .iter()
        .filter(|f| f["type"] == "message_posted" && f["message"]["text"] == "after removal")
        .count();
    ensure!(late == 0, "events kept coming after removal");
    Ok(())
}

async fn ping_pong(c: &Ctx) -> Res {
    let mut s = c.live(0).await?;
    s.send_json(&json!({"type": "ping"})).await?;
    s.wait_ty("pong", |_| true).await?;
    s.ping().await?;
    s.send_json(&json!({"type": "ping"})).await?;
    s.wait_ty("pong", |_| true).await?;
    Ok(())
}

async fn unknown_frame(c: &Ctx) -> Res {
    let mut s = c.live(0).await?;
    s.send_json(&json!({"type": "dev.example/unknown", "x": 1}))
        .await?;
    s.send_json(&json!({"type": "ping"})).await?;
    s.wait_ty("pong", |_| true).await?;
    Ok(())
}

async fn idle_open(c: &Ctx) -> Res {
    let mut s = c.live(0).await?;
    match s.next(QUIET * 3).await {
        Got::Timeout => {}
        other => crate::fail!("an idle socket produced {other:?}"),
    }
    s.send_json(&json!({"type": "ping"})).await?;
    s.wait_ty("pong", |_| true).await?;
    let _ = WAIT;
    Ok(())
}

async fn two_sockets(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let mut a = c.live(0).await?;
    let mut b = c.live(0).await?;
    let m = c.say(0, &conv, "twice").await?;
    let ea = a.wait_posted(ts_of(&m)).await?;
    let eb = b.wait_posted(ts_of(&m)).await?;
    ensure!(
        ea["seq"] == eb["seq"],
        "seq differs between sockets: {} vs {}",
        ea["seq"],
        eb["seq"]
    );
    Ok(())
}
