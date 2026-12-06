//! P12 capability gating: every advertised capability's routes answer, every
//! unadvertised one answers `422 unsupported`.

use serde_json::{Value, json};

use crate::ctx::{Ctx, R};
use crate::{Check, Res, chk, ensure, skip};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P12.threads-gating",
        Must,
        None,
        1,
        "`threads`: routes answer when advertised and 422 unsupported when not",
        g_threads
    );
    chk!(
        v,
        "P12.thread_inbox-gating",
        Must,
        None,
        1,
        "`thread_inbox`: routes answer when advertised and 422 unsupported when not",
        g_thread_inbox
    );
    chk!(
        v,
        "P12.edit-gating",
        Must,
        None,
        1,
        "`edit`: routes answer when advertised and 422 unsupported when not",
        g_edit
    );
    chk!(
        v,
        "P12.delete-gating",
        Must,
        None,
        1,
        "`delete`: routes answer when advertised and 422 unsupported when not",
        g_delete
    );
    chk!(
        v,
        "P12.typing-gating",
        Must,
        None,
        1,
        "`typing`: routes answer when advertised and 422 unsupported when not",
        g_typing
    );
    chk!(
        v,
        "P12.presence-gating",
        Must,
        None,
        1,
        "`presence`: routes answer when advertised and 422 unsupported when not",
        g_presence
    );
    chk!(
        v,
        "P12.open_direct-gating",
        Must,
        None,
        1,
        "`open_direct`: routes answer when advertised and 422 unsupported when not",
        g_open_direct
    );
    chk!(
        v,
        "P12.member_lookup-gating",
        Must,
        None,
        1,
        "`member_lookup`: routes answer when advertised and 422 unsupported when not",
        g_member_lookup
    );
    chk!(
        v,
        "P12.user_groups-gating",
        Must,
        None,
        1,
        "`user_groups`: routes answer when advertised and 422 unsupported when not",
        g_user_groups
    );
    chk!(
        v,
        "P12.groups-gating",
        Must,
        None,
        1,
        "`groups`: routes answer when advertised and 422 unsupported when not",
        g_groups
    );
    chk!(
        v,
        "P12.search-gating",
        Must,
        None,
        1,
        "`search`: routes answer when advertised and 422 unsupported when not",
        g_search
    );
    chk!(
        v,
        "P12.files-gating",
        Must,
        None,
        1,
        "`files`: routes answer when advertised and 422 unsupported when not",
        g_files
    );
    chk!(
        v,
        "P12.custom_emoji-gating",
        Must,
        None,
        1,
        "`custom_emoji`: routes answer when advertised and 422 unsupported when not",
        g_custom_emoji
    );
    chk!(
        v,
        "P12.status-gating",
        Must,
        None,
        1,
        "`status`: routes answer when advertised and 422 unsupported when not",
        g_status
    );
    chk!(
        v,
        "P12.dnd-gating",
        Must,
        None,
        1,
        "`dnd`: routes answer when advertised and 422 unsupported when not",
        g_dnd
    );
    chk!(
        v,
        "P12.notify_prefs-gating",
        Must,
        None,
        1,
        "`notify_prefs`: routes answer when advertised and 422 unsupported when not",
        g_notify_prefs
    );
    chk!(
        v,
        "P12.pins-gating",
        Must,
        None,
        1,
        "`pins`: routes answer when advertised and 422 unsupported when not",
        g_pins
    );
    chk!(
        v,
        "P12.bookmarks-gating",
        Must,
        None,
        1,
        "`bookmarks`: routes answer when advertised and 422 unsupported when not",
        g_bookmarks
    );
    chk!(
        v,
        "P12.saved-gating",
        Must,
        None,
        1,
        "`saved`: routes answer when advertised and 422 unsupported when not",
        g_saved
    );
    chk!(
        v,
        "P12.scheduled_send-gating",
        Must,
        None,
        1,
        "`scheduled_send`: routes answer when advertised and 422 unsupported when not",
        g_scheduled_send
    );
    chk!(
        v,
        "P12.reminders-gating",
        Must,
        None,
        1,
        "`reminders`: routes answer when advertised and 422 unsupported when not",
        g_reminders
    );
    chk!(
        v,
        "P12.calls-gating",
        Must,
        None,
        1,
        "`calls`: routes answer when advertised and 422 unsupported when not",
        g_calls
    );
    chk!(
        v,
        "P12.admin-gating",
        Must,
        None,
        1,
        "`admin`: routes answer when advertised and 422 unsupported when not",
        g_admin
    );
    chk!(
        v,
        "P12.link_previews-gating",
        Must,
        None,
        1,
        "`link_previews`: routes answer when advertised and 422 unsupported when not",
        g_link_previews
    );
    chk!(
        v,
        "P12.drafts-gating",
        Must,
        None,
        1,
        "`drafts`: routes answer when advertised and 422 unsupported when not",
        g_drafts
    );
    chk!(
        v,
        "P12.stars-gating",
        Must,
        None,
        1,
        "`stars`: routes answer when advertised and 422 unsupported when not",
        g_stars
    );
    chk!(
        v,
        "P12.sections-gating",
        Must,
        None,
        1,
        "`sections`: routes answer when advertised and 422 unsupported when not",
        g_sections
    );
    chk!(
        v,
        "P12.forward-gating",
        Must,
        None,
        1,
        "`forward`: routes answer when advertised and 422 unsupported when not",
        g_forward
    );
    chk!(
        v,
        "P12.permalinks-gating",
        Must,
        None,
        1,
        "`permalinks`: routes answer when advertised and 422 unsupported when not",
        g_permalinks
    );
    chk!(
        v,
        "P12.keywords-gating",
        Must,
        None,
        1,
        "`keywords`: routes answer when advertised and 422 unsupported when not",
        g_keywords
    );
    chk!(
        v,
        "P12.email_notifications-gating",
        Must,
        None,
        1,
        "`email_notifications`: routes answer when advertised and 422 unsupported when not",
        g_email_notifications
    );
    chk!(
        v,
        "P12.bots-gating",
        Must,
        None,
        1,
        "`bots`: routes answer when advertised and 422 unsupported when not",
        g_bots
    );
    chk!(
        v,
        "P12.commands-gating",
        Must,
        None,
        1,
        "`commands`: routes answer when advertised and 422 unsupported when not",
        g_commands
    );
    chk!(
        v,
        "P12.event_subscriptions-gating",
        Must,
        None,
        1,
        "`event_subscriptions`: routes answer when advertised and 422 unsupported when not",
        g_event_subscriptions
    );
    chk!(
        v,
        "P12.auto_replies-gating",
        Must,
        None,
        1,
        "`auto_replies`: routes answer when advertised and 422 unsupported when not",
        g_auto_replies
    );
    chk!(
        v,
        "P12.documents-gating",
        Must,
        None,
        1,
        "`documents`: routes answer when advertised and 422 unsupported when not",
        g_documents
    );
    chk!(
        v,
        "P12.email_posting-gating",
        Must,
        None,
        1,
        "`email_posting`: routes answer when advertised and 422 unsupported when not",
        g_email_posting
    );
    chk!(
        v,
        "P12.read_all-gating",
        Must,
        None,
        1,
        "`read_all`: routes answer when advertised and 422 unsupported when not",
        g_read_all
    );
    chk!(
        v,
        "P12.channel_managers-gating",
        Must,
        None,
        1,
        "`channel_managers`: routes answer when advertised and 422 unsupported when not",
        g_channel_managers
    );
    chk!(
        v,
        "P12.notify_anyway-gating",
        Must,
        None,
        1,
        "`notify_anyway`: routes answer when advertised and 422 unsupported when not",
        g_notify_anyway
    );
    chk!(
        v,
        "P12.registry-complete",
        Should,
        None,
        1,
        "bootstrap names only core capabilities or dotted extension names",
        registry
    );
    chk!(
        v,
        "P12.presence_watch-gating",
        Should,
        None,
        1,
        "`presence_watch`: presence_subscribe is advertised or ignored",
        presence_watch
    );
    chk!(
        v,
        "P6.7-rate-limit-429",
        Should,
        None,
        1,
        "an exhausted limit answers 429 with Retry-After and detail",
        rate_limit
    );
}

async fn gating(c: &Ctx, cap: &str, method: &str, path: &str, body: Value) -> Res {
    let conv = if path.contains("{c}") {
        c.channel(0, "channel", &[]).await?
    } else {
        String::new()
    };
    let path = path.replace("{c}", &conv);
    let full = match path.strip_prefix('!') {
        Some(abs) => abs.to_owned(),
        None => c.w(&path),
    };
    let body = if body.is_null() { None } else { Some(body) };
    let r: R = c.send(Some(0), method, &full, body).await?;
    if c.has_cap(cap) {
        ensure!(
            r.status != 422,
            "`{cap}` is advertised but {method} {full} answered 422 unsupported"
        );
        ensure!(
            r.status != 405,
            "`{cap}` is advertised but {method} {full} answered 405"
        );
        if r.status >= 400 {
            ensure!(
                r.json()["error"]["code"].is_string(),
                "{method} {full} answered {} without a protocol error body (route missing?)",
                r.status
            );
            ensure!(
                r.code() != "unsupported",
                "`{cap}` is advertised but the route says unsupported"
            );
        }
        Ok(())
    } else {
        r.err(422, "unsupported").map(|_| ())
    }
}

async fn g_threads(c: &Ctx) -> Res {
    gating(
        c,
        "threads",
        "GET",
        "/conversations/{c}/threads/1",
        Value::Null,
    )
    .await
}

async fn g_thread_inbox(c: &Ctx) -> Res {
    gating(c, "thread_inbox", "GET", "/threads", Value::Null).await
}

async fn g_edit(c: &Ctx) -> Res {
    gating(
        c,
        "edit",
        "PATCH",
        "/conversations/{c}/messages/1",
        json!({"text": "x"}),
    )
    .await
}

async fn g_delete(c: &Ctx) -> Res {
    gating(
        c,
        "delete",
        "DELETE",
        "/conversations/{c}/messages/1",
        Value::Null,
    )
    .await
}

async fn g_typing(c: &Ctx) -> Res {
    gating(c, "typing", "POST", "/conversations/{c}/typing", json!({})).await
}

async fn g_presence(c: &Ctx) -> Res {
    gating(
        c,
        "presence",
        "PUT",
        "!/v1/me/presence",
        json!({"setting": "auto"}),
    )
    .await
}

async fn g_open_direct(c: &Ctx) -> Res {
    gating(
        c,
        "open_direct",
        "POST",
        "/conversations/direct",
        json!({"user_ids": ["u_nope"]}),
    )
    .await
}

async fn g_member_lookup(c: &Ctx) -> Res {
    gating(
        c,
        "member_lookup",
        "GET",
        "/members?ids=u_nope",
        Value::Null,
    )
    .await
}

async fn g_user_groups(c: &Ctx) -> Res {
    gating(c, "user_groups", "GET", "/user-groups", Value::Null).await
}

async fn g_groups(c: &Ctx) -> Res {
    gating(c, "groups", "GET", "/groups", Value::Null).await
}

async fn g_search(c: &Ctx) -> Res {
    gating(c, "search", "GET", "/search/messages?q=x", Value::Null).await
}

async fn g_files(c: &Ctx) -> Res {
    gating(c, "files", "POST", "/files", json!({})).await
}

async fn g_custom_emoji(c: &Ctx) -> Res {
    gating(c, "custom_emoji", "GET", "/emoji", Value::Null).await
}

async fn g_status(c: &Ctx) -> Res {
    gating(c, "status", "PUT", "!/v1/me/status", Value::Null).await
}

async fn g_dnd(c: &Ctx) -> Res {
    gating(c, "dnd", "GET", "!/v1/me/dnd", Value::Null).await
}

async fn g_notify_prefs(c: &Ctx) -> Res {
    gating(
        c,
        "notify_prefs",
        "PUT",
        "/conversations/{c}/prefs",
        json!({}),
    )
    .await
}

async fn g_pins(c: &Ctx) -> Res {
    gating(c, "pins", "GET", "/conversations/{c}/pins", Value::Null).await
}

async fn g_bookmarks(c: &Ctx) -> Res {
    gating(
        c,
        "bookmarks",
        "GET",
        "/conversations/{c}/bookmarks",
        Value::Null,
    )
    .await
}

async fn g_saved(c: &Ctx) -> Res {
    gating(c, "saved", "GET", "/saved", Value::Null).await
}

async fn g_scheduled_send(c: &Ctx) -> Res {
    gating(c, "scheduled_send", "GET", "/scheduled", Value::Null).await
}

async fn g_reminders(c: &Ctx) -> Res {
    gating(c, "reminders", "GET", "/reminders", Value::Null).await
}

async fn g_calls(c: &Ctx) -> Res {
    gating(c, "calls", "GET", "/calls", Value::Null).await
}

async fn g_admin(c: &Ctx) -> Res {
    gating(c, "admin", "GET", "/admin/overview", Value::Null).await
}

async fn g_link_previews(c: &Ctx) -> Res {
    gating(
        c,
        "link_previews",
        "GET",
        "/admin/link-previews",
        Value::Null,
    )
    .await
}

async fn g_drafts(c: &Ctx) -> Res {
    gating(c, "drafts", "GET", "/drafts", Value::Null).await
}

async fn g_stars(c: &Ctx) -> Res {
    gating(c, "stars", "PUT", "/conversations/{c}/star", json!({})).await
}

async fn g_sections(c: &Ctx) -> Res {
    gating(c, "sections", "GET", "/sections", Value::Null).await
}

async fn g_forward(c: &Ctx) -> Res {
    gating(
        c,
        "forward",
        "POST",
        "/conversations/{c}/messages",
        json!({"forwarded": {"conversation": "c_nope", "ts": 1}}),
    )
    .await
}

async fn g_permalinks(c: &Ctx) -> Res {
    gating(c, "permalinks", "GET", "!/v1/permalinks/x", Value::Null).await
}

async fn g_keywords(c: &Ctx) -> Res {
    gating(
        c,
        "keywords",
        "PUT",
        "/prefs/keywords",
        json!({"keywords": []}),
    )
    .await
}

async fn g_email_notifications(c: &Ctx) -> Res {
    gating(
        c,
        "email_notifications",
        "PUT",
        "/prefs/email",
        json!({"mode": "off"}),
    )
    .await
}

async fn g_bots(c: &Ctx) -> Res {
    gating(c, "bots", "GET", "/bots", Value::Null).await
}

async fn g_commands(c: &Ctx) -> Res {
    gating(c, "commands", "GET", "/commands", Value::Null).await
}

async fn g_event_subscriptions(c: &Ctx) -> Res {
    gating(
        c,
        "event_subscriptions",
        "GET",
        "/subscriptions",
        Value::Null,
    )
    .await
}

async fn g_auto_replies(c: &Ctx) -> Res {
    gating(c, "auto_replies", "GET", "/auto-replies", Value::Null).await
}

async fn g_documents(c: &Ctx) -> Res {
    gating(c, "documents", "GET", "/documents?scope=mine", Value::Null).await
}

async fn g_email_posting(c: &Ctx) -> Res {
    gating(c, "email_posting", "GET", "/email-addresses", Value::Null).await
}

async fn g_read_all(c: &Ctx) -> Res {
    gating(c, "read_all", "POST", "/read-all", json!({})).await
}

async fn g_channel_managers(c: &Ctx) -> Res {
    gating(
        c,
        "channel_managers",
        "PATCH",
        "/conversations/{c}/members/u_nobody",
        json!({ "role": "member" }),
    )
    .await
}

async fn g_notify_anyway(c: &Ctx) -> Res {
    gating(
        c,
        "notify_anyway",
        "POST",
        "/conversations/{c}/messages/1/notify-anyway",
        json!({}),
    )
    .await
}

async fn registry(c: &Ctx) -> Res {
    for cap in &c.caps {
        ensure!(
            parla_protocol::caps::ALL.contains(&cap.as_str()) || cap.contains('.'),
            "unknown core capability `{cap}`"
        );
    }
    Ok(())
}

async fn presence_watch(c: &Ctx) -> Res {
    let mut s = c.live(0).await?;
    s.send_json(&json!({"type": "presence_subscribe", "users": [c.uid(0)]}))
        .await?;
    if c.has_cap("presence_watch") {
        s.wait_ty("presence", |f| f["user"] == c.uid(0)).await?;
    } else {
        s.send_json(&json!({"type": "ping"})).await?;
        s.wait_ty("pong", |_| true).await?;
        ensure!(
            !s.seen.iter().any(|f| f["type"] == "presence"),
            "presence frames arrived without the capability"
        );
    }
    Ok(())
}

async fn rate_limit(c: &Ctx) -> Res {
    if !c.exhaust_rate_limit {
        skip!("exhausting a rate limit is off; pass --exhaust-rate-limit");
    }
    for _ in 0..40 {
        let batch: Vec<_> = (0..50).map(|_| c.get(0, "/v1/session")).collect();
        for r in futures_util::future::join_all(batch).await {
            let r = r?;
            if r.status == 429 {
                let ra = r.header("retry-after").and_then(|v| v.parse::<u64>().ok());
                ensure!(
                    ra.is_some_and(|s| s >= 1),
                    "Retry-After {:?} is not at least 1 whole second",
                    r.header("retry-after")
                );
                let j = r.err(429, "rate_limited")?;
                ensure!(
                    j["error"]["detail"]["retry_after_s"].is_u64(),
                    "detail.retry_after_s missing: {j}"
                );
                return Ok(());
            }
        }
    }
    skip!("no limit was reached after 2000 requests");
}
