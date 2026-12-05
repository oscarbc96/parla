//! Webinars of P§9.5.5 (`call_webinars`): a call of a channel with a stage
//! and an audience. User 0 hosts, user 1 is a panelist, user 2 joins as an
//! attendee.

use serde_json::{Value, json};

use super::control::{AUDIO, opened, packet, send, until, websocket};
use super::kept::media_socket;
use crate::ctx::{Ctx, id_of};
use crate::{Res, chk, ensure};

pub fn reg(v: &mut Vec<crate::Check>) {
    chk!(
        v,
        "P9.5.5-webinar-audience",
        Must,
        Some("call_webinars"),
        3,
        "a webinar starts with its stage roles; an attendee joins counted in `webinar.attendees`, not in `participants`, and may set only a hand",
        audience
    );
    chk!(
        v,
        "P9.5.5-webinar-roles",
        Must,
        Some("call_webinars"),
        3,
        "a host brings an attendee on stage; a panelist changes nobody else; the last host stays",
        roles
    );
    chk!(
        v,
        "P9.5.5-webinar-qa",
        Must,
        Some("call_webinars"),
        3,
        "anyone in a webinar asks questions; nobody votes for their own; only the stage answers or dismisses",
        qa
    );
    chk!(
        v,
        "P9.5.5-webinar-relay",
        Must,
        Some("call_webinars"),
        3,
        "an attendee's media reaches nobody; the stage's reaches the attendee",
        relay
    );
}

/// A join or a start, waiting out the per-person join limit (P§6.7: ten a
/// minute in the reference server). The suite runs with three users, and by
/// the webinar checks the call checks before them may have spent it; a
/// client honours `Retry-After` and tries again, so these checks do too.
/// Waits at most 30 s for one request (the bucket refills one join every
/// 6 s), within the check's own time limit, then answers the last 429.
async fn joined(c: &Ctx, u: usize, path: &str, body: Value) -> Result<crate::ctx::R, crate::Fail> {
    let mut waited = 0;
    loop {
        let r = c.post(u, path, body.clone()).await?;
        let after = r
            .header("retry-after")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(1)
            .clamp(1, 30);
        if r.status != 429 || waited + after > 30 {
            return Ok(r);
        }
        tokio::time::sleep(std::time::Duration::from_secs(after)).await;
        waited += after;
    }
}

/// User 0 starts a webinar in a new channel with user 1 named a panelist;
/// user 1 joins on stage, user 2 as an attendee. `(call, start, 1's, 2's)`.
async fn start(c: &Ctx) -> Result<(String, Value, Value, Value), crate::Fail> {
    let conv = c.channel(0, "channel", &[1, 2]).await?;
    let started = joined(
        c,
        0,
        &c.w(&format!("/conversations/{conv}/calls")),
        json!({ "webinar": { "panelists": [c.uid(1)] } }),
    )
    .await?
    .ok(201)?;
    let id = id_of(&started["call"]);
    let join = c.w(&format!("/calls/{id}/join"));
    let j1 = joined(c, 1, &join, json!({})).await?.ok(200)?;
    let j2 = joined(c, 2, &join, json!({})).await?.ok(200)?;
    Ok((id, started, j1, j2))
}

async fn end(c: &Ctx, id: &str) -> Res {
    for u in [2, 1, 0] {
        c.post(u, &c.w(&format!("/calls/{id}/leave")), json!({}))
            .await?;
    }
    Ok(())
}

async fn audience(c: &Ctx) -> Res {
    let (id, started, j1, j2) = start(c).await?;
    ensure!(
        started["call"]["kind"] == "webinar" && started["join"]["role"] == "host",
        "the starter hosts a webinar: {}",
        started["join"]
    );
    ensure!(
        started["call"]["webinar"]["roles"][c.uid(1)] == "panelist",
        "the panelist named has a stage role: {}",
        started["call"]["webinar"]
    );
    ensure!(j1["join"]["role"] == "panelist", "named: on stage");
    ensure!(j2["join"]["role"] == "attendee", "not named: an attendee");
    let call = c.get(0, &c.w(&format!("/calls/{id}"))).await?.ok(200)?;
    let listed = call["participants"]
        .as_array()
        .is_some_and(|p| p.iter().any(|u| u == c.uid(2)));
    ensure!(!listed, "an attendee is not in participants: {call}");
    ensure!(
        call["webinar"]["attendees"] == 1,
        "the attendee is counted: {}",
        call["webinar"]
    );
    let r = c
        .put(
            2,
            &c.w(&format!("/calls/{id}/state")),
            json!({ "camera": true }),
        )
        .await?
        .err(403, "forbidden")?;
    ensure!(
        r["error"]["detail"]["role"] == "attendee",
        "the refusal names the role: {r}"
    );
    c.put(
        2,
        &c.w(&format!("/calls/{id}/state")),
        json!({ "hand": true }),
    )
    .await?
    .ok(204)?;
    c.get(2, &c.w(&format!("/calls/{id}/attendees")))
        .await?
        .err(403, "forbidden")?;
    end(c, &id).await
}

async fn roles(c: &Ctx) -> Res {
    let (id, _, _, _) = start(c).await?;
    let role = |u: usize| c.w(&format!("/calls/{id}/roles/{}", c.uid(u)));
    c.put(1, &role(2), json!({ "role": "panelist" }))
        .await?
        .err(403, "forbidden")?;
    c.put(0, &role(2), json!({ "role": "panelist" }))
        .await?
        .ok(204)?;
    let call = c.get(0, &c.w(&format!("/calls/{id}"))).await?.ok(200)?;
    let on = call["participants"]
        .as_array()
        .is_some_and(|p| p.iter().any(|u| u == c.uid(2)));
    ensure!(on, "a promoted attendee is on the stage: {call}");
    let r = c
        .put(0, &role(0), json!({ "role": "attendee" }))
        .await?
        .err(409, "conflict")?;
    ensure!(
        r["error"]["detail"]["reason"] == "last_host",
        "the reason is the last host: {r}"
    );
    c.put(1, &role(1), json!({ "role": "attendee" }))
        .await?
        .ok(204)?;
    end(c, &id).await
}

async fn qa(c: &Ctx) -> Res {
    let (id, _, _, _) = start(c).await?;
    let qs = c.w(&format!("/calls/{id}/questions"));
    let q = c
        .post(2, &qs, json!({ "text": "A question from the audience" }))
        .await?
        .ok(201)?;
    ensure!(
        q["state"] == "open" && q["mine"] == true,
        "a new question: {q}"
    );
    let qid = id_of(&q);
    let r = c
        .put(2, &format!("{qs}/{qid}/vote"), json!({}))
        .await?
        .err(409, "conflict")?;
    ensure!(r["error"]["detail"]["reason"] == "own", "own vote: {r}");
    c.put(1, &format!("{qs}/{qid}/vote"), json!({}))
        .await?
        .ok(204)?;
    c.patch(2, &format!("{qs}/{qid}"), json!({ "state": "answered" }))
        .await?
        .err(403, "forbidden")?;
    c.patch(1, &format!("{qs}/{qid}"), json!({ "state": "answered" }))
        .await?
        .ok(200)?;
    let list = c.get(2, &qs).await?.ok(200)?;
    ensure!(
        list["items"][0]["votes"] == 1 && list["items"][0]["state"] == "answered",
        "the list shows votes and state: {list}"
    );
    end(c, &id).await
}

async fn relay(c: &Ctx) -> Res {
    if !c.has_cap("calls_relay") {
        crate::skip!("capability `calls_relay` not advertised");
    }
    let (id, started, _, j2) = start(c).await?;
    let (ua, ta) = websocket(&started["join"])?;
    let (uc, tc) = websocket(&j2["join"])?;
    let mut host = media_socket(&ua, &ta).await?;
    opened(&mut host).await?;
    let mut att = media_socket(&uc, &tc).await?;
    opened(&mut att).await?;
    send(&mut att, packet(AUDIO, "", b"from the audience")).await?;
    send(&mut host, packet(AUDIO, "", b"from the stage")).await?;
    until(&mut att, "the stage's audio at the attendee", |g| {
        g.data == b"from the stage"
    })
    .await?;
    // Promoted, the attendee's audio goes; what it sent before never did.
    c.put(
        0,
        &c.w(&format!("/calls/{id}/roles/{}", c.uid(2))),
        json!({ "role": "panelist" }),
    )
    .await?
    .ok(204)?;
    send(&mut att, packet(AUDIO, "", b"from the stage now")).await?;
    let seen = until(&mut host, "the promoted attendee's audio", |g| {
        g.data == b"from the stage now"
    })
    .await?;
    ensure!(
        seen.iter().all(|g| g.data != b"from the audience"),
        "an attendee's audio reached the stage"
    );
    end(c, &id).await
}
