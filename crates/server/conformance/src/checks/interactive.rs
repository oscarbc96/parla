//! Interactive elements, modal views and forms (P9.9, P9.12), and workflows:
//! branches, actions, steps of apps and the list row trigger (P9.11, P9.11a).

use serde_json::{Value, json};

use crate::ctx::Ctx;
use crate::{Check, Res, chk, ensure, skip};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P9.9-interactive-elements",
        Must,
        Some("interactive_elements"),
        2,
        "a bot posts pickers, menus and choices; unknown kinds, bad definitions and submissions are 400",
        interactive_elements
    );
    chk!(
        v,
        "P9.12-modal-views",
        Must,
        Some("modal_views"),
        1,
        "views are updated and pushed by id; unknown views are 404",
        modal_views
    );
    chk!(
        v,
        "P9.11-workflow-branches",
        Must,
        Some("workflow_branches"),
        1,
        "an if step runs one arm; bad arms and deep nesting are 400",
        workflow_branches
    );
    chk!(
        v,
        "P9.11-workflow-actions",
        Must,
        Some("workflow_actions"),
        1,
        "reply, channel, topic, reaction and row steps and the channel_created trigger are accepted and a channel is created by a run",
        workflow_actions
    );
    chk!(
        v,
        "P9.11a-workflow-app-steps",
        Must,
        Some("workflow_app_steps"),
        1,
        "a bot registers a step with typed inputs and outputs (201, then 200), more than 20 fields or an unknown type is 400, a workflow may name only a registered step, and a run that does not exist is 404 to answer",
        workflow_app_steps
    );
    chk!(
        v,
        "P9.11a-list-row-trigger",
        Must,
        Some("workflow_app_steps"),
        1,
        "a workflow may be triggered by list_row_changed of a list the owner can read; the trigger names the list and a missing or unknown list is refused",
        list_row_trigger
    );
    chk!(
        v,
        "P9.12-view-action-routes",
        Must,
        Some("app_view_actions"),
        1,
        "using a control or asking for options of a form that does not exist is 404 for a member and 401 without a token",
        view_action_routes
    );
}

fn opts(values: &[&str]) -> Value {
    json!(
        values
            .iter()
            .map(|v| json!({"value": v, "label": v}))
            .collect::<Vec<_>>()
    )
}

fn block(elements: Value) -> Value {
    json!({"text": "pick", "content": {"blocks": [
        {"type": "paragraph", "inlines": [{"type": "text", "text": "pick"}]},
        {"type": "actions", "elements": elements}]}})
}

async fn interactive_elements(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin, so cannot create a bot");
    }
    let conv = c.channel(0, "channel", &[1]).await?;
    let hidden = c.channel(0, "private", &[]).await?;
    let bot = c
        .post(
            0,
            &c.w("/bots"),
            json!({"handle": c.uniq("elbot"), "display_name": "elements"}),
        )
        .await?
        .ok(201)?;
    let bot_id = bot["id"].as_str().unwrap_or("").to_owned();
    let res = interactive_inner(c, &conv, &hidden, &bot_id).await;
    let _ = c.delete(0, &c.w(&format!("/bots/{bot_id}"))).await;
    res
}

async fn interactive_inner(c: &Ctx, conv: &str, hidden: &str, bot: &str) -> Res {
    let t = c
        .post(
            0,
            &c.w(&format!("/bots/{bot}/tokens")),
            json!({"name": "conf", "scopes": super::BOT_SCOPES}),
        )
        .await?
        .ok(201)?;
    let token = t["token"].as_str().unwrap_or("").to_owned();
    c.post(
        0,
        &c.w(&format!("/conversations/{conv}/members")),
        json!({"user_ids": [bot]}),
    )
    .await?
    .ok(200)?;
    let path = c.w(&format!("/conversations/{conv}/messages"));
    let els = json!([
        {"type": "multi_select", "id": "ms", "options": opts(&["a", "b", "c"]), "max_selected": 2},
        {"type": "person_picker", "id": "pp"},
        {"type": "conversation_picker", "id": "cp"},
        {"type": "date_picker", "id": "dp", "initial": "2030-02-03"},
        {"type": "time_picker", "id": "tp", "initial": "09:30"},
        {"type": "overflow", "id": "ov", "options": opts(&["x", "y"])},
        {"type": "checkboxes", "id": "cb", "options": opts(&["x", "y"])},
        {"type": "radio_buttons", "id": "rb", "options": opts(&["x", "y"])}
    ]);
    let r = c
        .send_token(&token, "POST", &path, Some(block(els)))
        .await?;
    let m = r.ok(201)?;
    let ts = m["ts"].as_u64().unwrap_or(0);
    let kinds = m["content"]["blocks"][1]["elements"].to_string();
    for k in [
        "multi_select",
        "person_picker",
        "conversation_picker",
        "date_picker",
        "time_picker",
        "overflow",
        "checkboxes",
        "radio_buttons",
    ] {
        ensure!(kinds.contains(k), "{k} was not stored: {kinds}");
    }
    // Unknown kinds and bad definitions never get stored.
    let bad = [
        json!([{"type": "slider", "id": "s"}]),
        json!([{"type": "overflow", "id": "o", "options": opts(&["x"])}]),
        json!([{"type": "checkboxes", "id": "o", "options": opts(&["a","b","c","d","e","f","g","h","i","j","k"])}]),
        json!([{"type": "date_picker", "id": "o", "initial": "2030-02-30"}]),
        json!([{"type": "time_picker", "id": "o", "initial": "24:00"}]),
    ];
    for e in bad {
        let r = c
            .send_token(&token, "POST", &path, Some(block(e.clone())))
            .await?;
        ensure!(r.status == 400, "{e} answered {}", r.status);
    }
    // A person may not post controls.
    let r = c
        .post_body(0, conv, block(json!([{"type": "date_picker", "id": "d"}])))
        .await?;
    ensure!(
        r.status == 403,
        "a person posting controls answered {}",
        r.status
    );
    // Submissions are checked against the element.
    let click = |id: &str, body: Value| {
        let p = c.w(&format!("/conversations/{conv}/messages/{ts}/actions/{id}"));
        async move { c.post(1, &p, body).await }
    };
    let refused = [
        ("ms", json!({"values": ["zzz"]})),
        ("ms", json!({"values": ["a", "b", "c"]})),
        ("ms", json!({"value": "a"})),
        ("rb", json!({"value": "zzz"})),
        ("ov", json!({"value": "zzz"})),
        ("cb", json!({"values": ["zzz"]})),
        ("dp", json!({"value": "2030-02-30"})),
        ("tp", json!({"value": "25:00"})),
        ("pp", json!({"value": "u_nobody"})),
    ];
    for (id, body) in refused {
        let r = click(id, body.clone()).await?;
        ensure!(r.status == 400, "{id} {body} answered {}", r.status);
    }
    let r = click("cp", json!({"value": hidden})).await?;
    ensure!(
        r.status == 400,
        "a conversation the person cannot see answered {}",
        r.status
    );
    Ok(())
}

async fn modal_views(c: &Ctx) -> Res {
    let r = c
        .put(
            0,
            &c.w("/views/vw_missing"),
            json!({"modal": {"title": "t", "fields": [{"name": "a", "label": "A", "type": "short_text"}]}}),
        )
        .await?;
    ensure!(
        r.status == 404,
        "updating an unknown view answered {}",
        r.status
    );
    let r = c
        .post(
            0,
            &c.w("/views/vw_missing/push"),
            json!({"modal": {"title": "t", "fields": [{"name": "a", "label": "A", "type": "short_text"}]}}),
        )
        .await?;
    ensure!(
        r.status == 404,
        "pushing on an unknown view answered {}",
        r.status
    );
    Ok(())
}

async fn wf_create(c: &Ctx, trigger: Value, steps: Value) -> Result<crate::ctx::R, crate::Fail> {
    c.post(
        0,
        &c.w("/workflows"),
        json!({"schema_version": 1, "name": c.uniq("wf"), "trigger": trigger, "steps": steps}),
    )
    .await
}

async fn wf_finished(c: &Ctx, wf: &str, run: &str) -> Result<Value, crate::Fail> {
    for _ in 0..100 {
        let r = c
            .get(0, &c.w(&format!("/workflows/{wf}/runs/{run}")))
            .await?
            .ok(200)?;
        if matches!(
            r["status"].as_str(),
            Some("completed" | "failed" | "stopped")
        ) {
            return Ok(r);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    Err(crate::Fail::Fail("the run did not finish in 10 s".into()))
}

async fn wf_run(c: &Ctx, wf: &str, conv: &str, vars: Value) -> Result<Value, crate::Fail> {
    c.post(0, &c.w(&format!("/workflows/{wf}/publish")), json!({}))
        .await?
        .ok(200)?;
    let r = c
        .post(
            0,
            &c.w(&format!("/workflows/{wf}/run")),
            json!({"conversation": conv, "variables": vars}),
        )
        .await?
        .ok(202)?;
    wf_finished(c, wf, r["run"].as_str().unwrap_or("")).await
}

async fn workflow_branches(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin, so may not create workflows");
    }
    let conv = c.channel(0, "channel", &[]).await?;
    let say = |t: &str| json!({"type": "send_message", "to": {"conversation": conv}, "text": t});
    let steps = json!([{
        "type": "if", "variable": "input.x", "equals": "1",
        "then": [say("then-arm")], "else": [say("else-arm")]
    }]);
    let wf = wf_create(c, json!({"kind": "manual"}), steps)
        .await?
        .ok(201)?;
    let id = wf["id"].as_str().unwrap_or("").to_owned();
    let res = async {
        let r = wf_run(c, &id, &conv, json!({"x": "1"})).await?;
        ensure!(r["status"] == "completed", "run {r}");
        let h = c.history(0, &conv, "").await?.to_string();
        ensure!(
            h.contains("then-arm") && !h.contains("else-arm"),
            "arms: {h}"
        );
        let r = wf_run(c, &id, &conv, json!({"x": "2"})).await?;
        ensure!(r["status"] == "completed", "run {r}");
        ensure!(
            c.history(0, &conv, "")
                .await?
                .to_string()
                .contains("else-arm"),
            "the else arm did not run"
        );
        // Bad arms and deep nesting are refused.
        let no_then = json!([{"type": "if", "variable": "v", "equals": "a"}]);
        let r = wf_create(c, json!({"kind": "manual"}), no_then).await?;
        ensure!(r.status == 400, "if without then answered {}", r.status);
        let mut deep = say("x");
        for _ in 0..4 {
            deep = json!({"type": "if", "variable": "v", "equals": "a", "then": [deep]});
        }
        let r = wf_create(c, json!({"kind": "manual"}), json!([deep])).await?;
        ensure!(r.status == 400, "four nested ifs answered {}", r.status);
        Ok(())
    }
    .await;
    let _ = c.delete(0, &c.w(&format!("/workflows/{id}"))).await;
    res
}

async fn workflow_actions(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin, so may not create workflows");
    }
    let conv = c.channel(0, "channel", &[]).await?;
    let mut made: Vec<String> = vec![];
    let res = workflow_actions_inner(c, &conv, &mut made).await;
    for id in made {
        let _ = c.delete(0, &c.w(&format!("/workflows/{id}"))).await;
    }
    res
}

async fn workflow_actions_inner(c: &Ctx, conv: &str, made: &mut Vec<String>) -> Res {
    let ok: [(Value, Value); 6] = [
        (
            json!({"kind": "manual"}),
            json!([{"type": "reply_in_thread", "text": "t"}]),
        ),
        (
            json!({"kind": "manual"}),
            json!([{"type": "set_topic", "topic": "t"}]),
        ),
        (
            json!({"kind": "manual"}),
            json!([{"type": "add_reaction", "emoji": ":eyes:"}]),
        ),
        (
            json!({"kind": "manual"}),
            json!([{"type": "update_list_row", "list": "l", "row": "r", "values": {}}]),
        ),
        (json!({"kind": "channel_created"}), json!([])),
        (
            json!({"kind": "manual"}),
            json!([{"type": "create_channel", "name": "x", "private": true}]),
        ),
    ];
    for (t, s) in ok {
        let r = wf_create(c, t.clone(), s.clone()).await?;
        ensure!(r.status == 201, "{t} {s} answered {}", r.status);
        made.push(r.json()["id"].as_str().unwrap_or("").to_owned());
    }
    let bad = [
        json!([{"type": "create_channel"}]),
        json!([{"type": "add_reaction"}]),
        json!([{"type": "set_topic", "topic": "t".repeat(251)}]),
    ];
    for s in bad {
        let r = wf_create(c, json!({"kind": "manual"}), s.clone()).await?;
        ensure!(r.status == 400, "{s} answered {}", r.status);
    }
    // A run creates a channel and sets its topic.
    let name = c.uniq("wfch");
    let steps = json!([
        {"type": "create_channel", "name": name},
        {"type": "set_topic", "conversation": "{{channel.id}}", "topic": "made by a run"}
    ]);
    let wf = wf_create(c, json!({"kind": "manual"}), steps)
        .await?
        .ok(201)?;
    let id = wf["id"].as_str().unwrap_or("").to_owned();
    made.push(id.clone());
    let r = wf_run(c, &id, conv, json!({})).await?;
    ensure!(r["status"] == "completed", "run {r}");
    let b = c.get(0, &c.w("/bootstrap")).await?.ok(200)?;
    let ch = b["conversations"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"] == name.as_str()).cloned());
    ensure!(
        ch.as_ref().is_some_and(|x| x["topic"] == "made by a run"),
        "the channel or its topic is missing: {ch:?}"
    );
    Ok(())
}

async fn workflow_app_steps(c: &Ctx) -> Res {
    if !c.is_admin(0) {
        skip!("user 0 is not an owner or admin, so cannot create a bot");
    }
    let bot = c
        .post(
            0,
            &c.w("/bots"),
            json!({"handle": c.uniq("stepbot"), "display_name": "steps"}),
        )
        .await?
        .ok(201)?;
    let bot_id = bot["id"].as_str().unwrap_or("").to_owned();
    let res = workflow_app_steps_inner(c, &bot_id).await;
    let _ = c.delete(0, &c.w(&format!("/bots/{bot_id}"))).await;
    res
}

async fn workflow_app_steps_inner(c: &Ctx, bot: &str) -> Res {
    let t = c
        .post(
            0,
            &c.w(&format!("/bots/{bot}/tokens")),
            json!({"name": "conf", "scopes": ([&super::BOT_SCOPES[..], &["commands"][..]].concat())}),
        )
        .await?
        .ok(201)?;
    let token = t["token"].as_str().unwrap_or("").to_owned();
    let path = c.w("/workflow-steps");
    let step = json!({"name": "open_ticket",
        "inputs": [{"name": "title", "type": "text", "required": true}],
        "outputs": [{"name": "url", "type": "text"}, {"name": "n", "type": "number"}]});
    let r = c
        .send_token(&token, "POST", &path, Some(step.clone()))
        .await?;
    ensure!(r.status == 201, "registering answered {}", r.status);
    let r = c.send_token(&token, "POST", &path, Some(step)).await?;
    ensure!(r.status == 200, "registering again answered {}", r.status);
    let list = c.get(0, &path).await?.ok(200)?;
    ensure!(
        list["items"].as_array().is_some_and(|a| a
            .iter()
            .any(|s| s["bot"] == bot && s["name"] == "open_ticket")),
        "the step is not listed: {list}"
    );
    let wide: Vec<Value> = (0..21)
        .map(|i| json!({"name": format!("f{i}"), "type": "text"}))
        .collect();
    for bad in [
        json!({"name": "wide", "inputs": wide}),
        json!({"name": "odd", "inputs": [{"name": "a", "type": "date"}]}),
    ] {
        let r = c
            .send_token(&token, "POST", &path, Some(bad.clone()))
            .await?;
        ensure!(r.status == 400, "{bad} answered {}", r.status);
    }
    let r = c
        .send_token(
            &token,
            "POST",
            &c.w("/workflow-runs/wr_nope/steps/0/complete"),
            Some(json!({"outputs": {}})),
        )
        .await?;
    ensure!(r.status == 404, "an unknown run answered {}", r.status);
    if c.is_admin(0) {
        let unknown = json!([{"type": "app", "bot": bot, "step": "nope", "inputs": {}}]);
        let r = c
            .post(
                0,
                &c.w("/workflows"),
                json!({"schema_version": 1, "name": c.uniq("wf"),
                       "trigger": {"kind": "manual"}, "steps": unknown}),
            )
            .await?;
        ensure!(r.status == 400, "an unknown app step answered {}", r.status);
    }
    let r = c
        .send_token(
            &token,
            "DELETE",
            &c.w(&format!("/workflow-steps/{bot}/open_ticket")),
            None,
        )
        .await?;
    ensure!(r.status == 204, "deleting answered {}", r.status);
    Ok(())
}

async fn list_row_trigger(c: &Ctx) -> Res {
    let l = c
        .post(
            0,
            &c.w("/lists"),
            json!({"title": c.uniq("watched"), "columns": [{"name": "T", "type": "text"}]}),
        )
        .await?
        .ok(201)?;
    let id = l["id"].as_str().unwrap_or("").to_owned();
    let res = list_row_trigger_inner(c, &id).await;
    let _ = c.delete(0, &c.w(&format!("/lists/{id}"))).await;
    res
}

async fn list_row_trigger_inner(c: &Ctx, list: &str) -> Res {
    let make = |trigger: Value| {
        let name = c.uniq("wf");
        async move {
            c.post(
                0,
                &c.w("/workflows"),
                json!({"schema_version": 1, "name": name, "trigger": trigger, "steps": []}),
            )
            .await
        }
    };
    let r = make(json!({"kind": "list_row_changed"})).await?;
    ensure!(r.status == 400, "no list answered {}", r.status);
    let r = make(json!({"kind": "list_row_changed", "list": "lst_nope"})).await?;
    ensure!(r.status == 404, "an unknown list answered {}", r.status);
    let r = make(json!({"kind": "list_row_changed", "list": list})).await?;
    if r.status == 403 {
        skip!("user 0 may not create workflows");
    }
    let w = r.ok(201)?;
    let wid = w["id"].as_str().unwrap_or("").to_owned();
    let _ = c.delete(0, &c.w(&format!("/workflows/{wid}"))).await;
    ensure!(
        w["trigger"]["list"] == list,
        "the trigger did not come back: {w}"
    );
    Ok(())
}

async fn view_action_routes(c: &Ctx) -> Res {
    for (rest, body) in [
        ("actions/go", json!({"hash": "h"})),
        (
            "options",
            json!({"action": "go", "query": "ab", "hash": "h"}),
        ),
    ] {
        let path = c.w(&format!("/forms/mdl_nope/{rest}"));
        let r = c.post(0, &path, body.clone()).await?;
        ensure!(r.status == 404, "{rest} answered {}", r.status);
        let r = c.send(None, "POST", &path, Some(body)).await?;
        ensure!(
            r.status == 401,
            "{rest} without a token answered {}",
            r.status
        );
    }
    Ok(())
}
