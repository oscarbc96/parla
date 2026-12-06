//! P9.1 people: the directory, profiles, preferences, status, presence and
//! user groups, and the language of the own profile (P6.4a).

use serde_json::{Value, json};

use crate::ctx::{Ctx, ts_of};
use crate::{Check, Res, chk, ensure, skip};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P9.1-lookup",
        Must,
        Some("member_lookup"),
        2,
        "members?ids= returns the known ids and omits unknown ones; over 100 is 400",
        lookup
    );
    chk!(
        v,
        "P9.1-directory-search",
        Must,
        None,
        2,
        "members?query= matches the start of handle and name",
        directory
    );
    chk!(
        v,
        "P9.1-profile",
        Must,
        None,
        2,
        "a profile is a member plus its extra fields",
        profile
    );
    chk!(
        v,
        "P9.1-profile-update",
        Must,
        None,
        2,
        "profile changes send member_updated and validate their fields",
        profile_update
    );
    chk!(
        v,
        "P9.1-status",
        Must,
        Some("status"),
        2,
        "status sets, expires nothing early, clears, and a repeat sends nothing",
        status
    );
    chk!(
        v,
        "P9.1-presence",
        Must,
        Some("presence"),
        2,
        "presence setting and presence_subscribe",
        presence
    );
    chk!(
        v,
        "P9.1-dnd",
        Must,
        Some("dnd"),
        2,
        "do-not-disturb snooze, schedule and lookup",
        dnd
    );
    chk!(
        v,
        "P9.1-user-groups",
        Must,
        Some("user_groups"),
        2,
        "user groups: admins manage, members list; reserved handles refused",
        user_groups
    );
    chk!(
        v,
        "P9.1-people-filters",
        Must,
        Some("people_filters"),
        1,
        "the member directory filters by role and group and refuses unknown roles",
        people_filters
    );
    chk!(
        v,
        "P9.1-user-preferences",
        Must,
        Some("user_preferences"),
        1,
        "synced preferences merge, validate, and are bounded",
        user_preferences
    );
    chk!(
        v,
        "P9.1-pronunciation",
        Must,
        Some("name_pronunciation"),
        1,
        "pronunciation is part of the own profile and can be cleared",
        pronunciation
    );
    chk!(
        v,
        "P6.4a-server-languages",
        Must,
        Some("server_languages"),
        1,
        "the own profile has a language (en, es or ca) that can be set and cleared; others are 400",
        server_languages
    );
    chk!(
        v,
        "P9.1.d4-member-by-email",
        Must,
        None,
        1,
        "GET /members?email= answers a page of at most one member (an unknown address gives an empty page, never an error)",
        member_by_email
    );
}

fn now_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

async fn lookup(c: &Ctx) -> Res {
    let ids = format!("{},{},u_unknown_id", c.uid(0), c.uid(1));
    let j = c
        .get(0, &c.w(&format!("/members?ids={ids}")))
        .await?
        .ok(200)?;
    let got: Vec<&str> = j["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str())
        .collect();
    ensure!(
        got.len() == 2 && got.contains(&c.uid(0)) && got.contains(&c.uid(1)),
        "lookup returned {got:?}"
    );
    let many: Vec<String> = (0..101).map(|i| format!("u_{i}")).collect();
    let r = c
        .get(0, &c.w(&format!("/members?ids={}", many.join(","))))
        .await?;
    ensure!(r.status == 400, "101 ids answered {}", r.status);
    Ok(())
}

async fn directory(c: &Ctx) -> Res {
    let h = c.users[1].handle.clone();
    ensure!(!h.is_empty(), "user 1 has no handle");
    let q = &h[..h.len().min(3)];
    let j = c
        .get(0, &c.w(&format!("/members?query={q}")))
        .await?
        .ok(200)?;
    ensure!(
        j["items"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|m| m["id"] == c.uid(1)),
        "query `{q}` did not find {h}"
    );
    let j = c
        .get(0, &c.w("/members?query=zzzz-nobody-has-this"))
        .await?
        .ok(200)?;
    ensure!(
        j["items"].as_array().is_some_and(Vec::is_empty),
        "a query that matches nothing returned members"
    );
    Ok(())
}

async fn profile(c: &Ctx) -> Res {
    let j = c
        .get(0, &c.w(&format!("/members/{}/profile", c.uid(1))))
        .await?
        .ok(200)?;
    ensure!(
        j["id"] == c.uid(1) && j["handle"].is_string(),
        "profile {j}"
    );
    c.get(0, &c.w("/members/u_does_not_exist/profile"))
        .await?
        .err(404, "not_found")?;
    Ok(())
}

async fn profile_update(c: &Ctx) -> Res {
    let mut s = c.live(1).await?;
    let title = c.uniq("title");
    let j = c
        .patch(0, "/v1/me/profile", json!({"title": title}))
        .await?;
    let j = j.ok(200)?;
    ensure!(j["title"] == title.as_str(), "profile after patch {j}");
    let e = s
        .wait_ty("member_updated", |f| f["member"]["id"] == c.uid(0))
        .await?;
    ensure!(e["member"]["handle"].is_string(), "event {e}");
    let r = c
        .patch(
            0,
            "/v1/me/profile",
            json!({"display_name": "x".repeat(101)}),
        )
        .await?;
    ensure!(
        r.status == 400,
        "a 101 character name answered {}",
        r.status
    );
    let r = c
        .patch(0, "/v1/me/profile", json!({"handle": "Bad Handle!"}))
        .await?;
    ensure!(r.status == 400, "an invalid handle answered {}", r.status);
    let r = c
        .patch(0, "/v1/me/profile", json!({"handle": c.users[1].handle}))
        .await?;
    ensure!(r.status == 409, "a taken handle answered {}", r.status);
    let j = c
        .patch(0, "/v1/me/profile", json!({"title": null}))
        .await?
        .ok(200)?;
    ensure!(
        j["title"].is_null(),
        "null did not clear the title: {}",
        j["title"]
    );
    Ok(())
}

async fn status(c: &Ctx) -> Res {
    let mut s = c.live(1).await?;
    let body =
        json!({"emoji": ":palm_tree:", "text": "away", "expires": now_us() + 3_600_000_000u64});
    let r = c.put(0, "/v1/me/status", body.clone()).await?;
    ensure!(r.status == 204, "status answered {}", r.status);
    let e = s
        .wait_ty("member_updated", |f| f["member"]["id"] == c.uid(0))
        .await?;
    ensure!(e["member"]["status"]["text"] == "away", "event {e}");
    let before = s.seen.len();
    c.put(0, "/v1/me/status", body).await?;
    let m = c
        .say(1, &c.channel(1, "channel", &[0]).await?, "sentinel")
        .await?;
    s.wait_posted(ts_of(&m)).await?;
    ensure!(
        !s.seen[before..]
            .iter()
            .any(|f| f["type"] == "member_updated" && f["member"]["id"] == c.uid(0)),
        "an unchanged status sent member_updated"
    );
    let r = c
        .put(0, "/v1/me/status", json!({"text": "x".repeat(101)}))
        .await?;
    ensure!(
        r.status == 400,
        "a 101 character status answered {}",
        r.status
    );
    let r = c.put(0, "/v1/me/status", serde_json::Value::Null).await?;
    ensure!(r.status == 204, "clearing answered {}", r.status);
    let e = s
        .wait_ty("member_updated", |f| {
            f["member"]["id"] == c.uid(0) && f["member"]["status"]["text"] != "away"
        })
        .await?;
    ensure!(
        e["member"]["status"].is_null() || e["member"]["status"]["text"] == "",
        "cleared status {e}"
    );
    Ok(())
}

async fn presence(c: &Ctx) -> Res {
    let r = c
        .put(0, "/v1/me/presence", json!({"setting": "away"}))
        .await?;
    ensure!(r.status == 204, "presence answered {}", r.status);
    let r = c
        .put(0, "/v1/me/presence", json!({"setting": "sideways"}))
        .await?;
    ensure!(r.status == 400, "an unknown setting answered {}", r.status);
    c.put(0, "/v1/me/presence", json!({"setting": "auto"}))
        .await?;
    if !c.has_cap("presence_watch") {
        skip!("presence_watch not advertised");
    }
    let mut s = c.live(0).await?;
    let _other = c.live(1).await?;
    s.send_json(&json!({"type": "presence_subscribe", "users": [c.uid(1)]}))
        .await?;
    let p = s.wait_ty("presence", |f| f["user"] == c.uid(1)).await?;
    ensure!(
        p["active"] == true && p.get("seq").is_none(),
        "presence frame {p}"
    );
    Ok(())
}

async fn dnd(c: &Ctx) -> Res {
    let until = now_us() + 3_600_000_000u64;
    let mut s = c.live(1).await?;
    let j = c
        .put(0, "/v1/me/dnd", json!({"snooze_until": until}))
        .await?;
    ensure!(
        j.status == 200 || j.status == 204,
        "dnd put answered {}",
        j.status
    );
    let g = c.get(0, "/v1/me/dnd").await?.ok(200)?;
    ensure!(
        g["enabled"] == true && g["snooze_until"] == until,
        "dnd {g}"
    );
    let e = s.wait_ty("dnd_changed", |f| f["user"] == c.uid(0)).await?;
    ensure!(e["dnd"]["enabled"] == true, "event {e}");
    let others = c
        .get(
            1,
            &format!("/v1/workspaces/{}/dnd?users={}", c.ws, c.uid(0)),
        )
        .await?
        .ok(200)?;
    ensure!(others[c.uid(0)]["enabled"] == true, "dnd lookup {others}");
    ensure!(
        others[c.uid(0)]["schedule"].is_null(),
        "the schedule is visible to others"
    );
    let r = c.get(1, &c.w("/dnd?users=")).await?;
    ensure!(r.status == 400, "an empty users list answered {}", r.status);
    c.put(0, "/v1/me/dnd", json!({"snooze_until": null}))
        .await?;
    ensure!(
        c.get(0, "/v1/me/dnd").await?.ok(200)?["enabled"] == false,
        "snooze not cleared"
    );
    Ok(())
}

async fn user_groups(c: &Ctx) -> Res {
    c.get(1, &c.w("/user-groups")).await?.ok(200)?;
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin");
    }
    let handle = c.uniq("ug").replace('-', "");
    let mut s = c.live(1).await?;
    let g = c
        .post(
            0,
            &c.w("/user-groups"),
            json!({"handle": handle, "name": "Conformance", "member_ids": [c.uid(1)]}),
        )
        .await?
        .ok(201)?;
    ensure!(g["member_ids"] == json!([c.uid(1)]), "group {g}");
    s.wait_ty("user_groups_changed", |_| true).await?;
    for reserved in ["here", "channel", "everyone"] {
        let r = c
            .post(
                0,
                &c.w("/user-groups"),
                json!({"handle": reserved, "name": "x"}),
            )
            .await?;
        ensure!(
            r.status == 409 || r.status == 400,
            "reserved handle {reserved} answered {}",
            r.status
        );
    }
    let r = c
        .post(
            1,
            &c.w("/user-groups"),
            json!({"handle": c.uniq("ug2").replace('-', ""), "name": "x"}),
        )
        .await?;
    ensure!(r.status == 403, "a member created a group: {}", r.status);
    let gid = g["id"].as_str().unwrap_or("");
    let r = c.delete(0, &c.w(&format!("/user-groups/{gid}"))).await?;
    ensure!(r.status == 204, "delete answered {}", r.status);
    Ok(())
}

async fn people_filters(c: &Ctx) -> Res {
    let r = c.get(0, &c.w("/members?role=wizard")).await?;
    ensure!(r.status == 400, "unknown role answered {}", r.status);
    let l = c.get(0, &c.w("/members?role=member&limit=5")).await?;
    ensure!(l.status == 200, "role filter answered {}", l.status);
    let l = c.get(0, &c.w("/members?group=ug_nobody")).await?.ok(200)?;
    ensure!(
        l["items"].as_array().is_some_and(Vec::is_empty),
        "unknown group matched {l}"
    );
    Ok(())
}

async fn user_preferences(c: &Ctx) -> Res {
    let p = "/v1/me/preferences";
    let r = c
        .patch(0, p, json!({"skin_tone": 2, "x_conformance": {"a": 1}}))
        .await?
        .ok(200)?;
    ensure!(
        r["preferences"]["skin_tone"] == 2 && r["preferences"]["x_conformance"]["a"] == 1,
        "{r}"
    );
    let r = c.patch(0, p, json!({"skin_tone": 9})).await?;
    ensure!(r.status == 400, "bad skin_tone answered {}", r.status);
    let r = c.patch(0, p, json!({"x_big": "z".repeat(20_000)})).await?;
    ensure!(r.status == 413, "oversized answered {}", r.status);
    let r = c
        .patch(0, p, json!({"skin_tone": null, "x_conformance": null}))
        .await?
        .ok(200)?;
    ensure!(
        r["preferences"].get("skin_tone").is_none()
            && r["preferences"].get("x_conformance").is_none(),
        "{r}"
    );
    Ok(())
}

async fn pronunciation(c: &Ctx) -> Res {
    let r = c
        .patch(
            0,
            "/v1/me/profile",
            json!({"pronunciation": "ko-nform-ans"}),
        )
        .await?
        .ok(200)?;
    ensure!(r["pronunciation"] == "ko-nform-ans", "{r}");
    let r = c
        .patch(
            0,
            "/v1/me/profile",
            json!({"pronunciation": "x".repeat(101)}),
        )
        .await?;
    ensure!(r.status == 400, "long pronunciation answered {}", r.status);
    let r = c
        .patch(0, "/v1/me/profile", json!({"pronunciation": null}))
        .await?
        .ok(200)?;
    ensure!(r.get("pronunciation").is_none(), "not cleared: {r}");
    Ok(())
}

async fn server_languages(c: &Ctx) -> Res {
    let me = c.uid(0).to_owned();
    let get = || async {
        c.get(0, &c.w(&format!("/members/{me}/profile")))
            .await?
            .ok(200)
    };
    let before = get().await?["language"].clone();
    let res = server_languages_inner(c, &get).await;
    let restore = if before.is_null() {
        json!(null)
    } else {
        before
    };
    let _ = c
        .patch(0, "/v1/me/profile", json!({"language": restore}))
        .await;
    res
}

async fn server_languages_inner<F, Fut>(c: &Ctx, get: &F) -> Res
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Result<Value, crate::Fail>>,
{
    for l in ["en", "es", "ca"] {
        c.patch(0, "/v1/me/profile", json!({"language": l}))
            .await?
            .ok(200)?;
        ensure!(get().await?["language"] == l, "language {l} was not kept");
    }
    for bad in [json!("xx"), json!("es-ES"), json!(3)] {
        let r = c
            .patch(0, "/v1/me/profile", json!({"language": bad}))
            .await?;
        ensure!(r.status == 400, "{bad} answered {}", r.status);
    }
    c.patch(0, "/v1/me/profile", json!({"language": null}))
        .await?
        .ok(200)?;
    ensure!(
        get().await?["language"].is_null(),
        "language was not cleared"
    );
    Ok(())
}

async fn member_by_email(c: &Ctx) -> Res {
    let page = c
        .get(0, &c.w("/members?email=nobody-d4%40example.invalid"))
        .await?
        .ok(200)?;
    ensure!(
        page["items"].as_array().is_some_and(Vec::is_empty),
        "an unknown address found someone: {page}"
    );
    Ok(())
}
