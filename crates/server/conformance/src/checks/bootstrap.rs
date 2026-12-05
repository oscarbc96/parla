//! P7 workspace, objects and bootstrap.

use serde_json::json;

use crate::ctx::Ctx;
use crate::{Check, Res, chk, ensure};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P7.2-shape",
        Must,
        None,
        1,
        "bootstrap has the documented fields",
        shape
    );
    chk!(
        v,
        "P7.2-self-in-members",
        Must,
        None,
        1,
        "bootstrap members include the signed-in user",
        self_member
    );
    chk!(
        v,
        "P7.1-conversation-object",
        Must,
        None,
        1,
        "conversation objects carry the documented fields",
        conv_object
    );
    chk!(
        v,
        "P7.1-member-object",
        Must,
        None,
        1,
        "member objects carry the documented fields",
        member_object
    );
    chk!(
        v,
        "P7.2-conversations-are-mine",
        Must,
        None,
        2,
        "bootstrap lists joined conversations and omits unjoined public ones",
        mine_only
    );
    chk!(
        v,
        "P7.2-policies",
        Must,
        None,
        1,
        "policies.can holds booleans resolved for the user",
        policies
    );
    chk!(
        v,
        "P7.2-seq-snapshot",
        Must,
        None,
        1,
        "bootstrap seq is the log position of the snapshot",
        seq_snapshot
    );
    chk!(
        v,
        "P7.2-private-hidden",
        Must,
        None,
        2,
        "a private conversation is absent from a non-member's bootstrap",
        private_hidden
    );
    chk!(
        v,
        "P7.1-workspaces-separate",
        Must,
        None,
        1,
        "a workspace id never resolves another workspace's conversation",
        workspaces_separate
    );
}

async fn shape(c: &Ctx) -> Res {
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    ensure!(b["self"] == c.uid(0), "self is not the session user");
    ensure!(
        b["workspace"]["id"] == c.ws.as_str() && b["workspace"]["name"].is_string(),
        "workspace"
    );
    for k in ["conversations", "members", "capabilities"] {
        ensure!(b[k].is_array(), "{k} missing");
    }
    ensure!(b["groups"].is_array() || b["groups"].is_null(), "groups");
    ensure!(b["epoch"].is_string(), "epoch missing");
    ensure!(b["seq"].is_u64(), "seq missing");
    ensure!(b["policies"].is_object(), "policies missing");
    Ok(())
}

async fn self_member(c: &Ctx) -> Res {
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    ensure!(
        b["members"]
            .as_array()
            .is_some_and(|m| m.iter().any(|m| m["id"] == c.uid(0))),
        "the user is not in members"
    );
    Ok(())
}

async fn conv_object(c: &Ctx) -> Res {
    let id = c.channel(0, "channel", &[]).await?;
    let x = c.conv(0, &id).await?;
    ensure!(x["kind"] == "channel", "kind {}", x["kind"]);
    ensure!(x["name"].is_string(), "name");
    for k in ["is_member", "is_archived", "unread"] {
        ensure!(x[k].is_boolean(), "{k} must be a boolean: {x}");
    }
    ensure!(x["is_member"] == true, "is_member");
    ensure!(x["mentions"].is_u64(), "mentions");
    ensure!(x["created"].is_u64(), "created");
    ensure!(x["member_count"].is_u64(), "member_count");
    ensure!(
        x["notify_level"].is_null()
            || ["default", "all", "mentions", "none"]
                .contains(&x["notify_level"].as_str().unwrap_or("")),
        "notify_level {}",
        x["notify_level"]
    );
    Ok(())
}

async fn member_object(c: &Ctx) -> Res {
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    for m in b["members"].as_array().into_iter().flatten().take(50) {
        ensure!(
            m["id"].is_string() && m["handle"].is_string() && m["display_name"].is_string(),
            "member {m}"
        );
        ensure!(
            m["deleted"].is_boolean() || m["deleted"].is_null(),
            "deleted {m}"
        );
        ensure!(m["role"].is_string(), "role {m}");
        ensure!(
            m["is_bot"].is_boolean() || m["is_bot"].is_null(),
            "is_bot {m}"
        );
    }
    Ok(())
}

async fn mine_only(c: &Ctx) -> Res {
    let mine = c.channel(0, "channel", &[]).await?;
    let theirs = c.channel(1, "channel", &[]).await?;
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    let ids: Vec<&str> = b["conversations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x["id"].as_str())
        .collect();
    ensure!(
        ids.contains(&mine.as_str()),
        "own channel missing from bootstrap"
    );
    ensure!(
        !ids.contains(&theirs.as_str()),
        "an unjoined public channel is in bootstrap"
    );
    let j = c
        .get(0, &c.w("/conversations?filter=joinable&limit=200"))
        .await?
        .ok(200)?;
    ensure!(
        j["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x["id"] == theirs.as_str())),
        "the unjoined channel is not joinable"
    );
    ensure!(
        !j["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x["id"] == mine.as_str())),
        "a joined channel is listed as joinable"
    );
    Ok(())
}

async fn policies(c: &Ctx) -> Res {
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    let can = &b["policies"]["can"];
    ensure!(can.is_object(), "policies.can missing");
    for (k, v) in can.as_object().into_iter().flatten() {
        ensure!(v.is_boolean(), "policies.can.{k} is not a boolean");
    }
    for k in ["create_channel", "upload", "manage_workspace"] {
        ensure!(can[k].is_boolean(), "policies.can.{k} missing");
    }
    Ok(())
}

async fn seq_snapshot(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let (seq, epoch) = c.head(0).await?;
    let m = c.say(0, &conv, "after the snapshot").await?;
    let (seq2, _) = c.head(0).await?;
    ensure!(
        seq2 > seq,
        "seq did not advance after a post ({seq} then {seq2})"
    );
    let mut s = c.connect(0, Some(seq), Some(&epoch)).await?;
    let h = s.hello().await?;
    ensure!(
        h["seq"].as_u64().unwrap_or(0) >= seq2,
        "hello.seq {} is behind bootstrap {seq2}",
        h["seq"]
    );
    let e = s.wait_posted(crate::ctx::ts_of(&m)).await?;
    ensure!(
        e["seq"].as_u64().unwrap_or(0) > seq && e["seq"].as_u64().unwrap_or(0) <= seq2,
        "post seq {} outside ({seq}, {seq2}]",
        e["seq"]
    );
    Ok(())
}

async fn private_hidden(c: &Ctx) -> Res {
    let p = c.channel(0, "private", &[]).await?;
    let b = c.get(1, &c.w("/bootstrap")).await?.ok(200)?;
    ensure!(
        !b["conversations"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x["id"] == p.as_str())),
        "private conversation in a stranger's bootstrap"
    );
    c.get(1, &c.w(&format!("/conversations/{p}/messages")))
        .await?
        .err(404, "not_found")?;
    let r = c.post_body(1, &p, json!({"text": "hi"})).await?;
    ensure!(
        r.status == 404,
        "posting into a private conversation answered {}",
        r.status
    );
    let j = c
        .get(1, &c.w("/conversations?filter=joinable&limit=200"))
        .await?
        .ok(200)?;
    ensure!(
        !j["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x["id"] == p.as_str())),
        "a private conversation is browsable"
    );
    Ok(())
}

async fn workspaces_separate(c: &Ctx) -> Res {
    let conv = c.channel(0, "channel", &[]).await?;
    let r = c
        .get(
            0,
            &format!("/v1/workspaces/w_other_workspace/conversations/{conv}/messages"),
        )
        .await?;
    r.err(404, "not_found")?;
    Ok(())
}
