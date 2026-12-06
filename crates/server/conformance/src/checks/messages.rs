//! P8.1 to P8.3 and P8.7: history, the message object, writing, reactions, rich text.

use serde_json::{Value, json};

use crate::ctx::{Ctx, ts_of};
use crate::{Check, Res, chk, ensure, fail};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P8.1-history-order",
        Must,
        None,
        1,
        "history is newest first and bounded by before and after",
        history_order
    );
    chk!(
        v,
        "P8.1-history-paging",
        Must,
        None,
        1,
        "limit and has_more page through history without gaps",
        history_paging
    );
    chk!(
        v,
        "P8.1-history-limit-cap",
        Must,
        None,
        1,
        "limit is capped by limits.history_page",
        limit_cap
    );
    chk!(
        v,
        "P8.1-around",
        Must,
        None,
        1,
        "around returns messages centred on ts with has_more_before and has_more_after",
        around
    );
    chk!(
        v,
        "P8.1-single-message",
        Must,
        None,
        1,
        "GET one message by ts; an unknown ts is 404",
        single
    );
    chk!(
        v,
        "P8.2-message-shape",
        Must,
        None,
        1,
        "a message carries the documented fields",
        msg_shape
    );
    chk!(
        v,
        "P8.2-text-and-content",
        Must,
        None,
        1,
        "text becomes a paragraph; content fills text",
        text_content
    );
    chk!(
        v,
        "P8.3-edit",
        Must,
        Some("edit"),
        2,
        "the author edits; others get 403; message_updated carries the whole message",
        edit
    );
    chk!(
        v,
        "P8.3-edit-not-found",
        Must,
        Some("edit"),
        1,
        "editing an unknown ts is 404",
        edit_missing
    );
    chk!(
        v,
        "P8.3-delete",
        Must,
        Some("delete"),
        2,
        "the author deletes; message_deleted is sent; others get 403",
        delete
    );
    chk!(
        v,
        "P8.3-post-event-to-author",
        Must,
        None,
        2,
        "the poster receives its own message as an event, with client_msg_id",
        own_echo
    );
    chk!(
        v,
        "P8.3-post-empty",
        Must,
        None,
        1,
        "a post with no text, content or files is 400",
        empty_post
    );
    chk!(
        v,
        "P8.3-post-not-member",
        Must,
        None,
        2,
        "posting to a public channel one is not in is 403 not_member",
        not_member
    );
    chk!(
        v,
        "P8.3-reactions",
        Must,
        None,
        2,
        "reactions add, count, remove and are idempotent",
        reactions
    );
    chk!(
        v,
        "P8.3-reaction-events",
        Must,
        None,
        2,
        "reaction_changed carries the whole entry; repeats send nothing",
        reaction_events
    );
    chk!(
        v,
        "P8.3-reaction-per-viewer",
        Must,
        None,
        2,
        "me in a reaction is computed per viewer",
        reaction_me
    );
    chk!(
        v,
        "P8.3-reaction-invalid",
        Must,
        None,
        1,
        "an invalid emoji is 400 with detail.field emoji",
        reaction_invalid
    );
    chk!(
        v,
        "P8.3-reaction-not-member",
        Must,
        None,
        2,
        "reacting needs membership",
        reaction_not_member
    );
    chk!(
        v,
        "P8.3-typing",
        Must,
        Some("typing"),
        2,
        "typing is ephemeral, rate limited and never echoed to the sender",
        typing
    );
    chk!(
        v,
        "P8.7-text-inline-style",
        Must,
        None,
        1,
        "rich text blocks round trip",
        rich_roundtrip
    );
    chk!(
        v,
        "P8.7-reject-server-blocks",
        Must,
        None,
        1,
        "card and call blocks from clients are 400",
        reject_blocks
    );
    chk!(
        v,
        "P8.7-reject-link-scheme",
        Must,
        None,
        1,
        "link.url schemes other than http, https and mailto are 400",
        reject_scheme
    );
    chk!(
        v,
        "P8.7-reject-foreign-image",
        Must,
        None,
        1,
        "an image block must name an uploaded file",
        reject_image
    );
    chk!(
        v,
        "P8.3-reaction-users",
        Must,
        Some("reaction_users"),
        2,
        "GET .../reactions/{emoji} lists the people who reacted, paged",
        reaction_users
    );
}

pub fn pct(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

pub fn mpath(c: &Ctx, conv: &str, ts: u64) -> String {
    c.w(&format!("/conversations/{conv}/messages/{ts}"))
}

async fn history_order(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let mut tss = vec![];
    for i in 0..5 {
        tss.push(ts_of(&c.say(0, &conv, &format!("h{i}")).await?));
    }
    let h = c.history(0, &conv, "").await?;
    let got: Vec<u64> = h["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ts_of)
        .collect();
    let mut want = tss.clone();
    want.reverse();
    ensure!(got == want, "history {got:?}, wanted {want:?}");
    let h = c
        .history(0, &conv, &format!("before={}&after={}", tss[4], tss[0]))
        .await?;
    let got: Vec<u64> = h["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ts_of)
        .collect();
    ensure!(
        got == vec![tss[3], tss[2], tss[1]],
        "bounds are not exclusive: {got:?}"
    );
    ensure!(h["has_more"] == false, "has_more should be false");
    Ok(())
}

async fn history_paging(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    for i in 0..7 {
        c.say(0, &conv, &format!("p{i}")).await?;
    }
    let mut all: Vec<u64> = vec![];
    let mut before: Option<u64> = None;
    for _ in 0..10 {
        let q = match before {
            Some(b) => format!("limit=3&before={b}"),
            None => "limit=3".to_owned(),
        };
        let h = c.history(0, &conv, &q).await?;
        let page: Vec<u64> = h["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(ts_of)
            .collect();
        ensure!(page.len() <= 3, "limit=3 returned {}", page.len());
        all.extend(page.iter().copied());
        before = page.last().copied();
        if h["has_more"] != true {
            break;
        }
        ensure!(!page.is_empty(), "has_more with an empty page");
    }
    ensure!(all.len() == 7, "paging saw {} of 7 messages", all.len());
    ensure!(
        all.windows(2).all(|w| w[0] > w[1]),
        "pages overlap or are out of order"
    );
    Ok(())
}

async fn limit_cap(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    c.say(0, &conv, "x").await?;
    let r = c
        .get(
            0,
            &c.w(&format!("/conversations/{conv}/messages?limit=1000000")),
        )
        .await?;
    ensure!(
        r.status == 200 || r.status == 400,
        "huge limit answered {}",
        r.status
    );
    if r.status == 200 {
        let n = r.json()["messages"].as_array().map_or(0, Vec::len) as u64;
        ensure!(
            n <= c.limit("history_page", 200),
            "returned {n} messages over limits.history_page"
        );
    }
    Ok(())
}

async fn around(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let mut tss = vec![];
    for i in 0..9 {
        tss.push(ts_of(&c.say(0, &conv, &format!("a{i}")).await?));
    }
    let h = c
        .history(0, &conv, &format!("around={}&limit=5", tss[4]))
        .await?;
    let got: Vec<u64> = h["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ts_of)
        .collect();
    ensure!(
        got.contains(&tss[4]),
        "the centre message is missing: {got:?}"
    );
    ensure!(got.len() <= 5, "around returned {} for limit 5", got.len());
    ensure!(
        h["has_more_before"].is_boolean() && h["has_more_after"].is_boolean(),
        "has_more_before/after missing"
    );
    ensure!(
        h["has_more_before"] == true && h["has_more_after"] == true,
        "both sides have more: {h}"
    );
    Ok(())
}

async fn single(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let m = c.say(0, &conv, "one").await?;
    let g = c.get(0, &mpath(c, &conv, ts_of(&m))).await?.ok(200)?;
    ensure!(
        g["uuid"] == m["uuid"] && g["text"] == "one",
        "single message differs"
    );
    c.get(0, &mpath(c, &conv, ts_of(&m) + 1))
        .await?
        .err(404, "not_found")?;
    Ok(())
}

async fn msg_shape(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let m = c.say(0, &conv, "shape").await?;
    ensure!(
        m["conversation"] == conv.as_str() && m["ts"].is_u64(),
        "conversation, ts"
    );
    ensure!(m["uuid"].is_string(), "uuid");
    ensure!(m["author"] == c.uid(0), "author");
    ensure!(m["content"]["blocks"].is_array(), "content.blocks");
    ensure!(m["text"] == "shape", "text");
    ensure!(m["kind"] == "user", "kind {}", m["kind"]);
    for k in ["reactions", "files"] {
        ensure!(m[k].is_array() || m[k].is_null(), "{k}");
    }
    ensure!(m["pinned"].is_boolean() || m["pinned"].is_null(), "pinned");
    ensure!(
        m["thread_root"].is_null(),
        "thread_root of a top-level message"
    );
    Ok(())
}

async fn text_content(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let m = c.say(0, &conv, "plain words").await?;
    let b = &m["content"]["blocks"];
    ensure!(
        b.as_array()
            .is_some_and(|b| b.len() == 1 && b[0]["type"] == "paragraph"),
        "text did not become one paragraph: {b}"
    );
    let r = c
        .post_body(
            0,
            &conv,
            json!({"content": {"blocks": [{"type": "paragraph", "inlines": [
                {"type": "text", "text": "bold ", "style": {"bold": true}},
                {"type": "text", "text": "words"}]}]}}),
        )
        .await?
        .ok(201)?;
    ensure!(
        r["text"] == "bold words",
        "text from content is `{}`",
        r["text"]
    );
    Ok(())
}

async fn edit(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let m = c.say(0, &conv, "v1").await?;
    let ts = ts_of(&m);
    let mut s = c.live(1).await?;
    let e = c
        .patch(0, &mpath(c, &conv, ts), json!({"text": "v2"}))
        .await?
        .ok(200)?;
    ensure!(e["text"] == "v2" && e["edited"].is_u64(), "edit result {e}");
    let ev = s
        .wait_ty("message_updated", |f| f["message"]["ts"] == ts)
        .await?;
    ensure!(
        ev["message"]["text"] == "v2" && ev["message"]["uuid"] == m["uuid"],
        "event {ev}"
    );
    c.patch(1, &mpath(c, &conv, ts), json!({"text": "hijack"}))
        .await?
        .err(403, "forbidden")?;
    let g = c.get(0, &mpath(c, &conv, ts)).await?.ok(200)?;
    ensure!(g["text"] == "v2", "a refused edit changed the message");
    Ok(())
}

async fn edit_missing(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    c.patch(0, &mpath(c, &conv, 42), json!({"text": "x"}))
        .await?
        .err(404, "not_found")?;
    Ok(())
}

async fn delete(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let m = c.say(0, &conv, "bye").await?;
    let ts = ts_of(&m);
    let keep = c.say(0, &conv, "stay").await?;
    let r = c.delete(1, &mpath(c, &conv, ts)).await?;
    ensure!(
        r.status == 403,
        "another member's delete answered {}",
        r.status
    );
    let mut s = c.live(1).await?;
    let r = c.delete(0, &mpath(c, &conv, ts)).await?;
    ensure!(r.status == 204, "delete answered {}", r.status);
    let ev = s.wait_ty("message_deleted", |f| f["ts"] == ts).await?;
    ensure!(ev["conversation"] == conv.as_str(), "event {ev}");
    let g = c.get(0, &mpath(c, &conv, ts)).await?;
    ensure!(
        g.status == 404 || g.status == 410,
        "deleted message answered {}",
        g.status
    );
    let h = c.history(1, &conv, "").await?;
    let got: Vec<u64> = h["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ts_of)
        .collect();
    ensure!(got == vec![ts_of(&keep)], "history after delete {got:?}");
    let r = c.delete(0, &mpath(c, &conv, ts)).await?;
    ensure!(
        r.status == 404 || r.status == 410 || r.status == 204,
        "second delete answered {}",
        r.status
    );
    Ok(())
}

async fn own_echo(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let mut a = c.live(0).await?;
    let mut b = c.live(1).await?;
    let key = c.uniq("echo");
    let m = c
        .post_body(0, &conv, json!({"text": "hello", "client_msg_id": key}))
        .await?
        .ok(201)?;
    let ea = a.wait_posted(ts_of(&m)).await?;
    ensure!(
        ea["message"]["client_msg_id"] == key.as_str(),
        "own event lacks client_msg_id"
    );
    ensure!(ea["seq"].is_u64(), "event has no seq");
    let eb = b.wait_posted(ts_of(&m)).await?;
    ensure!(eb["seq"] == ea["seq"], "the same event has two seq values");
    Ok(())
}

async fn empty_post(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    for body in [
        json!({}),
        json!({"text": ""}),
        json!({"content": {"blocks": []}}),
    ] {
        let r = c.post_body(0, &conv, body.clone()).await?;
        ensure!(r.status == 400, "{body} answered {}", r.status);
    }
    Ok(())
}

async fn not_member(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    c.post_body(1, &conv, json!({"text": "x"}))
        .await?
        .err(403, "not_member")?;
    Ok(())
}

async fn reactions(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let m = c.say(0, &conv, "react").await?;
    let ts = ts_of(&m);
    let path = |e: &str| {
        c.w(&format!(
            "/conversations/{conv}/messages/{ts}/reactions/{}",
            pct(e)
        ))
    };
    for u in [0, 1] {
        for _ in 0..2 {
            let r = c.put(u, &path(":+1:"), json!({})).await?;
            ensure!(r.status == 204, "PUT reaction answered {}", r.status);
        }
    }
    let g = c.get(0, &mpath(c, &conv, ts)).await?.ok(200)?;
    let e = &g["reactions"][0];
    ensure!(
        e["emoji"] == ":+1:" && e["count"] == 2 && e["me"] == true,
        "entry {e}"
    );
    ensure!(
        e["users"].as_array().is_some_and(|u| u.len() == 2),
        "users {}",
        e["users"]
    );
    let r = c.delete(1, &path(":+1:")).await?;
    ensure!(r.status == 204, "DELETE answered {}", r.status);
    let r = c.delete(1, &path(":+1:")).await?;
    ensure!(r.status == 204, "repeat DELETE answered {}", r.status);
    let g = c.get(1, &mpath(c, &conv, ts)).await?.ok(200)?;
    ensure!(
        g["reactions"][0]["count"] == 1 && g["reactions"][0]["me"] == false,
        "after removal {}",
        g["reactions"]
    );
    c.put(1, &path("\u{1F44D}"), json!({})).await?;
    let g = c.get(1, &mpath(c, &conv, ts)).await?.ok(200)?;
    ensure!(
        g["reactions"].as_array().is_some_and(|r| r.len() == 2),
        "a Unicode reaction is not listed"
    );
    ensure!(
        g["reactions"][0]["emoji"] == ":+1:",
        "reactions are not in first-use order"
    );
    Ok(())
}

async fn reaction_events(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let ts = ts_of(&c.say(0, &conv, "ev").await?);
    let path = c.w(&format!(
        "/conversations/{conv}/messages/{ts}/reactions/{}",
        pct(":tada:")
    ));
    let mut s = c.live(1).await?;
    c.put(0, &path, json!({})).await?;
    let e = s.wait_ty("reaction_changed", |f| f["ts"] == ts).await?;
    ensure!(
        e["reaction"]["emoji"] == ":tada:" && e["reaction"]["count"] == 1,
        "event {e}"
    );
    ensure!(
        e["user"] == c.uid(0) && e["added"] == true,
        "user/added in {e}"
    );
    c.put(0, &path, json!({})).await?;
    c.delete(0, &path).await?;
    let e = s.wait_ty("reaction_changed", |f| f["ts"] == ts).await?;
    ensure!(
        e["added"] == false && e["reaction"]["count"] == 0,
        "removal event {e}"
    );
    c.delete(0, &path).await?;
    let rest = s.drain().await;
    ensure!(
        !rest.iter().any(|f| f["type"] == "reaction_changed"),
        "a no-op reaction call sent an event: {rest:?}"
    );
    Ok(())
}

async fn reaction_me(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let ts = ts_of(&c.say(0, &conv, "me").await?);
    let mut a = c.live(0).await?;
    let mut b = c.live(1).await?;
    c.put(
        0,
        &c.w(&format!(
            "/conversations/{conv}/messages/{ts}/reactions/{}",
            pct(":wave:")
        )),
        json!({}),
    )
    .await?;
    let ea = a.wait_ty("reaction_changed", |f| f["ts"] == ts).await?;
    let eb = b.wait_ty("reaction_changed", |f| f["ts"] == ts).await?;
    ensure!(
        ea["reaction"]["count"] == 1 && eb["reaction"]["count"] == 1,
        "counts differ"
    );
    ensure!(
        ea["reaction"]["me"] != Value::Bool(false) && eb["reaction"]["me"] != Value::Bool(true),
        "me is not per viewer: {} and {}",
        ea["reaction"],
        eb["reaction"]
    );
    Ok(())
}

async fn reaction_invalid(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let ts = ts_of(&c.say(0, &conv, "bad emoji").await?);
    for e in ["abc", ":UPPER:", ":a b:", "1"] {
        let r = c
            .put(
                0,
                &c.w(&format!(
                    "/conversations/{conv}/messages/{ts}/reactions/{}",
                    pct(e)
                )),
                json!({}),
            )
            .await?;
        let j = r.err(400, "invalid_request")?;
        ensure!(
            j["error"]["detail"]["field"] == "emoji",
            "detail.field for `{e}`: {j}"
        );
    }
    let r = c
        .put(
            0,
            &c.w(&format!(
                "/conversations/{conv}/messages/{}/reactions/{}",
                ts + 5,
                pct(":ok:")
            )),
            json!({}),
        )
        .await?;
    ensure!(
        r.status == 404,
        "reacting to a missing message answered {}",
        r.status
    );
    Ok(())
}

async fn reaction_not_member(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let ts = ts_of(&c.say(0, &conv, "x").await?);
    let r = c
        .put(
            1,
            &c.w(&format!(
                "/conversations/{conv}/messages/{ts}/reactions/{}",
                pct(":ok:")
            )),
            json!({}),
        )
        .await?;
    r.err(403, "not_member")?;
    let p = c.channel(0, "private", &[]).await?;
    let pts = ts_of(&c.say(0, &p, "x").await?);
    let r = c
        .put(
            1,
            &c.w(&format!(
                "/conversations/{p}/messages/{pts}/reactions/{}",
                pct(":ok:")
            )),
            json!({}),
        )
        .await?;
    ensure!(
        r.status == 404,
        "reacting in a private conversation answered {}",
        r.status
    );
    Ok(())
}

async fn typing(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let mut a = c.live(0).await?;
    let mut b = c.live(1).await?;
    let p = c.w(&format!("/conversations/{conv}/typing"));
    let r = c.post(0, &p, json!({})).await?;
    ensure!(r.status == 204, "typing answered {}", r.status);
    let t = b
        .wait_ty("typing", |f| f["conversation"] == conv.as_str())
        .await?;
    ensure!(
        t["user"] == c.uid(0) && t.get("seq").is_none(),
        "typing frame {t}"
    );
    let r = c.post(0, &p, json!({})).await?;
    ensure!(r.status == 204, "second typing answered {}", r.status);
    // A sentinel orders the checks: once it arrives, nothing else is pending.
    let m = c.say(1, &conv, "sentinel").await?;
    b.wait_posted(ts_of(&m)).await?;
    let seen = b.drain().await;
    ensure!(
        !seen.iter().any(|f| f["type"] == "typing"),
        "a second typing within 3 s was signalled"
    );
    let mine = a.drain().await;
    ensure!(
        !mine.iter().any(|f| f["type"] == "typing"),
        "the sender received its own typing signal"
    );
    Ok(())
}

async fn rich_roundtrip(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let content = json!({"blocks": [
        {"type": "heading", "level": 2, "inlines": [{"type": "text", "text": "Title"}]},
        {"type": "paragraph", "inlines": [
            {"type": "text", "text": "a ", "style": {"italic": true}},
            {"type": "link", "url": "https://example.org/x", "inlines": [{"type": "text", "text": "link"}]},
            {"type": "line_break"},
            {"type": "emoji", "name": ":smile:"}]},
        {"type": "quote", "blocks": [{"type": "paragraph", "inlines": [{"type": "text", "text": "q"}]}]},
        {"type": "code", "text": "let x = 1;", "language": "rust"},
        {"type": "list", "style": "bullet", "start": 1, "items": [{"inlines": [{"type": "text", "text": "one"}], "indent": 0}]},
        {"type": "divider"}]});
    let m = c
        .post_body(0, &conv, json!({"content": content}))
        .await?
        .ok(201)?;
    let g = c.get(0, &mpath(c, &conv, ts_of(&m))).await?.ok(200)?;
    let b = g["content"]["blocks"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let tys: Vec<&str> = b.iter().filter_map(|x| x["type"].as_str()).collect();
    ensure!(
        tys == ["heading", "paragraph", "quote", "code", "list", "divider"],
        "block types {tys:?}"
    );
    ensure!(
        b[1]["inlines"][1]["url"] == "https://example.org/x",
        "link inline lost"
    );
    ensure!(
        g["text"]
            .as_str()
            .is_some_and(|t| t.contains("Title") && t.contains("let x = 1;")),
        "text {}",
        g["text"]
    );
    Ok(())
}

async fn reject_blocks(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    for b in [
        json!({"type": "card", "title": "t", "url": "https://example.org"}),
        json!({"type": "call", "call_id": "x", "kind": "huddle"}),
    ] {
        let r = c
            .post_body(0, &conv, json!({"content": {"blocks": [b.clone()]}}))
            .await?;
        ensure!(r.status == 400, "{b} answered {}", r.status);
    }
    Ok(())
}

async fn reject_scheme(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    for url in [
        "javascript:alert(1)",
        "data:text/html,hi",
        "file:///etc/passwd",
    ] {
        let r = c
            .post_body(
                0,
                &conv,
                json!({"content": {"blocks": [{"type": "paragraph", "inlines": [
                {"type": "link", "url": url, "inlines": [{"type": "text", "text": "x"}]}]}]}}),
            )
            .await?;
        ensure!(r.status == 400, "link {url} answered {}", r.status);
    }
    let r = c
        .post_body(0, &conv, json!({"content": {"blocks": [{"type": "paragraph", "inlines": [
            {"type": "link", "url": "mailto:a@example.org", "inlines": [{"type": "text", "text": "x"}]}]}]}}))
        .await?;
    if r.status != 201 {
        fail!("mailto link refused with {}", r.status);
    }
    Ok(())
}

async fn reject_image(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let r = c
        .post_body(0, &conv, json!({"content": {"blocks": [{"type": "image", "file": "f_not_uploaded", "alt": "x"}]}}))
        .await?;
    ensure!(
        r.status == 400,
        "an image of an unknown file answered {}",
        r.status
    );
    Ok(())
}

async fn reaction_users(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let ts = ts_of(&c.say(0, &conv, "who").await?);
    let path = format!(
        "/conversations/{conv}/messages/{ts}/reactions/{}",
        pct(":+1:")
    );
    for u in [0, 1] {
        let r = c.put(u, &c.w(&path), json!({})).await?;
        ensure!(r.status == 204, "react answered {}", r.status);
    }
    let l = c.get(1, &c.w(&format!("{path}?limit=1"))).await?.ok(200)?;
    ensure!(l["items"].as_array().is_some_and(|a| a.len() == 1), "{l}");
    let cur = l["next_cursor"].as_str().unwrap_or("").to_owned();
    ensure!(!cur.is_empty(), "no cursor on a short page: {l}");
    let l2 = c
        .get(1, &c.w(&format!("{path}?limit=1&cursor={cur}")))
        .await?
        .ok(200)?;
    ensure!(l2["items"].as_array().is_some_and(|a| a.len() == 1), "{l2}");
    let both = format!("{}{}", l["items"], l2["items"]);
    ensure!(both.contains(c.uid(0)) && both.contains(c.uid(1)), "{both}");
    let r = c.get(1, &c.w(&format!("{path}x"))).await?;
    ensure!(r.status == 400, "bad emoji answered {}", r.status);
    Ok(())
}
