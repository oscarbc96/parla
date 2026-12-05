//! P8.6 managing conversations.

use serde_json::json;

use crate::ctx::{Ctx, ts_of};
use crate::{Check, Res, chk, ensure, skip};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P8.6-name-rules",
        Must,
        None,
        1,
        "channel names are lower-cased; bad characters are 400",
        name_rules
    );
    chk!(
        v,
        "P8.6-join-leave",
        Must,
        None,
        2,
        "join, leave, conversation_removed and system messages",
        join_leave
    );
    chk!(
        v,
        "P8.6-join-private",
        Must,
        None,
        2,
        "a private conversation cannot be joined",
        join_private
    );
    chk!(
        v,
        "P8.6-topic-purpose",
        Must,
        None,
        2,
        "any member sets the topic; conversation_updated follows; 2000 characters at most",
        topic
    );
    chk!(
        v,
        "P8.6-archive",
        Must,
        None,
        2,
        "an archived conversation is read-only and unarchives",
        archive
    );
    chk!(
        v,
        "P8.6-rename",
        Must,
        None,
        2,
        "the creator renames; a taken name is 409; others get 403",
        rename
    );
    chk!(
        v,
        "P8.6-members",
        Must,
        None,
        3,
        "invite, list and remove members",
        members
    );
    chk!(
        v,
        "P8.6-browse",
        Must,
        None,
        2,
        "joinable lists unjoined public channels and filters by query",
        browse
    );
    chk!(
        v,
        "P8.6-convert-private",
        Must,
        None,
        2,
        "converting to private hides it from non-members; an admin makes it public again",
        convert
    );
    chk!(
        v,
        "P8.6-posting-permission",
        Must,
        None,
        2,
        "posting admins makes the channel announce-only",
        posting
    );
    chk!(
        v,
        "P8.6-general",
        Must,
        None,
        1,
        "the general channel cannot be left",
        general
    );
    chk!(
        v,
        "P8.6-direct",
        Must,
        Some("open_direct"),
        3,
        "direct and group conversations open once per set of people",
        direct
    );
    chk!(
        v,
        "P8.6-direct-errors",
        Must,
        Some("open_direct"),
        1,
        "a direct conversation with an unknown user is 400",
        direct_errors
    );
    chk!(
        v,
        "P8.6-prefs",
        Must,
        Some("notify_prefs"),
        2,
        "prefs change mute and notify_level for the user only",
        prefs
    );
    chk!(
        v,
        "P8.6-close-reopen",
        Must,
        Some("open_direct"),
        2,
        "closing a direct conversation hides it; a new message reopens it",
        close_reopen
    );
    chk!(
        v,
        "P8.6-groups",
        Must,
        Some("groups"),
        1,
        "conversation groups: admins create, move and delete",
        groups
    );
    chk!(
        v,
        "P8.6-delete",
        Must,
        None,
        2,
        "an admin deletes a conversation; members get conversation_removed",
        delete
    );
    chk!(
        v,
        "P8.6-notify-split",
        Must,
        Some("notify_prefs_split"),
        1,
        "push_level and ignore_channel_mentions are set per conversation and validated",
        notify_split
    );
    chk!(
        v,
        "P8.6-browse-options",
        Must,
        Some("channel_browser_options"),
        1,
        "the channel browser sorts, includes archived channels and refuses bad options",
        browse_options
    );
    chk!(
        v,
        "P8.6.d2-channel-calls-and-broadcast",
        Must,
        None,
        1,
        "a channel takes calls_allowed (boolean) and broadcast (everyone, managers or admins; anything else is 400)",
        channel_switches
    );
}

async fn name_rules(c: &Ctx) -> Res {
    let n = c.uniq("mixedcase");
    let j = c
        .post(
            0,
            &c.w("/conversations"),
            json!({"kind": "channel", "name": n.to_uppercase()}),
        )
        .await?
        .ok(201)?;
    ensure!(
        j["name"] == n.as_str(),
        "name {} was not lower-cased to {n}",
        j["name"]
    );
    for bad in ["has space", "ünï", "dot.dot", ""] {
        let r = c
            .post(
                0,
                &c.w("/conversations"),
                json!({"kind": "channel", "name": bad}),
            )
            .await?;
        ensure!(r.status == 400, "name `{bad}` answered {}", r.status);
    }
    let r = c
        .post(
            0,
            &c.w("/conversations"),
            json!({"kind": "channel", "name": "x".repeat(81)}),
        )
        .await?;
    ensure!(
        r.status == 400,
        "an 81 character name answered {}",
        r.status
    );
    Ok(())
}

async fn join_leave(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let mut s = c.live(1).await?;
    let mut o = c.live(0).await?;
    let r = c
        .post(1, &c.w(&format!("/conversations/{conv}/join")), json!({}))
        .await?;
    ensure!(r.status / 100 == 2, "join answered {}", r.status);
    let e = s
        .wait_ty("conversation_updated", |f| {
            f["conversation"]["id"] == conv.as_str()
        })
        .await?;
    ensure!(e["conversation"]["is_member"] == true, "event {e}");
    ensure!(
        c.conv(1, &conv).await.is_ok(),
        "joined conversation not in bootstrap"
    );
    let sys = o
        .wait_ty("message_posted", |f| {
            f["message"]["conversation"] == conv.as_str()
        })
        .await?;
    let m = &sys["message"];
    ensure!(
        m["kind"] == "system" && m["author"].is_null(),
        "join message {m}"
    );
    ensure!(
        m["text"].as_str().is_some_and(|t| !t.is_empty()),
        "system message without text"
    );
    let users = &m["content"]["blocks"][0]["inlines"];
    ensure!(
        users
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["type"] == "user" && i["id"] == c.uid(1))),
        "system message names no user inline: {users}"
    );
    let r = c
        .post(1, &c.w(&format!("/conversations/{conv}/leave")), json!({}))
        .await?;
    ensure!(r.status / 100 == 2, "leave answered {}", r.status);
    let e = s
        .wait_ty("conversation_removed", |f| {
            f["conversation"] == conv.as_str()
        })
        .await?;
    ensure!(e["conversation"] == conv.as_str(), "event {e}");
    ensure!(
        c.conv(1, &conv).await.is_err(),
        "left conversation is still in bootstrap"
    );
    Ok(())
}

async fn join_private(c: &Ctx) -> Res {
    let conv = c.channel(0, "private", &[]).await?;
    let r = c
        .post(1, &c.w(&format!("/conversations/{conv}/join")), json!({}))
        .await?;
    ensure!(
        r.status == 403 || r.status == 404,
        "joining a private conversation answered {}",
        r.status
    );
    Ok(())
}

async fn topic(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let mut s = c.live(0).await?;
    let j = c
        .patch(
            1,
            &c.w(&format!("/conversations/{conv}")),
            json!({"topic": "new topic"}),
        )
        .await?
        .ok(200)?;
    ensure!(j["topic"] == "new topic", "topic {}", j["topic"]);
    let e = s
        .wait_ty("conversation_updated", |f| {
            f["conversation"]["id"] == conv.as_str()
        })
        .await?;
    ensure!(e["conversation"]["topic"] == "new topic", "event {e}");
    c.patch(
        1,
        &c.w(&format!("/conversations/{conv}")),
        json!({"purpose": "why"}),
    )
    .await?
    .ok(200)?;
    let r = c
        .patch(
            1,
            &c.w(&format!("/conversations/{conv}")),
            json!({"topic": "x".repeat(2001)}),
        )
        .await?;
    r.err(413, "too_large")?;
    Ok(())
}

async fn archive(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let p = c.w(&format!("/conversations/{conv}"));
    c.patch(1, &p, json!({"is_archived": true}))
        .await?
        .err(403, "forbidden")?;
    c.patch(0, &p, json!({"is_archived": true}))
        .await?
        .ok(200)?;
    c.post_body(0, &conv, json!({"text": "x"}))
        .await?
        .err(409, "conflict")?;
    c.patch(0, &p, json!({"topic": "while archived"}))
        .await?
        .err(409, "conflict")?;
    let x = c.conv(1, &conv).await?;
    ensure!(
        x["is_archived"] == true,
        "archived conversation left the member's list: {x}"
    );
    ensure!(
        c.history(1, &conv, "").await.is_ok(),
        "history of an archived conversation is unreadable"
    );
    let mut s = c.live(1).await?;
    c.patch(0, &p, json!({"is_archived": true}))
        .await?
        .ok(200)?;
    c.patch(0, &p, json!({"is_archived": false}))
        .await?
        .ok(200)?;
    s.wait_ty("conversation_updated", |f| {
        f["conversation"]["is_archived"] == false
    })
    .await?;
    ensure!(
        !s.seen.iter().any(
            |f| f["type"] == "conversation_updated" && f["conversation"]["is_archived"] == true
        ),
        "re-archiving an archived conversation sent an event"
    );
    c.say(0, &conv, "back").await?;
    Ok(())
}

async fn rename(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let other = c.channel(0, "channel", &[]).await?;
    let other_name = c.conv(0, &other).await?["name"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let p = c.w(&format!("/conversations/{conv}"));
    c.patch(1, &p, json!({"name": c.uniq("steal")}))
        .await?
        .err(403, "forbidden")?;
    c.patch(0, &p, json!({"name": other_name}))
        .await?
        .err(409, "conflict")?;
    let n = c.uniq("renamed");
    let j = c.patch(0, &p, json!({"name": n})).await?.ok(200)?;
    ensure!(j["name"] == n.as_str(), "name {}", j["name"]);
    Ok(())
}

async fn members(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let p = c.w(&format!("/conversations/{conv}/members"));
    let r = c.post(0, &p, json!({"user_ids": [c.uid(1)]})).await?;
    ensure!(r.status / 100 == 2, "invite answered {}", r.status);
    let j = c.get(0, &p).await?.ok(200)?;
    let ids: Vec<String> = j["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| {
            i.as_str()
                .unwrap_or_else(|| i["id"].as_str().unwrap_or(""))
                .to_owned()
        })
        .collect();
    ensure!(
        ids.len() == 2 && ids.contains(&c.uid(1).to_owned()),
        "members {ids:?}"
    );
    ensure!(
        c.conv(1, &conv).await.is_ok(),
        "an invited user has no conversation"
    );
    let r = c.delete(2, &format!("{p}/{}", c.uid(1))).await?;
    ensure!(
        r.status == 403 || r.status == 404,
        "a stranger's removal answered {}",
        r.status
    );
    let r = c.delete(0, &format!("{p}/{}", c.uid(1))).await?;
    ensure!(r.status == 204, "removal answered {}", r.status);
    ensure!(
        c.conv(1, &conv).await.is_err(),
        "a removed user still has the conversation"
    );
    Ok(())
}

async fn browse(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let name = c.conv(0, &conv).await?["name"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let j = c
        .get(
            1,
            &c.w(&format!(
                "/conversations?filter=joinable&query={}",
                &name[name.len() - 5..]
            )),
        )
        .await?
        .ok(200)?;
    ensure!(
        j["items"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|x| x["id"] == conv.as_str()),
        "the channel is not found by query: {j}"
    );
    let j = c
        .get(
            1,
            &c.w("/conversations?filter=joinable&query=zzzz-no-such-channel"),
        )
        .await?
        .ok(200)?;
    ensure!(
        j["items"].as_array().is_some_and(Vec::is_empty),
        "a query that matches nothing returned items"
    );
    Ok(())
}

async fn convert(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let m = c.say(0, &conv, "visible").await?;
    c.get(
        1,
        &c.w(&format!("/conversations/{conv}/messages/{}", ts_of(&m))),
    )
    .await
    .ok();
    c.patch(
        0,
        &c.w(&format!("/conversations/{conv}")),
        json!({"kind": "private"}),
    )
    .await?
    .ok(200)?;
    let r = c
        .get(1, &c.w(&format!("/conversations/{conv}/messages")))
        .await?;
    ensure!(
        r.status == 404,
        "a non-member reads a converted channel: {}",
        r.status
    );
    ensure!(
        c.conv(0, &conv).await?["kind"] == "private",
        "the creator lost the channel"
    );
    let r = c
        .patch(
            0,
            &c.w(&format!("/conversations/{conv}")),
            json!({"kind": "channel"}),
        )
        .await?;
    // An admin makes it public again; it is readable by everybody afterwards.
    ensure!(r.status == 200, "converting back answered {}", r.status);
    let r = c
        .get(1, &c.w(&format!("/conversations/{conv}/messages")))
        .await?;
    ensure!(
        r.status == 200,
        "a non-member cannot read the public channel again: {}",
        r.status
    );
    Ok(())
}

async fn posting(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let p = c.w(&format!("/conversations/{conv}"));
    c.patch(0, &p, json!({"posting": "admins"}))
        .await?
        .ok(200)?;
    let r = c.post_body(1, &conv, json!({"text": "x"})).await?;
    let j = r.err(403, "forbidden")?;
    ensure!(j["error"]["detail"]["policy"] == "post", "detail {j}");
    c.patch(0, &p, json!({"posting": "everyone"}))
        .await?
        .ok(200)?;
    c.say(1, &conv, "again").await?;
    Ok(())
}

async fn general(c: &Ctx) -> Res {
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    let g = b["conversations"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|x| x["is_general"] == true);
    let Some(g) = g else {
        skip!("user 0 has no is_general conversation")
    };
    let id = g["id"].as_str().unwrap_or("");
    let r = c
        .post(0, &c.w(&format!("/conversations/{id}/leave")), json!({}))
        .await?;
    ensure!(
        r.status == 403,
        "leaving the general channel answered {}",
        r.status
    );
    let r = c
        .patch(
            0,
            &c.w(&format!("/conversations/{id}")),
            json!({"is_archived": true}),
        )
        .await?;
    ensure!(
        r.status == 403,
        "archiving the general channel answered {}",
        r.status
    );
    Ok(())
}

async fn direct(c: &Ctx) -> Res {
    let p = c.w("/conversations/direct");
    let a = c.post(0, &p, json!({"user_ids": [c.uid(1)]})).await?;
    ensure!(
        a.status == 200 || a.status == 201,
        "open direct answered {}",
        a.status
    );
    let a = a.json();
    ensure!(a["kind"] == "direct" && a["peer"] == c.uid(1), "direct {a}");
    let b = c.post(1, &p, json!({"user_ids": [c.uid(0)]})).await?.json();
    ensure!(b["id"] == a["id"], "the pair has two direct conversations");
    let s = c.post(0, &p, json!({"user_ids": []})).await?.json();
    ensure!(
        s["kind"] == "direct" && s["peer"] == c.uid(0),
        "self conversation {s}"
    );
    let g1 = c
        .post(0, &p, json!({"user_ids": [c.uid(1), c.uid(2)]}))
        .await?
        .json();
    let g2 = c
        .post(2, &p, json!({"user_ids": [c.uid(1), c.uid(0)]}))
        .await?
        .json();
    ensure!(
        g1["kind"] == "group" && g1["id"] == g2["id"],
        "group {g1} / {g2}"
    );
    ensure!(
        g1["name"].as_str().is_some_and(|n| !n.is_empty()),
        "group has no derived name"
    );
    ensure!(
        c.conv(1, a["id"].as_str().unwrap_or("")).await.is_ok(),
        "the peer does not see the direct conversation"
    );
    let m = c.say(0, a["id"].as_str().unwrap_or(""), "dm").await?;
    ensure!(
        c.history(1, a["id"].as_str().unwrap_or(""), "").await?["messages"][0]["ts"] == m["ts"],
        "peer cannot read the DM"
    );
    Ok(())
}

async fn direct_errors(c: &Ctx) -> Res {
    let r = c
        .post(
            0,
            &c.w("/conversations/direct"),
            json!({"user_ids": ["u_does_not_exist"]}),
        )
        .await?;
    ensure!(r.status == 400, "unknown user answered {}", r.status);
    Ok(())
}

async fn prefs(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[1]).await?;
    let mut mine = c.live(1).await?;
    let mut theirs = c.live(0).await?;
    let p = c.w(&format!("/conversations/{conv}/prefs"));
    let j = c
        .put(1, &p, json!({"is_muted": true, "notify_level": "mentions"}))
        .await?
        .ok(200)?;
    ensure!(
        j["is_muted"] == true && j["notify_level"] == "mentions",
        "prefs result {j}"
    );
    let e = mine
        .wait_ty("prefs_changed", |f| f["conversation"] == conv.as_str())
        .await?;
    ensure!(e["prefs"]["is_muted"] == true, "event {e}");
    let r = c.put(1, &p, json!({"notify_level": "loud"})).await?;
    ensure!(
        r.status == 400,
        "invalid notify_level answered {}",
        r.status
    );
    c.put(1, &p, json!({})).await?.ok(200)?;
    ensure!(
        c.conv(1, &conv).await?["is_muted"] == true,
        "an empty PUT changed the prefs"
    );
    ensure!(
        c.conv(0, &conv).await?["is_muted"] == false,
        "prefs leaked to another user"
    );
    let s = c.say(1, &conv, "sentinel").await?;
    theirs.wait_posted(ts_of(&s)).await?;
    ensure!(
        !theirs.seen.iter().any(|f| f["type"] == "prefs_changed"),
        "prefs_changed went to another user"
    );
    Ok(())
}

async fn close_reopen(c: &Ctx) -> Res {
    let d = c
        .post(
            0,
            &c.w("/conversations/direct"),
            json!({"user_ids": [c.uid(1)]}),
        )
        .await?
        .json();
    let id = d["id"].as_str().unwrap_or("").to_owned();
    if !c.has_cap("notify_prefs") {
        skip!("closing needs notify_prefs");
    }
    c.put(
        1,
        &c.w(&format!("/conversations/{id}/prefs")),
        json!({"is_open": false}),
    )
    .await?
    .ok(200)?;
    ensure!(
        c.conv(1, &id).await.is_err(),
        "a closed conversation is still in bootstrap"
    );
    let mut s = c.live(1).await?;
    c.say(0, &id, "knock").await?;
    s.wait_ty("conversation_updated", |f| {
        f["conversation"]["id"] == id.as_str()
    })
    .await?;
    ensure!(
        c.conv(1, &id).await?["is_open"] == true,
        "a new message did not reopen the conversation"
    );
    Ok(())
}

async fn groups(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let mut s = c.live(1.min(c.users.len() - 1)).await?;
    let g = c
        .post(
            0,
            &c.w("/groups"),
            json!({"name": c.uniq("grp"), "position": 0}),
        )
        .await?
        .ok(201)?;
    let gid = g["id"].as_str().unwrap_or("").to_owned();
    s.wait_ty("group_updated", |f| f["group"]["id"] == gid.as_str())
        .await?;
    let conv = c.channel(0, "channel", &[]).await?;
    let j = c
        .patch(
            0,
            &c.w(&format!("/conversations/{conv}")),
            json!({"group_id": gid}),
        )
        .await?
        .ok(200)?;
    ensure!(j["group_id"] == gid.as_str(), "group_id {}", j["group_id"]);
    let r = c.delete(0, &c.w(&format!("/groups/{gid}"))).await?;
    ensure!(r.status == 204, "group delete answered {}", r.status);
    ensure!(
        c.conv(0, &conv).await?["group_id"].is_null(),
        "a conversation stayed in a deleted group"
    );
    s.wait_ty("group_removed", |f| {
        f["group"] == gid.as_str() || f["id"] == gid.as_str()
    })
    .await?;
    Ok(())
}

async fn delete(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let conv = c.channel(0, "channel", &[1]).await?;
    c.say(0, &conv, "doomed").await?;
    let mut s = c.live(1).await?;
    let r = c.delete(1, &c.w(&format!("/conversations/{conv}"))).await?;
    ensure!(
        r.status == 403,
        "a member deleted a conversation: {}",
        r.status
    );
    let r = c.delete(0, &c.w(&format!("/conversations/{conv}"))).await?;
    ensure!(r.status == 204, "delete answered {}", r.status);
    s.wait_ty("conversation_removed", |f| {
        f["conversation"] == conv.as_str()
    })
    .await?;
    let r = c
        .get(0, &c.w(&format!("/conversations/{conv}/messages")))
        .await?;
    ensure!(
        r.status == 404,
        "a deleted conversation answered {}",
        r.status
    );
    Ok(())
}

async fn notify_split(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let p = c.w(&format!("/conversations/{conv}/prefs"));
    let r = c
        .put(
            0,
            &p,
            json!({"push_level": "mentions", "ignore_channel_mentions": true}),
        )
        .await?
        .ok(200)?;
    ensure!(
        r["push_level"] == "mentions" && r["ignore_channel_mentions"] == true,
        "prefs {r}"
    );
    let r = c.put(0, &p, json!({"push_level": "loud"})).await?;
    ensure!(r.status == 400, "bad push_level answered {}", r.status);
    let r = c
        .put(
            0,
            &p,
            json!({"push_level": "default", "ignore_channel_mentions": false}),
        )
        .await?
        .ok(200)?;
    ensure!(
        r.get("push_level").is_none() && r.get("ignore_channel_mentions").is_none(),
        "defaults are omitted: {r}"
    );
    Ok(())
}

async fn browse_options(c: &Ctx) -> Res {
    for q in [
        "sort=members",
        "sort=created&order=asc",
        "sort=name&order=desc",
        "archived=include",
        "archived=only",
    ] {
        let r = c
            .get(0, &c.w(&format!("/conversations?filter=joinable&{q}")))
            .await?;
        ensure!(r.status == 200, "{q} answered {}", r.status);
    }
    for q in ["sort=loud", "order=sideways", "archived=maybe"] {
        let r = c
            .get(0, &c.w(&format!("/conversations?filter=joinable&{q}")))
            .await?;
        ensure!(r.status == 400, "{q} answered {}", r.status);
    }
    Ok(())
}

async fn channel_switches(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let path = c.w(&format!("/conversations/{conv}"));
    c.patch(
        0,
        &path,
        json!({"calls_allowed": false, "broadcast": "managers"}),
    )
    .await?
    .ok(200)?;
    c.patch(
        0,
        &path,
        json!({"calls_allowed": true, "broadcast": "everyone"}),
    )
    .await?
    .ok(200)?;
    let bad = c.patch(0, &path, json!({"broadcast": "nobody"})).await?;
    ensure!(bad.status == 400, "an unknown rule answered {}", bad.status);
    Ok(())
}
