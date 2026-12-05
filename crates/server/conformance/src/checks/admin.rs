//! P11 administration: settings, channels, workspaces, invites and export
//! schedules, and the P9.62 access logs.

use serde_json::{Value, json};

use crate::ctx::Ctx;
use crate::{Check, Res, chk, ensure, skip};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P11.1-settings-read",
        Must,
        Some("admin"),
        1,
        "any member reads /settings",
        settings_read
    );
    chk!(
        v,
        "P11.1-admin-forbidden",
        Must,
        Some("admin"),
        2,
        "a plain member is 403 on administration calls",
        forbidden
    );
    chk!(
        v,
        "P11.1-settings-patch",
        Must,
        Some("admin"),
        2,
        "an administrator patches settings; policies_changed and workspace_updated follow",
        settings_patch
    );
    chk!(
        v,
        "P11.1-settings-validate",
        Must,
        Some("admin"),
        1,
        "an out-of-range setting is 400 and changes nothing",
        settings_validate
    );
    chk!(
        v,
        "P11.1-overview",
        Must,
        Some("admin"),
        1,
        "overview and member list have the documented shape",
        overview
    );
    chk!(
        v,
        "P11.1-workspaces",
        Should,
        Some("admin"),
        1,
        "GET /v1/admin/workspaces lists the organisation's workspaces",
        workspaces
    );
    chk!(
        v,
        "P11-admin-channels",
        Must,
        Some("admin_channels"),
        2,
        "GET /admin/conversations lists channels for admins only, with filters and paging",
        admin_channels
    );
    chk!(
        v,
        "P9.62-sign-ins",
        Must,
        Some("access_logs"),
        1,
        "GET /me/sign-ins pages the caller's own sign-in records; a bad limit is 400",
        sign_ins
    );
    chk!(
        v,
        "P9.62-integration-log",
        Must,
        Some("access_logs"),
        2,
        "the integration log is readable by workspace admins only, filtered by kind and paged",
        integration_log
    );
    chk!(
        v,
        "P11.workspace-deletion",
        Must,
        Some("workspace_deletion"),
        1,
        "an unknown workspace is 404 to restore and never deleted, and the organisation list carries deleted_at and purge_at",
        workspace_deletion
    );
    chk!(
        v,
        "P9.60.5-invite-resend",
        Must,
        Some("invite_resend"),
        1,
        "a pending invite is resent under a new link; a second resend at once is 429, a revoked invite 409, an unknown one 404",
        invite_resend
    );
    chk!(
        v,
        "P11.d2-settings-flags",
        Must,
        None,
        1,
        "the workspace settings carry calls_enabled, display_real_names, members_edit_names and members_edit_email as booleans, and display_real_names round-trips",
        settings_flags
    );
    chk!(
        v,
        "P9.60.d2-invite-note-and-guest-end",
        Must,
        None,
        1,
        "an invite carries a bounded plain note (501 characters is 400) and, for a guest only, an end date ahead",
        invite_note
    );
    chk!(
        v,
        "P11.d2-export-schedules",
        Must,
        None,
        1,
        "an export schedule is created (201), listed, refused a second time (409) and deleted (204); an unknown frequency is 400",
        export_schedules
    );
    chk!(
        v,
        "P11.d2-export-schedule-patch",
        Must,
        None,
        1,
        "an export schedule takes PATCH of frequency, no_files and keep (a new frequency moves next_run; an unknown one is 400) and is deleted afterwards",
        export_schedule_patch
    );
}

async fn settings_read(c: &Ctx) -> Res {
    let j = c.get(0, &c.w("/settings")).await?.ok(200)?;
    ensure!(j["name"].is_string(), "settings.name missing: {j}");
    Ok(())
}

async fn forbidden(c: &Ctx) -> Res {
    if c.is_admin(1) {
        skip!("user 1 is an administrator");
    }
    let r = c
        .patch(1, &c.w("/settings"), json!({"description": "x"}))
        .await?;
    r.err(403, "forbidden")?;
    let r = c.get(1, &c.w("/admin/members")).await?;
    r.err(403, "forbidden")?;
    let r = c.get(1, &c.w("/admin/overview")).await?;
    ensure!(r.status == 403, "overview answered {}", r.status);
    let r = c
        .patch(
            1,
            &c.w(&format!("/admin/members/{}", c.uid(0))),
            json!({"role": "guest"}),
        )
        .await?;
    ensure!(r.status == 403, "a member changed a role: {}", r.status);
    Ok(())
}

async fn settings_patch(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let old = c.get(0, &c.w("/settings")).await?.ok(200)?;
    let mut s = c.live(1).await?;
    let d = c.uniq("desc");
    let j = c
        .patch(0, &c.w("/settings"), json!({"description": d}))
        .await?
        .ok(200)?;
    ensure!(j["description"] == d.as_str(), "patched settings {j}");
    ensure!(
        c.get(1, &c.w("/settings")).await?.ok(200)?["description"] == d.as_str(),
        "not persisted"
    );
    let name = c.uniq("ws");
    c.patch(0, &c.w("/settings"), json!({"name": name}))
        .await?
        .ok(200)?;
    let e = s
        .wait_ty("workspace_updated", |f| {
            f["workspace"]["name"] == name.as_str()
        })
        .await?;
    ensure!(e["workspace"]["id"] == c.ws.as_str(), "event {e}");
    c.patch(
        0,
        &c.w("/settings"),
        json!({"name": old["name"], "description": old["description"]}),
    )
    .await?;
    let before = c.get(1, &c.w("/bootstrap")).await?.ok(200)?["policies"]["edit_window_s"].clone();
    c.patch(0, &c.w("/settings"), json!({"edit_window_minutes": 7}))
        .await?
        .ok(200)?;
    let e = s.wait_ty("policies_changed", |_| true).await?;
    ensure!(
        e["policies"]["edit_window_s"] == 420,
        "policies_changed {e}"
    );
    c.patch(
        0,
        &c.w("/settings"),
        json!({"edit_window_minutes": serde_json::Value::Null}),
    )
    .await?
    .ok(200)?;
    let _ = before;
    Ok(())
}

async fn settings_validate(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let before = c.get(0, &c.w("/settings")).await?.ok(200)?;
    for body in [
        json!({"retention_days": 0}),
        json!({"edit_window_minutes": 999999999}),
        json!({"default_tz": "Not/AZone"}),
    ] {
        let r = c.patch(0, &c.w("/settings"), body.clone()).await?;
        ensure!(r.status == 400, "{body} answered {}", r.status);
    }
    ensure!(
        c.get(0, &c.w("/settings")).await?.ok(200)? == before,
        "a refused patch changed the settings"
    );
    Ok(())
}

async fn overview(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let o = c.get(0, &c.w("/admin/overview")).await?.ok(200)?;
    for k in ["members", "conversations", "messages"] {
        ensure!(o[k].is_u64(), "overview.{k} missing: {o}");
    }
    let m = c.get(0, &c.w("/admin/members?limit=2")).await?.ok(200)?;
    ensure!(
        m["items"].is_array() && m["items"][0]["role"].is_string(),
        "member list {m}"
    );
    ensure!(
        m["items"].as_array().is_some_and(|a| a.len() <= 2),
        "limit ignored"
    );
    Ok(())
}

async fn workspaces(c: &Ctx) -> Res {
    let r = c.get(0, "/v1/admin/workspaces").await?;
    if r.status == 403 {
        skip!("user 0 is not an organisation owner");
    }
    let j = r.ok(200)?;
    ensure!(
        j["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|w| w["id"] == c.ws.as_str())),
        "the workspace is not listed: {j}"
    );
    Ok(())
}

async fn admin_channels(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let conv = c.channel(1, "private", &[]).await?;
    let l = c
        .get(0, &c.w("/admin/conversations?kind=private&limit=200"))
        .await?
        .ok(200)?;
    ensure!(
        l["items"].to_string().contains(&conv),
        "private channel missing"
    );
    let item = l["items"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["id"] == conv.as_str()))
        .cloned()
        .unwrap_or_default();
    ensure!(
        item["member_count"].is_u64() && item["kind"] == "private" && item["is_member"] == false,
        "item {item}"
    );
    let r = c.get(1, &c.w("/admin/conversations")).await?;
    ensure!(r.status == 403, "a member answered {}", r.status);
    let r = c.get(0, &c.w("/admin/conversations?sort=loud")).await?;
    ensure!(r.status == 400, "bad sort answered {}", r.status);
    Ok(())
}

async fn sign_ins(c: &Ctx) -> Res {
    let v = c.get(0, "/v1/me/sign-ins?limit=5").await?.ok(200)?;
    ensure!(v["items"].is_array(), "items missing: {v}");
    for r in v["items"].as_array().into_iter().flatten() {
        for k in ["id", "at", "address", "device", "method", "outcome"] {
            ensure!(r.get(k).is_some(), "a record lacks {k}: {r}");
        }
    }
    for bad in ["limit=0", "limit=101", "cursor=junk"] {
        let r = c.get(0, &format!("/v1/me/sign-ins?{bad}")).await?;
        ensure!(r.status == 400, "{bad} answered {}", r.status);
    }
    Ok(())
}

async fn integration_log(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let v = c.get(0, &c.w("/integration-log?limit=5")).await?.ok(200)?;
    ensure!(v["items"].is_array(), "items missing: {v}");
    let r = c.get(0, &c.w("/integration-log?kind=nope")).await?;
    ensure!(r.status == 400, "an unknown kind answered {}", r.status);
    if !c.is_admin(1) {
        let r = c.get(1, &c.w("/integration-log")).await?;
        ensure!(r.status == 403, "a member read it: {}", r.status);
    }
    Ok(())
}

async fn workspace_deletion(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let r = c
        .send(
            None,
            "DELETE",
            "/v1/admin/workspaces/w_nope",
            Some(json!({})),
        )
        .await?;
    ensure!(r.status == 401, "no token answered {}", r.status);
    let r = c
        .post(0, "/v1/admin/workspaces/w_nope/restore", json!({}))
        .await?;
    ensure!(
        r.status == 404,
        "restoring an unknown one answered {}",
        r.status
    );
    // An unknown workspace is never deleted: without a valid proof it is
    // refused, with one it is not found.
    let r = c
        .send(
            Some(0),
            "DELETE",
            "/v1/admin/workspaces/w_nope",
            Some(json!({"password": "definitely not the password"})),
        )
        .await?;
    ensure!(
        matches!(r.status, 400 | 403 | 404),
        "deleting an unknown workspace answered {}",
        r.status
    );
    let list = c.get(0, "/v1/admin/workspaces").await?;
    if list.status == 403 {
        skip!("user 0 is not an organisation owner");
    }
    let v = list.ok(200)?;
    let items = v["items"].as_array().cloned().unwrap_or_default();
    ensure!(
        items.iter().any(|w| w["id"] == c.ws.as_str()),
        "the workspace is no longer listed"
    );
    for w in &items {
        ensure!(
            w.get("deleted_at").is_some() && w.get("purge_at").is_some(),
            "a row lacks deleted_at or purge_at: {w}"
        );
    }
    Ok(())
}

async fn invite_resend(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let created = c
        .post(
            0,
            &c.w("/admin/invites"),
            json!({"email": format!("{}@example.org", c.uniq("resend")), "role": "member"}),
        )
        .await?
        .ok(201)?;
    let id = created["id"].as_str().unwrap_or("").to_owned();
    let res = invite_resend_inner(c, &created, &id).await;
    let _ = c.delete(0, &c.w(&format!("/admin/invites/{id}"))).await;
    res
}

async fn invite_resend_inner(c: &Ctx, created: &Value, id: &str) -> Res {
    let path = format!("/v1/admin/invites/{id}/resend");
    let r = c.post(0, &path, json!({})).await?.ok(200)?;
    ensure!(r["id"] == id, "another invite came back: {r}");
    let (old, new) = (created["url"].as_str(), r["url"].as_str());
    ensure!(
        new.is_some() && new != old,
        "the resent invite has no new link: {r}"
    );
    ensure!(r.get("emailed").is_some(), "emailed is missing: {r}");
    let again = c.post(0, &path, json!({})).await?;
    ensure!(
        again.status == 429 && again.headers.contains_key("retry-after"),
        "a second resend at once answered {}",
        again.status
    );
    c.delete(0, &c.w(&format!("/admin/invites/{id}")))
        .await?
        .ok(204)?;
    let r = c.post(0, &path, json!({})).await?;
    ensure!(r.status == 409, "a revoked invite answered {}", r.status);
    let r = c
        .post(0, "/v1/admin/invites/inv_nope/resend", json!({}))
        .await?;
    ensure!(r.status == 404, "an unknown invite answered {}", r.status);
    let r = c.send(None, "POST", &path, Some(json!({}))).await?;
    ensure!(r.status == 401, "no token answered {}", r.status);
    Ok(())
}

async fn settings_flags(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let s = c.get(0, &c.w("/settings")).await?.ok(200)?;
    for k in [
        "calls_enabled",
        "display_real_names",
        "members_edit_names",
        "members_edit_email",
    ] {
        ensure!(s[k].is_boolean(), "{k} is not a boolean: {}", s[k]);
    }
    let old = s["display_real_names"].as_bool().unwrap_or(false);
    let r = c
        .patch(0, &c.w("/settings"), json!({"display_real_names": !old}))
        .await?
        .ok(200)?;
    let after = r["display_real_names"].as_bool();
    c.patch(0, &c.w("/settings"), json!({"display_real_names": old}))
        .await?
        .ok(200)?;
    ensure!(after == Some(!old), "the flag did not change: {r}");
    let bad = c
        .patch(0, &c.w("/settings"), json!({"display_real_names": "yes"}))
        .await?;
    ensure!(bad.status == 400, "a non-boolean answered {}", bad.status);
    Ok(())
}

async fn invite_note(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let path = c.w("/admin/invites");
    let long = "n".repeat(501);
    let r = c.post(0, &path, json!({"message": long})).await?;
    ensure!(
        r.status == 400,
        "a 501 character note answered {}",
        r.status
    );
    let r = c
        .post(
            0,
            &path,
            json!({"role": "member", "guest_expires": 4_102_444_800_000_000u64}),
        )
        .await?;
    ensure!(
        r.status == 400,
        "an end date on a member invite answered {}",
        r.status
    );
    let made = c
        .post(
            0,
            &path,
            json!({
                "role": "guest", "message": "Welcome aboard",
                "guest_expires": 4_102_444_800_000_000u64
            }),
        )
        .await?
        .ok(201)?;
    let id = made["id"].as_str().unwrap_or("").to_owned();
    let res = (|| {
        ensure!(made["message"] == "Welcome aboard", "no note: {made}");
        ensure!(
            made["guest_expires"] == 4_102_444_800_000_000u64,
            "no end date: {made}"
        );
        Ok(())
    })();
    let _ = c.delete(0, &c.w(&format!("/admin/invites/{id}"))).await;
    res
}

async fn export_schedules(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let path = c.w("/export-schedules");
    let bad = c.post(0, &path, json!({"frequency": "hourly"})).await?;
    ensure!(
        bad.status == 400,
        "an unknown frequency answered {}",
        bad.status
    );
    let made = c
        .post(
            0,
            &path,
            json!({"frequency": "weekly", "no_files": true, "keep": 3}),
        )
        .await?;
    if made.status == 409 {
        skip!("the workspace already has a schedule");
    }
    let made = made.ok(201)?;
    let id = made["id"].as_str().unwrap_or("").to_owned();
    let res = export_schedules_inner(c, &path, &id).await;
    let _ = c.delete(0, &format!("{path}/{id}")).await;
    res
}

async fn export_schedule_patch(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let path = c.w("/export-schedules");
    let made = c
        .post(
            0,
            &path,
            json!({"frequency": "daily", "no_files": true, "keep": 2}),
        )
        .await?;
    if made.status == 409 {
        skip!("the workspace already has a schedule");
    }
    let made = made.ok(201)?;
    let id = made["id"].as_str().unwrap_or("").to_owned();
    let res = export_schedule_patch_inner(c, &path, &id, &made).await;
    let _ = c.delete(0, &format!("{path}/{id}")).await;
    res
}

async fn export_schedule_patch_inner(c: &Ctx, path: &str, id: &str, made: &Value) -> Res {
    let before = made["next_run"].as_u64().unwrap_or(0);
    let bad = c
        .patch(0, &format!("{path}/{id}"), json!({"frequency": "hourly"}))
        .await?;
    ensure!(
        bad.status == 400,
        "an unknown frequency answered {}",
        bad.status
    );
    let got = c
        .patch(
            0,
            &format!("{path}/{id}"),
            json!({"frequency": "weekly", "keep": 5}),
        )
        .await?
        .ok(200)?;
    ensure!(
        got["frequency"] == "weekly" && got["keep"] == 5 && got["no_files"] == true,
        "the patch did not keep the fields it was not given: {got}"
    );
    ensure!(
        got["next_run"].as_u64().unwrap_or(0) > before,
        "the new recurrence did not move the next run: {made} -> {got}"
    );
    let l = c.get(0, path).await?.ok(200)?;
    ensure!(
        l["schedules"].as_array().is_some_and(|a| a
            .iter()
            .any(|s| s["id"] == id && s["frequency"] == "weekly")),
        "the changed schedule is not listed: {l}"
    );
    Ok(())
}

async fn export_schedules_inner(c: &Ctx, path: &str, id: &str) -> Res {
    let l = c.get(0, path).await?.ok(200)?;
    ensure!(
        l["schedules"]
            .as_array()
            .is_some_and(|a| a.iter().any(|s| s["id"] == id)),
        "the schedule is not listed: {l}"
    );
    let again = c.post(0, path, json!({"frequency": "daily"})).await?;
    ensure!(
        again.status == 409,
        "a second one answered {}",
        again.status
    );
    c.delete(0, &format!("{path}/{id}")).await?.ok(204)?;
    Ok(())
}
