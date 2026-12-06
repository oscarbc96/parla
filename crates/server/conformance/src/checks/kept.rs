//! P9.4 to P9.9: lists the user keeps, calls, drafts, sidebar and sharing.

use serde_json::json;

use super::files::{png, upload};
use super::messages::{mpath, pct};
use crate::ctx::{Ctx, id_of, ts_of};
use crate::{Check, Res, chk, ensure};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P9.4-pins",
        Must,
        Some("pins"),
        2,
        "pin, list, unpin; events; idempotent; system message",
        pins
    );
    chk!(
        v,
        "P9.4-pins-rules",
        Must,
        Some("pins"),
        2,
        "pinning needs membership and a user message",
        pin_rules
    );
    chk!(
        v,
        "P9.4-bookmarks",
        Must,
        Some("bookmarks"),
        2,
        "bookmark create, move, edit and delete with dense positions",
        bookmarks
    );
    chk!(
        v,
        "P9.4-bookmark-validation",
        Must,
        Some("bookmarks"),
        1,
        "bookmark urls are http, https or mailto; titles are 1 to 100 characters",
        bookmark_validation
    );
    chk!(
        v,
        "P9.4-saved",
        Must,
        Some("saved"),
        2,
        "saved for later is per user, idempotent and event-driven",
        saved
    );
    chk!(
        v,
        "P9.4-scheduled",
        Must,
        Some("scheduled_send"),
        2,
        "scheduled messages are private to the author and can be sent now",
        scheduled
    );
    chk!(
        v,
        "P9.4-scheduled-bounds",
        Must,
        Some("scheduled_send"),
        1,
        "post_at under 5 s or over 120 days is 400 with detail.field",
        scheduled_bounds
    );
    chk!(
        v,
        "P9.4-reminders",
        Must,
        Some("reminders"),
        2,
        "reminders create, snooze, complete and delete",
        reminders
    );
    chk!(
        v,
        "P9.4-emoji",
        Must,
        Some("custom_emoji"),
        2,
        "custom emoji and aliases",
        emoji
    );
    chk!(
        v,
        "P9.5-calls",
        Must,
        Some("calls"),
        2,
        "a call starts, is joined, left and ends",
        calls
    );
    chk!(
        v,
        "P9.5-calls-relay",
        Must,
        Some("calls_relay"),
        2,
        "the join answer lists transports with single-use tickets and limits; the media socket refuses an invented or a spent ticket",
        calls_relay
    );
    chk!(
        v,
        "P9.5-calls-reactions",
        Must,
        Some("calls"),
        2,
        "a reaction reaches the other participants only, is never stored, is bounded and rate limited",
        calls_reactions
    );
    chk!(
        v,
        "P9.5-calls-remove",
        Must,
        Some("calls"),
        2,
        "the starter or a manager removes a participant, who leaves as if by POST leave and may join again",
        calls_remove
    );
    chk!(
        v,
        "P9.5-calls-guest-links",
        Must,
        Some("call_guests"),
        2,
        "a participant creates a guest link (address and no stored code), lists it without its code and revokes it",
        calls_guest_links
    );
    chk!(
        v,
        "P9.5-calls-guests",
        Must,
        Some("call_guests"),
        2,
        "a code starts a waiting guest, a member admits it, its tickets open the media, its secret opens nothing else, and a removal closes the media",
        calls_guests
    );
    chk!(
        v,
        "P9.6-drafts",
        Must,
        Some("drafts"),
        2,
        "drafts keep a revision; a stale revision is 409 with the current draft",
        drafts
    );
    chk!(
        v,
        "P9.6-draft-post",
        Must,
        Some("drafts"),
        1,
        "posting with draft_id deletes the draft",
        draft_post
    );
    chk!(
        v,
        "P9.7-stars",
        Must,
        Some("stars"),
        1,
        "stars are idempotent and announced to the user",
        stars
    );
    chk!(
        v,
        "P9.7-sections",
        Must,
        Some("sections"),
        2,
        "sections create, patch, reorder and delete",
        sections
    );
    chk!(
        v,
        "P9.8-forward",
        Must,
        Some("forward"),
        3,
        "a forward resolves per viewer: ok, no_access, deleted",
        forward
    );
    chk!(
        v,
        "P9.8-permalinks",
        Must,
        Some("permalinks"),
        3,
        "a permalink resolves for readers only",
        permalinks
    );
    chk!(
        v,
        "P9.8-keywords",
        Must,
        Some("keywords"),
        2,
        "keywords count as mentions as whole words",
        keywords
    );
    chk!(
        v,
        "P9.8-email-prefs",
        Must,
        Some("email_notifications"),
        1,
        "email notification modes validate",
        email_prefs
    );
    chk!(
        v,
        "P9.4-reminders-others",
        Must,
        Some("reminders_for_others"),
        2,
        "a reminder for another member reaches only them; the setter lists and deletes it",
        reminders_others
    );
}

async fn pins(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let m = c.say(0, &conv, "pin me").await?;
    let ts = ts_of(&m);
    let mut s = c.live(1).await?;
    let p = c.w(&format!("/conversations/{conv}/pins/{ts}"));
    let r = c.put(0, &p, json!({})).await?;
    ensure!(r.status == 204, "pin answered {}", r.status);
    let u = s
        .wait_ty("message_updated", |f| f["message"]["ts"] == ts)
        .await?;
    ensure!(u["message"]["pinned"] == true, "pinned flag in {u}");
    s.wait_ty("pins_changed", |f| f["conversation"] == conv.as_str())
        .await?;
    let sys = s
        .wait_ty("message_posted", |f| f["message"]["kind"] == "system")
        .await?;
    ensure!(
        sys["message"]["conversation"] == conv.as_str(),
        "system message {sys}"
    );
    let j = c
        .get(1, &c.w(&format!("/conversations/{conv}/pins")))
        .await?
        .ok(200)?;
    ensure!(
        j["items"][0]["message"]["ts"] == ts
            && j["items"][0]["pinned_by"] == c.uid(0)
            && j["items"][0]["pinned_at"].is_u64(),
        "pins {j}"
    );
    let mark = s.seen.len();
    c.put(0, &p, json!({})).await?;
    let r = c.delete(0, &p).await?;
    ensure!(r.status == 204, "unpin answered {}", r.status);
    s.wait_ty("pins_changed", |_| true).await?;
    c.delete(0, &p).await?;
    let sentinel = c.say(0, &conv, "sentinel").await?;
    s.wait_posted(ts_of(&sentinel)).await?;
    let n = s.seen[mark..]
        .iter()
        .filter(|f| f["type"] == "pins_changed")
        .count();
    ensure!(
        n == 1,
        "{n} pins_changed events for one unpin and two no-ops"
    );
    ensure!(
        c.get(1, &mpath(c, &conv, ts)).await?.ok(200)?["pinned"] == false,
        "still pinned"
    );
    Ok(())
}

async fn pin_rules(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let m = c.say(0, &conv, "x").await?;
    let r = c
        .put(
            1,
            &c.w(&format!("/conversations/{conv}/pins/{}", ts_of(&m))),
            json!({}),
        )
        .await?;
    ensure!(r.status == 403, "a non-member pinned: {}", r.status);
    let r = c
        .put(
            0,
            &c.w(&format!("/conversations/{conv}/pins/{}", ts_of(&m) + 7)),
            json!({}),
        )
        .await?;
    ensure!(
        r.status == 404,
        "pinning a missing message answered {}",
        r.status
    );
    let sys = c.history(0, &conv, "").await?["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| x["kind"] == "system")
        .cloned();
    if let Some(sys) = sys {
        let r = c
            .put(
                0,
                &c.w(&format!("/conversations/{conv}/pins/{}", ts_of(&sys))),
                json!({}),
            )
            .await?;
        ensure!(
            r.status == 400,
            "pinning a system message answered {}",
            r.status
        );
    }
    Ok(())
}

async fn bookmarks(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let base = c.w(&format!("/conversations/{conv}/bookmarks"));
    let mut s = c.live(1).await?;
    let mut ids = vec![];
    for i in 0..3 {
        let b = c
            .post(
                0,
                &base,
                json!({"title": format!("b{i}"), "url": format!("https://example.org/{i}")}),
            )
            .await?
            .ok(201)?;
        ensure!(
            b["position"] == i,
            "position {} for bookmark {i}",
            b["position"]
        );
        ids.push(b["id"].as_str().unwrap_or("").to_owned());
    }
    s.wait_ty("bookmarks_changed", |f| f["conversation"] == conv.as_str())
        .await?;
    let j = c
        .patch(0, &format!("{base}/{}", ids[2]), json!({"position": 0}))
        .await?;
    ensure!(j.status == 200, "patch answered {}", j.status);
    let l = c.get(1, &base).await?.ok(200)?;
    let order: Vec<&str> = l["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| b["id"].as_str())
        .collect();
    ensure!(
        order == [&ids[2], &ids[0], &ids[1]],
        "order after move {order:?}"
    );
    let pos: Vec<u64> = l["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| b["position"].as_u64())
        .collect();
    ensure!(pos == [0, 1, 2], "positions are not dense: {pos:?}");
    let r = c.delete(0, &format!("{base}/{}", ids[0])).await?;
    ensure!(r.status == 204, "delete answered {}", r.status);
    let r = c.delete(0, &format!("{base}/b_unknown")).await?;
    ensure!(r.status == 404, "unknown bookmark answered {}", r.status);
    Ok(())
}

async fn bookmark_validation(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let base = c.w(&format!("/conversations/{conv}/bookmarks"));
    for body in [
        json!({"title": "x", "url": "javascript:alert(1)"}),
        json!({"title": "", "url": "https://example.org"}),
        json!({"title": "x".repeat(101), "url": "https://example.org"}),
        json!({"title": "x", "url": "https://exa mple.org"}),
    ] {
        let r = c.post(0, &base, body.clone()).await?;
        ensure!(r.status == 400, "{body} answered {}", r.status);
    }
    c.post(
        0,
        &base,
        json!({"title": "mail", "url": "mailto:a@example.org"}),
    )
    .await?
    .ok(201)?;
    Ok(())
}

async fn saved(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let ts = ts_of(&c.say(0, &conv, "keep").await?);
    let mut mine = c.live(1).await?;
    let mut theirs = c.live(0).await?;
    let p = c.w(&format!("/saved/{conv}/{ts}"));
    let it = c.put(1, &p, json!({})).await?.ok(200)?;
    ensure!(
        it["state"] == "open" && it["message"]["ts"] == ts && it["saved_at"].is_u64(),
        "item {it}"
    );
    mine.wait_ty("saved_changed", |_| true).await?;
    ensure!(
        c.get(1, &mpath(c, &conv, ts)).await?.ok(200)?["saved"] == true,
        "saved flag for the saver"
    );
    ensure!(
        c.get(0, &mpath(c, &conv, ts)).await?.ok(200)?["saved"] == false,
        "saved flag leaked to another viewer"
    );
    let it = c.put(1, &p, json!({"state": "done"})).await?.ok(200)?;
    ensure!(it["state"] == "done", "state {it}");
    let r = c.put(1, &p, json!({"state": "banana"})).await?;
    ensure!(r.status == 400, "an unknown state answered {}", r.status);
    let l = c.get(1, &c.w("/saved?state=done")).await?.ok(200)?;
    ensure!(
        l["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["message"]["ts"] == ts)),
        "saved list {l}"
    );
    for _ in 0..2 {
        let r = c.delete(1, &p).await?;
        ensure!(r.status == 204, "delete answered {}", r.status);
    }
    let s = c.say(1, &conv, "sentinel").await?;
    theirs.wait_posted(ts_of(&s)).await?;
    ensure!(
        !theirs.seen.iter().any(|f| f["type"] == "saved_changed"),
        "saved_changed went to another user"
    );
    Ok(())
}

fn soon(secs: u64) -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
        + secs * 1_000_000
}

async fn scheduled(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let mut s = c.live(0).await?;
    let it = c
        .post(
            0,
            &c.w("/scheduled"),
            json!({"conversation": conv, "text": "later", "post_at": soon(3600)}),
        )
        .await?;
    let it = it.ok(201)?;
    let id = it["id"].as_str().unwrap_or("").to_owned();
    ensure!(it["text"] == "later" && it["failed"] != true, "item {it}");
    s.wait_ty("scheduled_changed", |_| true).await?;
    let l = c.get(0, &c.w("/scheduled")).await?.ok(200)?;
    ensure!(
        l["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["id"] == id.as_str())),
        "list {l}"
    );
    let other = c.get(1, &c.w("/scheduled")).await?.ok(200)?;
    ensure!(
        other["items"].as_array().is_some_and(Vec::is_empty)
            || !other["items"].to_string().contains(&id),
        "another user lists it"
    );
    c.patch(1, &c.w(&format!("/scheduled/{id}")), json!({"text": "x"}))
        .await?
        .err(404, "not_found")?;
    let e = c
        .patch(
            0,
            &c.w(&format!("/scheduled/{id}")),
            json!({"text": "edited"}),
        )
        .await?
        .ok(200)?;
    ensure!(e["text"] == "edited", "edited {e}");
    let m = c
        .post(0, &c.w(&format!("/scheduled/{id}/send")), json!({}))
        .await?
        .ok(201)?;
    ensure!(
        m["text"] == "edited" && m["conversation"] == conv.as_str(),
        "sent {m}"
    );
    let l = c.get(0, &c.w("/scheduled")).await?.ok(200)?;
    ensure!(
        !l["items"].to_string().contains(&id),
        "a sent item is still scheduled"
    );
    let it2 = c
        .post(
            0,
            &c.w("/scheduled"),
            json!({"conversation": conv, "text": "drop", "post_at": soon(3600)}),
        )
        .await?
        .ok(201)?;
    let r = c
        .delete(
            0,
            &c.w(&format!("/scheduled/{}", it2["id"].as_str().unwrap_or(""))),
        )
        .await?;
    ensure!(r.status == 204, "delete answered {}", r.status);
    Ok(())
}

async fn scheduled_bounds(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    for at in [soon(1), soon(130 * 86400)] {
        let r = c
            .post(
                0,
                &c.w("/scheduled"),
                json!({"conversation": conv, "text": "x", "post_at": at}),
            )
            .await?;
        let j = r.err(400, "invalid_request")?;
        ensure!(j["error"]["detail"]["field"] == "post_at", "detail {j}");
    }
    Ok(())
}

async fn reminders(c: &Ctx) -> Res {
    let mut s = c.live(0).await?;
    let r = c
        .post(0, &c.w("/reminders"), json!({"text": "past", "at": 1000}))
        .await?;
    ensure!(
        r.status == 400,
        "a reminder in the past answered {}",
        r.status
    );
    if !c.has_cap("reminders_for_others") {
        let r = c
            .post(
                0,
                &c.w("/reminders"),
                json!({"text": "x", "at": soon(3600), "user": c.uid(1)}),
            )
            .await?;
        ensure!(
            r.status == 403,
            "a reminder for another user answered {}",
            r.status
        );
    }
    let it = c
        .post(
            0,
            &c.w("/reminders"),
            json!({"text": "call back", "at": soon(3600)}),
        )
        .await?
        .ok(201)?;
    let id = it["id"].as_str().unwrap_or("").to_owned();
    ensure!(
        it["complete"] == false && it["user"] == c.uid(0),
        "reminder {it}"
    );
    s.wait_ty("reminders_changed", |_| true).await?;
    let l = c.get(0, &c.w("/reminders")).await?.ok(200)?;
    ensure!(l["items"].to_string().contains(&id), "not listed");
    let later = soon(7200);
    let sn = c
        .post(
            0,
            &c.w(&format!("/reminders/{id}/snooze")),
            json!({"at": later}),
        )
        .await?;
    ensure!(sn.status / 100 == 2, "snooze answered {}", sn.status);
    ensure!(sn.json()["at"] == later, "snoozed to {}", sn.json()["at"]);
    for _ in 0..2 {
        let d = c
            .post(0, &c.w(&format!("/reminders/{id}/complete")), json!({}))
            .await?
            .ok(200)?;
        ensure!(d["complete"] == true, "complete {d}");
    }
    let r = c.delete(0, &c.w(&format!("/reminders/{id}"))).await?;
    ensure!(r.status == 204, "delete answered {}", r.status);
    Ok(())
}

async fn emoji(c: &Ctx) -> Res {
    let name = c.uniq("emo").replace('-', "_");
    let f = upload(c, 0, "e.png", "image/png", png(16, 16)).await?;
    let mut s = c.live(1).await?;
    let e = c
        .post(0, &c.w("/emoji"), json!({"name": name, "file": f["id"]}))
        .await?
        .ok(201)?;
    ensure!(
        e["name"] == name.as_str() && e["url"].as_str().is_some_and(|u| u.starts_with(&c.api)),
        "emoji {e}"
    );
    s.wait_ty("emoji_changed", |_| true).await?;
    let alias = format!("{name}_alias");
    let a = c
        .post(0, &c.w("/emoji"), json!({"name": alias, "alias_for": name}))
        .await?
        .ok(201)?;
    ensure!(a["alias_for"] == name.as_str(), "alias {a}");
    c.post(0, &c.w("/emoji"), json!({"name": name, "alias_for": alias}))
        .await?
        .err(409, "conflict")?;
    let r = c
        .post(
            0,
            &c.w("/emoji"),
            json!({"name": "Bad Name", "alias_for": name}),
        )
        .await?;
    ensure!(
        r.status == 400,
        "an invalid emoji name answered {}",
        r.status
    );
    let l = c.get(1, &c.w("/emoji")).await?.ok(200)?;
    ensure!(l["items"].to_string().contains(&name), "not listed");
    let conv = c.channel(0, "channel", &[1]).await?;
    let ts = ts_of(&c.say(0, &conv, "x").await?);
    let r = c
        .put(
            0,
            &c.w(&format!(
                "/conversations/{conv}/messages/{ts}/reactions/{}",
                pct(&format!(":{name}:"))
            )),
            json!({}),
        )
        .await?;
    ensure!(
        r.status == 204,
        "reacting with a custom emoji answered {}",
        r.status
    );
    let r = c.delete(0, &c.w(&format!("/emoji/{name}"))).await?;
    ensure!(r.status == 204, "delete answered {}", r.status);
    let l = c.get(1, &c.w("/emoji")).await?.ok(200)?;
    ensure!(
        !l["items"].to_string().contains(&alias),
        "the alias outlived its emoji"
    );
    Ok(())
}

async fn calls(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let mut s = c.live(1).await?;
    let r = c
        .post(0, &c.w(&format!("/conversations/{conv}/calls")), json!({}))
        .await?;
    let j = r.ok(201)?;
    ensure!(
        j["call"]["conversation"] == conv.as_str()
            && ((j["join"]["url"].is_string() && j["join"]["token"].is_string())
                || j["join"]["transports"]
                    .as_array()
                    .is_some_and(|t| !t.is_empty())),
        "call {j}"
    );
    let id = j["call"]["id"].as_str().unwrap_or("").to_owned();
    s.wait_ty("call_started", |f| f["call"]["id"] == id.as_str())
        .await?;
    let j2 = c
        .post(1, &c.w(&format!("/conversations/{conv}/calls")), json!({}))
        .await?
        .ok(200)?;
    ensure!(j2["call"]["id"] == id.as_str(), "a second call started");
    for u in [1, 0] {
        let r = c
            .post(u, &c.w(&format!("/calls/{id}/leave")), json!({}))
            .await?;
        ensure!(r.status == 204, "leave answered {}", r.status);
    }
    s.wait_ty("call_ended", |f| f["call_id"] == id.as_str())
        .await?;
    Ok(())
}

/// Opens the media socket at `url` and sends `first` (the ticket).
pub(super) async fn media_socket(
    url: &str,
    first: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    String,
> {
    use futures_util::SinkExt;
    let wait = std::time::Duration::from_secs(10);
    let (mut s, _) = tokio::time::timeout(wait, tokio_tungstenite::connect_async(url))
        .await
        .map_err(|_| "media socket upgrade timed out".to_owned())?
        .map_err(|e| format!("media socket upgrade: {e}"))?;
    s.send(tokio_tungstenite::tungstenite::Message::Text(first.into()))
        .await
        .map_err(|e| e.to_string())?;
    Ok(s)
}

/// What the media socket does next: `Ok(None)` for a packet, `Ok(Some(code))`
/// for a close.
async fn media_next(
    s: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Result<Option<u16>, String> {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    let wait = std::time::Duration::from_secs(10);
    loop {
        match tokio::time::timeout(wait, s.next())
            .await
            .map_err(|_| "the media socket said nothing".to_owned())?
        {
            Some(Ok(Message::Binary(_))) => return Ok(None),
            Some(Ok(Message::Close(f))) => return Ok(Some(f.map_or(1005, |f| u16::from(f.code)))),
            Some(Ok(_)) => {}
            Some(Err(_)) | None => return Ok(Some(1006)),
        }
    }
}

async fn calls_relay(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let r = c
        .post(0, &c.w(&format!("/conversations/{conv}/calls")), json!({}))
        .await?;
    let j = r.ok(201)?;
    let join = &j["join"];
    ensure!(
        join["url"].is_null() && join["token"].is_null(),
        "a relay answer has no url and no token: {join}"
    );
    let ts = join["transports"].as_array().cloned().unwrap_or_default();
    ensure!(!ts.is_empty(), "no transports: {join}");
    for t in &ts {
        ensure!(
            matches!(t["kind"].as_str(), Some("websocket" | "webtransport"))
                && t["url"].is_string()
                && t["ticket"].as_str().is_some_and(|k| k.len() >= 32),
            "transport {t}"
        );
    }
    ensure!(
        ts.last().is_some_and(|t| t["kind"] == "websocket"),
        "WebSocket is always listed, last: {ts:?}"
    );
    let l = &join["limits"];
    ensure!(
        ["max_bitrate_kbps", "video", "screen"]
            .iter()
            .all(|k| l[k].is_u64()),
        "limits {l}"
    );
    let ws = ts.last().cloned().unwrap_or_default();
    let (url, ticket) = (
        ws["url"].as_str().unwrap_or_default(),
        ws["ticket"].as_str().unwrap_or_default(),
    );
    let invented = "z".repeat(43);
    let mut bad = media_socket(url, &invented).await?;
    ensure!(
        media_next(&mut bad).await? == Some(4020),
        "an invented ticket closes the socket with 4020"
    );
    let mut good = media_socket(url, ticket).await?;
    ensure!(
        media_next(&mut good).await?.is_none(),
        "a good ticket opens the media socket"
    );
    let mut again = media_socket(url, ticket).await?;
    ensure!(
        media_next(&mut again).await? == Some(4020),
        "a ticket works once"
    );
    let id = j["call"]["id"].as_str().unwrap_or("").to_owned();
    let r = c
        .post(0, &c.w(&format!("/calls/{id}/leave")), json!({}))
        .await?;
    ensure!(r.status == 204, "leave answered {}", r.status);
    Ok(())
}

async fn calls_reactions(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1, 2]).await?;
    let r = c
        .post(0, &c.w(&format!("/conversations/{conv}/calls")), json!({}))
        .await?;
    let j = r.ok(201)?;
    let id = id_of(&j["call"]);
    c.post(1, &c.w(&format!("/calls/{id}/join")), json!({}))
        .await?
        .ok(200)?;
    let mut mine = c.live(1).await?;
    let mut outsider = c.live(2).await?;
    let p = c.w(&format!("/calls/{id}/reactions"));
    let r = c.post(0, &p, json!({"emoji": "👍"})).await?;
    ensure!(r.status == 204, "reaction answered {}", r.status);
    let f = mine
        .wait_ty("call_reaction", |f| f["call"] == id.as_str())
        .await?;
    ensure!(
        f["user"] == c.uid(0) && f["emoji"] == "👍" && f["ts"].is_u64(),
        "frame {f}"
    );
    // The conversation's members outside the call never see it.
    let seen = outsider.drain().await;
    ensure!(
        !seen.iter().any(|f| f["type"] == "call_reaction"),
        "an outsider saw the reaction: {seen:?}"
    );
    // An empty emoji is a bad request naming the field.
    let r = c.post(0, &p, json!({"emoji": ""})).await?;
    ensure!(
        r.status == 400 && r.json()["error"]["detail"]["field"] == "emoji",
        "empty emoji: {} {}",
        r.status,
        r.text()
    );
    // Someone in the conversation but not in the call may not react.
    c.post(2, &p, json!({"emoji": "👋"}))
        .await?
        .err(403, "forbidden")?;
    // An unknown call is not found.
    c.post(
        0,
        &c.w("/calls/ca_unknown/reactions"),
        json!({"emoji": "👋"}),
    )
    .await?
    .err(404, "not_found")?;
    // Five at once, then the sixth is rate limited.
    for n in 0..4 {
        let r = c.post(0, &p, json!({"emoji": format!("r{n}")})).await?;
        ensure!(r.status == 204, "reaction {n} answered {}", r.status);
    }
    c.post(0, &p, json!({"emoji": "over"}))
        .await?
        .err(429, "rate_limited")?;
    c.post(0, &c.w(&format!("/calls/{id}/leave")), json!({}))
        .await?
        .ok(204)?;
    Ok(())
}

async fn calls_remove(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1, 2]).await?;
    let r = c
        .post(0, &c.w(&format!("/conversations/{conv}/calls")), json!({}))
        .await?;
    let j = r.ok(201)?;
    let id = id_of(&j["call"]);
    for u in [1, 2] {
        c.post(u, &c.w(&format!("/calls/{id}/join")), json!({}))
            .await?
            .ok(200)?;
    }
    let drop = |u: usize| c.w(&format!("/calls/{id}/participants/{}", c.uid(u)));
    // A participant who did not start the call and is not a manager may not.
    c.delete(2, &drop(1)).await?.err(403, "forbidden")?;
    // A person not in the call is not found, even for the starter.
    c.delete(0, &c.w(&format!("/calls/{id}/participants/u_nobody")))
        .await?
        .err(404, "not_found")?;
    // The starter removes someone, who is told who did it.
    let mut w = c.live(1).await?;
    c.delete(0, &drop(1)).await?.ok(204)?;
    let f = w
        .wait_ty("call_participant_removed", |f| f["call_id"] == id.as_str())
        .await?;
    ensure!(
        f["user"] == c.uid(1) && f["by"] == c.uid(0) && f["conversation"] == conv.as_str(),
        "frame {f}"
    );
    let call = c.get(1, &c.w(&format!("/calls/{id}"))).await?.ok(200)?;
    ensure!(
        !call["participants"]
            .as_array()
            .is_some_and(|p| p.iter().any(|u| u == c.uid(1))),
        "still a participant: {call}"
    );
    // Removing them again is not finding a participant; they join again.
    c.delete(0, &drop(1)).await?.err(404, "not_found")?;
    c.post(1, &c.w(&format!("/calls/{id}/join")), json!({}))
        .await?
        .ok(200)?;
    // A manager of the conversation removes without having started the call.
    let role = c.w(&format!("/conversations/{conv}/members/{}", c.uid(1)));
    c.patch(0, &role, json!({"role": "manager"}))
        .await?
        .ok(200)?;
    c.delete(1, &drop(2)).await?.ok(204)?;
    c.post(2, &c.w(&format!("/calls/{id}/join")), json!({}))
        .await?
        .ok(200)?;
    c.post(0, &c.w(&format!("/calls/{id}/leave")), json!({}))
        .await?
        .ok(204)?;
    Ok(())
}

/// Opens the guest socket and sends its secret.
pub(super) async fn guest_socket(
    c: &Ctx,
    secret: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    String,
> {
    use futures_util::SinkExt;
    let url = format!("{}/v1/call-guests/socket", c.api.replacen("http", "ws", 1));
    let wait = std::time::Duration::from_secs(10);
    let (mut s, _) = tokio::time::timeout(wait, tokio_tungstenite::connect_async(&url))
        .await
        .map_err(|_| "guest socket upgrade timed out".to_owned())?
        .map_err(|e| format!("guest socket upgrade: {e}"))?;
    s.send(tokio_tungstenite::tungstenite::Message::Text(
        json!({ "guest_secret": secret }).to_string().into(),
    ))
    .await
    .map_err(|e| e.to_string())?;
    Ok(s)
}

/// The next JSON frame of the guest socket, or `None` on close.
pub(super) async fn guest_next(
    s: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Option<serde_json::Value> {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::Message;
    loop {
        match tokio::time::timeout(std::time::Duration::from_secs(5), s.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => {
                return serde_json::from_str::<serde_json::Value>(t.as_str()).ok();
            }
            Ok(Some(Ok(Message::Binary(b)))) => {
                return serde_json::from_slice::<serde_json::Value>(&b).ok();
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(Some(Err(_))) | Ok(None) | Err(_) => return None,
            Ok(Some(Ok(_))) => {}
        }
    }
}

async fn calls_guest_links(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let j = c
        .post(0, &c.w(&format!("/conversations/{conv}/calls")), json!({}))
        .await?
        .ok(201)?;
    let id = id_of(&j["call"]);
    let p = c.w(&format!("/calls/{id}/guest-links"));
    let made = c.post(0, &p, json!({})).await?.ok(201)?;
    ensure!(
        made["id"].is_string()
            && made["url"]
                .as_str()
                .is_some_and(|u| u.contains("/call/") && u.len() > 10)
            && made["expires"].is_u64()
            && made["max_uses"] == 10,
        "link {made}"
    );
    let l = c.get(0, &p).await?.ok(200)?;
    ensure!(
        l["items"].as_array().is_some_and(|a| a.len() == 1)
            && l["items"][0]["id"] == made["id"]
            && l["items"][0]["uses"] == 0
            && l["items"][0]["max_uses"] == 10
            && l["items"][0]["revoked"] == false
            && l["items"][0]["url"].is_null(),
        "the listing keeps no code: {l}"
    );
    let one = c.w(&format!(
        "/calls/{id}/guest-links/{}",
        made["id"].as_str().unwrap_or_default()
    ));
    c.delete(0, &one).await?.ok(204)?;
    let l = c.get(0, &p).await?.ok(200)?;
    ensure!(l["items"][0]["revoked"] == true, "revoked: {l}");
    c.delete(0, &one).await?.err(404, "not_found")?;
    c.get(0, &c.w("/calls/ca_unknown/guest-links"))
        .await?
        .err(404, "not_found")?;
    c.post(0, &c.w(&format!("/calls/{id}/leave")), json!({}))
        .await?
        .ok(204)?;
    Ok(())
}

async fn calls_guests(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let j = c
        .post(0, &c.w(&format!("/conversations/{conv}/calls")), json!({}))
        .await?
        .ok(201)?;
    let id = id_of(&j["call"]);
    let made = c
        .post(0, &c.w(&format!("/calls/{id}/guest-links")), json!({}))
        .await?
        .ok(201)?;
    let code = made["url"]
        .as_str()
        .and_then(|u| u.rsplit('/').next())
        .unwrap_or_default()
        .to_owned();
    let mut live = c.live(0).await?;
    // An unknown code is not found, with no account.
    c.send(
        None,
        "POST",
        "/v1/call-guests/not-a-code",
        Some(json!({"display_name": "Nobody"})),
    )
    .await?
    .err(404, "not_found")?;
    let r = c
        .send(
            None,
            "POST",
            &format!("/v1/call-guests/{code}"),
            Some(json!({"display_name": "Guesty"})),
        )
        .await?
        .ok(201)?;
    let guest = r["guest_id"].as_str().unwrap_or_default().to_owned();
    let secret = r["guest_secret"].as_str().unwrap_or_default().to_owned();
    ensure!(guest.starts_with("cg_") && secret.len() >= 32, "guest {r}");
    let mut gs = guest_socket(c, &secret).await?;
    let f = guest_next(&mut gs).await.ok_or("no guest frame")?;
    ensure!(
        f["type"] == "waiting" && f["guest"] == guest.as_str(),
        "first frame {f}"
    );
    let f = live
        .wait_ty("call_guest_waiting", |f| f["guest"] == guest.as_str())
        .await?;
    ensure!(f["display_name"] == "Guesty", "waiting event {f}");
    c.post(
        0,
        &c.w(&format!("/calls/{id}/guests/{guest}/admit")),
        json!({}),
    )
    .await?
    .ok(204)?;
    let mut admitted = None;
    for _ in 0..6 {
        let Some(f) = guest_next(&mut gs).await else {
            break;
        };
        if f["type"] == "admitted" {
            admitted = Some(f);
            break;
        }
    }
    let admitted = admitted.ok_or("no admitted frame")?;
    ensure!(
        admitted["guest"] == guest.as_str() && admitted["limits"]["video"].is_u64(),
        "admitted {admitted}"
    );
    let t = admitted["transports"]
        .as_array()
        .and_then(|ts| ts.iter().find(|t| t["kind"] == "websocket"))
        .cloned()
        .ok_or("no websocket transport")?;
    let mut media = media_socket(
        t["url"].as_str().unwrap_or_default(),
        t["ticket"].as_str().unwrap_or_default(),
    )
    .await?;
    ensure!(
        media_next(&mut media).await?.is_none(),
        "a guest ticket opens the media socket"
    );
    // The secret is no bearer token.
    c.send_token(&secret, "GET", &c.w("/calls"), None)
        .await?
        .err(401, "unauthenticated")?;
    // A member in the call removes the guest; the media closes at once.
    c.delete(0, &c.w(&format!("/calls/{id}/guests/{guest}")))
        .await?
        .ok(204)?;
    ensure!(
        media_next(&mut media).await? == Some(4023),
        "removal closes the media"
    );
    c.post(0, &c.w(&format!("/calls/{id}/leave")), json!({}))
        .await?
        .ok(204)?;
    Ok(())
}

async fn drafts(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let p = c.w(&format!("/conversations/{conv}/draft"));
    let mut mine = c.live(0).await?;
    let mut theirs = c.live(1).await?;
    let d1 = c.put(0, &p, json!({"text": "one"})).await?.ok(200)?;
    ensure!(d1["revision"] == 1 && d1["text"] == "one", "draft {d1}");
    let e = mine
        .wait_ty("draft_changed", |f| f["conversation"] == conv.as_str())
        .await?;
    ensure!(e["draft"]["revision"] == 1, "event {e}");
    let d2 = c
        .put(0, &p, json!({"text": "two", "revision": 1}))
        .await?
        .ok(200)?;
    ensure!(d2["revision"] == 2, "revision {d2}");
    let j = c
        .put(0, &p, json!({"text": "stale", "revision": 1}))
        .await?
        .err(409, "conflict")?;
    ensure!(
        j["error"]["detail"]["draft"]["text"] == "two",
        "conflict detail {j}"
    );
    let j = c
        .put(0, &p, json!({"text": "x"}))
        .await?
        .err(409, "conflict")?;
    ensure!(
        j["error"]["detail"]["draft"]["text"] == "two",
        "conflict without revision {j}"
    );
    ensure!(c.get(0, &p).await?.ok(200)?["text"] == "two", "get");
    c.get(1, &p).await?.err(404, "not_found")?;
    let l = c.get(0, &c.w("/drafts")).await?.ok(200)?;
    ensure!(l["items"].to_string().contains(&conv), "drafts list {l}");
    for _ in 0..2 {
        let r = c.delete(0, &p).await?;
        ensure!(r.status == 204, "delete answered {}", r.status);
    }
    let s = c.say(0, &conv, "sentinel").await?;
    theirs.wait_posted(ts_of(&s)).await?;
    ensure!(
        !theirs.seen.iter().any(|f| f["type"] == "draft_changed"),
        "draft_changed went to another user"
    );
    Ok(())
}

async fn draft_post(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let p = c.w(&format!("/conversations/{conv}/draft"));
    let d = c.put(0, &p, json!({"text": "to send"})).await?.ok(200)?;
    c.post_body(0, &conv, json!({"text": "to send", "draft_id": d["id"]}))
        .await?
        .ok(201)?;
    c.get(0, &p).await?.err(404, "not_found")?;
    Ok(())
}

async fn stars(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let mut s = c.live(0).await?;
    let p = c.w(&format!("/conversations/{conv}/star"));
    for _ in 0..2 {
        let r = c.put(0, &p, json!({})).await?;
        ensure!(r.status == 204, "star answered {}", r.status);
    }
    let e = s.wait_ty("stars_changed", |_| true).await?;
    ensure!(e["starred"].to_string().contains(&conv), "event {e}");
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    ensure!(
        b["prefs"]["starred"].to_string().contains(&conv),
        "bootstrap prefs.starred {}",
        b["prefs"]["starred"]
    );
    let r = c.delete(0, &p).await?;
    ensure!(r.status == 204, "unstar answered {}", r.status);
    Ok(())
}

async fn sections(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let mut s = c.live(0).await?;
    let a = c
        .post(
            0,
            &c.w("/sections"),
            json!({"name": "A", "conversations": [conv]}),
        )
        .await?
        .ok(201)?;
    let b = c
        .post(0, &c.w("/sections"), json!({"name": "B"}))
        .await?
        .ok(201)?;
    s.wait_ty("sections_changed", |_| true).await?;
    let (ia, ib) = (
        a["id"].as_str().unwrap_or("").to_owned(),
        b["id"].as_str().unwrap_or("").to_owned(),
    );
    let moved = c
        .patch(
            0,
            &c.w(&format!("/sections/{ib}")),
            json!({"conversations": [conv], "collapsed": true}),
        )
        .await?
        .ok(200)?;
    ensure!(moved["collapsed"] == true, "patch {moved}");
    let l = c.get(0, &c.w("/sections")).await?.ok(200)?;
    let owner = l["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|x| x["conversations"].to_string().contains(&conv))
        .count();
    ensure!(owner == 1, "a conversation sits in {owner} sections");
    let r = c
        .put(0, &c.w("/sections/order"), json!({"ids": [ib]}))
        .await?;
    ensure!(r.status == 400, "a partial order answered {}", r.status);
    let r = c
        .put(0, &c.w("/sections/order"), json!({"ids": [ib, ia]}))
        .await?;
    ensure!(r.status == 204, "order answered {}", r.status);
    let r = c.post(0, &c.w("/sections"), json!({"name": ""})).await?;
    ensure!(r.status == 400, "an empty name answered {}", r.status);
    for id in [&ia, &ib] {
        let r = c.delete(0, &c.w(&format!("/sections/{id}"))).await?;
        ensure!(r.status == 204, "delete answered {}", r.status);
    }
    Ok(())
}

async fn forward(c: &Ctx) -> Res {
    let src = c.channel(0, "private", &[1]).await?;
    let m = c.say(0, &src, "original").await?;
    let dst = c.channel(1, "channel", &[0, 2]).await?;
    let f = c
        .post_body(
            1,
            &dst,
            json!({"forwarded": {"conversation": src, "ts": m["ts"]}}),
        )
        .await?
        .ok(201)?;
    ensure!(
        f["forwarded"]["state"] == "ok" && f["forwarded"]["message"]["text"] == "original",
        "forward {}",
        f["forwarded"]
    );
    let seen = c.get(2, &mpath(c, &dst, ts_of(&f))).await?.ok(200)?;
    ensure!(
        seen["forwarded"]["state"] == "no_access" && seen["forwarded"]["ts"] == 0,
        "no_access view {}",
        seen["forwarded"]
    );
    ensure!(
        !seen.to_string().contains("original"),
        "the source text leaked to a non-reader"
    );
    let r = c
        .post_body(
            2,
            &dst,
            json!({"forwarded": {"conversation": src, "ts": m["ts"]}}),
        )
        .await?;
    ensure!(
        r.status == 404,
        "forwarding an unreadable message answered {}",
        r.status
    );
    c.delete(0, &mpath(c, &src, ts_of(&m))).await?;
    let gone = c.get(1, &mpath(c, &dst, ts_of(&f))).await?.ok(200)?;
    ensure!(
        gone["forwarded"]["state"] == "deleted",
        "deleted view {}",
        gone["forwarded"]
    );
    Ok(())
}

async fn permalinks(c: &Ctx) -> Res {
    let private = c.channel(0, "private", &[1]).await?;
    let m = c.say(0, &private, "linked").await?;
    let uuid = m["uuid"].as_str().unwrap_or("").to_owned();
    let j = c.get(1, &format!("/v1/permalinks/{uuid}")).await?.ok(200)?;
    ensure!(
        j["conversation"] == private.as_str()
            && j["ts"] == m["ts"]
            && j["workspace"] == c.ws.as_str(),
        "permalink {j}"
    );
    c.get(2, &format!("/v1/permalinks/{uuid}"))
        .await?
        .err(404, "not_found")?;
    c.delete(0, &mpath(c, &private, ts_of(&m))).await?;
    c.get(1, &format!("/v1/permalinks/{uuid}"))
        .await?
        .err(404, "not_found")?;
    if let Some(t) = c.discovery["permalink"].as_str() {
        let url = t.replace("{uuid}", &uuid);
        let r = c.http.get(&url).send().await.map_err(|e| e.to_string())?;
        ensure!(
            r.status().as_u16() == 302,
            "GET {url} answered {}",
            r.status()
        );
        let l = r
            .headers()
            .get("location")
            .and_then(|l| l.to_str().ok())
            .unwrap_or("");
        ensure!(l.starts_with("parla://m/"), "redirect to `{l}`");
    }
    Ok(())
}

async fn keywords(c: &Ctx) -> Res {
    let kw = c.uniq("kw").replace('-', "");
    let p = c.w("/prefs/keywords");
    let j = c
        .put(1, &p, json!({"keywords": [kw, kw.to_uppercase(), "  "]}))
        .await?
        .ok(200)?;
    ensure!(
        j["keywords"] == json!([kw]),
        "normalised keywords {}",
        j["keywords"]
    );
    let conv = c.channel(0, "channel", &[1]).await?;
    c.say(0, &conv, &format!("prefix{kw} is not a whole word"))
        .await?;
    ensure!(
        c.conv(1, &conv).await?["mentions"] == 0,
        "a partial word matched"
    );
    c.say(0, &conv, &format!("about {kw}, please")).await?;
    ensure!(
        c.conv(1, &conv).await?["mentions"] == 1,
        "a whole-word keyword did not count"
    );
    ensure!(
        c.conv(0, &conv).await?["mentions"] == 0,
        "the author counted"
    );
    let r = c.put(1, &p, json!({"keywords": vec!["k"; 51].iter().enumerate().map(|(i, k)| format!("{k}{i}")).collect::<Vec<_>>()})).await?;
    ensure!(
        r.status == 200 || r.status == 400,
        "51 keywords answered {}",
        r.status
    );
    c.put(1, &p, json!({"keywords": []})).await?.ok(200)?;
    Ok(())
}

async fn email_prefs(c: &Ctx) -> Res {
    let p = c.w("/prefs/email");
    let r = c.put(0, &p, json!({"mode": "sometimes"})).await?;
    ensure!(r.status == 400, "an unknown mode answered {}", r.status);
    let r = c
        .put(0, &p, json!({"mode": "mentions", "delay_s": 5}))
        .await?;
    ensure!(r.status == 400, "delay_s 5 answered {}", r.status);
    let r = c.put(0, &p, json!({"mode": "off"})).await?;
    ensure!(
        r.status == 200 || r.status == 204,
        "mode off answered {}",
        r.status
    );
    Ok(())
}

async fn reminders_others(c: &Ctx) -> Res {
    let r = c
        .post(
            0,
            &c.w("/reminders"),
            json!({"text": "for you", "at": soon(3600), "user": c.uid(1)}),
        )
        .await?
        .ok(201)?;
    let id = r["id"].as_str().unwrap_or("").to_owned();
    ensure!(
        r["user"] == c.uid(1) && r["creator"] == c.uid(0),
        "reminder {r}"
    );
    let theirs = c.get(1, &c.w("/reminders")).await?.ok(200)?;
    ensure!(theirs["items"].to_string().contains(&id), "target list");
    let mine = c.get(0, &c.w("/reminders")).await?.ok(200)?;
    ensure!(
        !mine["items"].to_string().contains(&id),
        "setter's own list"
    );
    let set = c.get(0, &c.w("/reminders?set=by_me")).await?.ok(200)?;
    ensure!(set["items"].to_string().contains(&id), "set by me list");
    let d = c.delete(0, &c.w(&format!("/reminders/{id}"))).await?;
    ensure!(d.status == 204, "setter delete answered {}", d.status);
    let theirs = c.get(1, &c.w("/reminders")).await?.ok(200)?;
    ensure!(!theirs["items"].to_string().contains(&id), "still listed");
    let r = c
        .post(
            0,
            &c.w("/reminders"),
            json!({"text": "x", "at": soon(3600), "user": "u_nobody"}),
        )
        .await?;
    ensure!(r.status == 404, "unknown target answered {}", r.status);
    Ok(())
}
