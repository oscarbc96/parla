//! P6 conventions: errors, identifiers, time, idempotency, pagination.

use std::collections::HashSet;

use serde_json::json;

use crate::ctx::{Ctx, ts_of};
use crate::{Check, Res, chk, ensure};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P6.4-error-body",
        Must,
        None,
        1,
        "an error body is { error: { code, message } }",
        error_body
    );
    chk!(
        v,
        "P6.4-unknown-workspace",
        Must,
        None,
        1,
        "an unknown workspace is 404 not_found",
        unknown_workspace
    );
    chk!(
        v,
        "P6.4-invalid-json",
        Must,
        None,
        1,
        "a body that is not JSON is 400 invalid_request",
        invalid_json
    );
    chk!(
        v,
        "P6.4-wrong-type",
        Must,
        None,
        1,
        "a field of the wrong type is 400 invalid_request",
        wrong_type
    );
    chk!(
        v,
        "P6.4-not-found-conversation",
        Must,
        None,
        1,
        "an unknown conversation is 404 not_found",
        no_conversation
    );
    chk!(
        v,
        "P6.4-conflict",
        Must,
        None,
        1,
        "a taken channel name is 409 conflict",
        conflict
    );
    chk!(
        v,
        "P6.4-too-large",
        Must,
        None,
        1,
        "a message over limits.message_bytes is 413 too_large",
        too_large
    );
    chk!(
        v,
        "P6.2-ids",
        Must,
        None,
        1,
        "ids are at most 64 characters of [A-Za-z0-9_-]",
        ids
    );
    chk!(
        v,
        "P6.3-ts-microseconds",
        Must,
        None,
        1,
        "ts is an integer count of microseconds near the present",
        ts_micro
    );
    chk!(
        v,
        "P6.3-ts-increasing",
        Must,
        None,
        1,
        "ts strictly increases in commit order in a conversation",
        ts_increasing
    );
    chk!(
        v,
        "P6.3-ts-concurrent",
        Must,
        None,
        2,
        "ts is unique under concurrent posts and history matches it",
        ts_concurrent
    );
    chk!(
        v,
        "P6.5-idempotent-post",
        Must,
        None,
        1,
        "the same client_msg_id returns the same message once",
        idem_post
    );
    chk!(
        v,
        "P6.5-idempotency-mismatch",
        Must,
        None,
        1,
        "the same client_msg_id with another body is 409 idempotency_mismatch",
        idem_mismatch
    );
    chk!(
        v,
        "P6.5-idempotent-create",
        Must,
        None,
        1,
        "the same idempotency_key creates one conversation",
        idem_create
    );
    chk!(
        v,
        "P6.1-unknown-fields",
        Must,
        None,
        1,
        "unknown request fields are ignored",
        unknown_fields
    );
    chk!(
        v,
        "P6.6-pagination",
        Must,
        None,
        3,
        "member pages carry no duplicates, honour limit and end with a null cursor",
        pagination
    );
    chk!(
        v,
        "P6.7-rate-limit-headers",
        Should,
        None,
        1,
        "RateLimit fields, when sent, are well formed",
        ratelimit_headers
    );
}

async fn error_body(c: &Ctx) -> Res {
    let r = c.get(0, &c.w("/conversations/c_nope/messages")).await?;
    let j = r.json();
    ensure!(r.status == 404, "status {}", r.status);
    ensure!(
        j["error"]["code"].is_string() && j["error"]["message"].is_string(),
        "body {j}"
    );
    ensure!(
        j["error"]["detail"].is_null() || j["error"]["detail"].is_object(),
        "detail must be an object when present"
    );
    ensure!(
        r.header("content-type").is_some_and(|t| t.contains("json")),
        "error content type is not JSON"
    );
    Ok(())
}

async fn unknown_workspace(c: &Ctx) -> Res {
    for p in ["/bootstrap", "/conversations", "/counts"] {
        let r = c
            .get(0, &format!("/v1/workspaces/w_does_not_exist{p}"))
            .await?;
        r.err(404, "not_found")?;
    }
    Ok(())
}

async fn invalid_json(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let r = c
        .send_raw(
            Some(0),
            "POST",
            &c.w(&format!("/conversations/{conv}/messages")),
            Some(b"{not json".to_vec()),
        )
        .await?;
    r.err(400, "invalid_request")?;
    Ok(())
}

async fn wrong_type(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let r = c.post_body(0, &conv, json!({"text": 12})).await?;
    r.err(400, "invalid_request")?;
    let r = c.post_body(0, &conv, json!({})).await?;
    ensure!(r.status == 400, "an empty post answered {}", r.status);
    Ok(())
}

async fn no_conversation(c: &Ctx) -> Res {
    c.get(0, &c.w("/conversations/c_does_not_exist/messages/1"))
        .await?
        .err(404, "not_found")?;
    let r = c
        .post_body(0, "c_does_not_exist", json!({"text": "x"}))
        .await?;
    ensure!(
        r.status == 404,
        "post to an unknown conversation answered {}",
        r.status
    );
    Ok(())
}

async fn conflict(c: &Ctx) -> Res {
    let name = c.uniq("dup");
    let body = json!({"kind": "channel", "name": name});
    c.post(0, &c.w("/conversations"), body.clone())
        .await?
        .ok(201)?;
    c.post(0, &c.w("/conversations"), body)
        .await?
        .err(409, "conflict")?;
    c.post(
        1.min(c.users.len() - 1),
        &c.w("/conversations"),
        json!({"kind": "channel", "name": name.to_uppercase()}),
    )
    .await?
    .err(409, "conflict")?;
    Ok(())
}

async fn too_large(c: &Ctx) -> Res {
    let max = c.limit("message_bytes", 40000) as usize;
    let conv = c.channel(0, "channel", &[]).await?;
    let r = c
        .post_body(0, &conv, json!({"text": "x".repeat(max + 1)}))
        .await?;
    r.err(413, "too_large")?;
    let r = c
        .post_body(0, &conv, json!({"text": "x".repeat(max)}))
        .await?;
    ensure!(
        r.status == 201,
        "a post of exactly message_bytes answered {}",
        r.status
    );
    Ok(())
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

async fn ids(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let m = c.say(0, &conv, "ids").await?;
    for (what, id) in [
        ("user", c.uid(0).to_owned()),
        ("workspace", c.ws.clone()),
        ("conversation", conv.clone()),
        ("message uuid", m["uuid"].as_str().unwrap_or("").to_owned()),
    ] {
        ensure!(valid_id(&id), "{what} id `{id}` is not a valid id");
    }
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    ensure!(
        valid_id(b["epoch"].as_str().unwrap_or("")),
        "epoch is not a valid id"
    );
    Ok(())
}

async fn ts_micro(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0);
    let m = c.say(0, &conv, "now").await?;
    ensure!(
        m["ts"].is_u64(),
        "ts is not an unsigned integer: {}",
        m["ts"]
    );
    let ts = ts_of(&m) as i64;
    ensure!(
        (ts - before).abs() < 86_400_000_000,
        "ts {ts} is not within a day of {before} microseconds"
    );
    ensure!(ts < (1i64 << 53), "ts does not fit in 53 bits");
    ensure!(
        m["created"].is_null()
            || m["created"]
                .as_u64()
                .is_some_and(|x| x > 1_000_000_000_000_000),
        "created is not microseconds"
    );
    Ok(())
}

async fn ts_increasing(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let mut last = 0;
    for i in 0..15 {
        let ts = ts_of(&c.say(0, &conv, &format!("m{i}")).await?);
        ensure!(ts > last, "ts {ts} did not increase past {last}");
        last = ts;
    }
    Ok(())
}

async fn ts_concurrent(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let mut futs = vec![];
    for i in 0..16 {
        let who = i % 2;
        let conv = conv.clone();
        futs.push(async move { c.say(who, &conv, &format!("p{i}")).await });
    }
    let results = futures_util::future::join_all(futs).await;
    let mut tss = vec![];
    for r in results {
        tss.push(ts_of(&r?));
    }
    let set: HashSet<u64> = tss.iter().copied().collect();
    ensure!(
        set.len() == tss.len(),
        "two concurrent posts got the same ts"
    );
    let h = c.history(0, &conv, "limit=100").await?;
    let hist: Vec<u64> = h["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ts_of)
        .collect();
    ensure!(
        hist.len() == 16,
        "history holds {} of 16 messages",
        hist.len()
    );
    ensure!(
        hist.windows(2).all(|w| w[0] > w[1]),
        "history is not newest first by ts"
    );
    Ok(())
}

async fn idem_post(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let mut s = c.live(0).await?;
    let key = format!("cm-{}", c.uniq("k"));
    let body = json!({"text": "once", "client_msg_id": key});
    let a = c.post_body(0, &conv, body.clone()).await?.ok(201)?;
    let b = c.post_body(0, &conv, body).await?;
    ensure!(
        b.status == 201 || b.status == 200,
        "retry answered {}",
        b.status
    );
    let b = b.json();
    ensure!(a["ts"] == b["ts"], "retry returned another ts");
    ensure!(
        a["client_msg_id"] == key.as_str(),
        "client_msg_id is not echoed"
    );
    let h = c.history(0, &conv, "").await?;
    ensure!(
        h["messages"].as_array().is_some_and(|m| m.len() == 1),
        "a retry created a second message"
    );
    let posts = s
        .drain()
        .await
        .iter()
        .filter(|f| f["type"] == "message_posted" && f["message"]["conversation"] == conv.as_str())
        .count();
    ensure!(posts == 1, "{posts} message_posted events for one message");
    Ok(())
}

async fn idem_mismatch(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let key = format!("cm-{}", c.uniq("k"));
    c.post_body(0, &conv, json!({"text": "one", "client_msg_id": key}))
        .await?
        .ok(201)?;
    c.post_body(0, &conv, json!({"text": "two", "client_msg_id": key}))
        .await?
        .err(409, "idempotency_mismatch")?;
    Ok(())
}

async fn idem_create(c: &Ctx) -> Res {
    let key = format!("ik-{}", c.uniq("k"));
    let body = json!({"kind": "channel", "name": c.uniq("idem"), "idempotency_key": key});
    let a = c
        .post(0, &c.w("/conversations"), body.clone())
        .await?
        .ok(201)?;
    let b = c.post(0, &c.w("/conversations"), body).await?;
    ensure!(
        b.status == 200 || b.status == 201,
        "retry answered {}: {}",
        b.status,
        b.text()
    );
    ensure!(
        b.json()["id"] == a["id"],
        "retry created another conversation"
    );
    Ok(())
}

async fn unknown_fields(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let m = c
        .post_body(
            0,
            &conv,
            json!({"text": "x", "dev.example/extra": {"a": 1}, "zzz_unknown": true}),
        )
        .await?
        .ok(201)?;
    c.patch(
        0,
        &c.w(&format!("/conversations/{conv}/messages/{}", ts_of(&m))),
        json!({"text": "y", "zzz_unknown": 1}),
    )
    .await?
    .ok(200)?;
    c.post(
        0,
        &c.w("/conversations"),
        json!({"kind": "channel", "name": c.uniq("unk"), "zzz_unknown": []}),
    )
    .await?
    .ok(201)?;
    Ok(())
}

async fn pagination(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1, 2]).await?;
    let mut seen = vec![];
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let q = match &cursor {
            Some(cur) => format!("?limit=1&cursor={cur}"),
            None => "?limit=1".to_owned(),
        };
        let j = c
            .get(0, &c.w(&format!("/conversations/{conv}/members{q}")))
            .await?
            .ok(200)?;
        let items = j["items"].as_array().cloned().unwrap_or_default();
        ensure!(items.len() <= 1, "limit=1 returned {} items", items.len());
        seen.extend(items.iter().map(|i| {
            i.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| i["id"].as_str().unwrap_or("").to_owned())
        }));
        match j["next_cursor"].as_str() {
            Some(n) => cursor = Some(n.to_owned()),
            None => break,
        }
    }
    ensure!(cursor.is_none() || seen.len() >= 3, "paging did not finish");
    let set: HashSet<&String> = seen.iter().collect();
    ensure!(
        set.len() == seen.len(),
        "a member appeared on two pages: {seen:?}"
    );
    ensure!(
        seen.len() == 3,
        "expected 3 members over the pages, got {seen:?}"
    );
    Ok(())
}

async fn ratelimit_headers(c: &Ctx) -> Res {
    let r = c.get(0, "/v1/session").await?;
    for h in ["ratelimit", "ratelimit-policy"] {
        if let Some(v) = r.header(h) {
            ensure!(!v.trim().is_empty(), "{h} is empty");
        }
    }
    if let Some(ra) = r.header("retry-after") {
        ensure!(
            ra.parse::<u64>().is_ok(),
            "Retry-After `{ra}` is not whole seconds"
        );
    }
    Ok(())
}
