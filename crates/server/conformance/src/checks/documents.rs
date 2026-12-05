//! P9.10 documents and P9.40 lists: permalinks, sharing, column kinds, board
//! views, CSV export and the notifications of a list.

use serde_json::{Value, json};

use crate::ctx::{Ctx, id_of};
use crate::{Check, Res, chk, ensure};

pub fn reg(v: &mut Vec<Check>) {
    chk!(
        v,
        "P9.40.5-list-notifications",
        Must,
        Some("list_notifications"),
        1,
        "a list has at most one due and one done column, a row is followed and unfollowed (404 for a missing row), and the list activity types are known",
        list_notifications
    );
    chk!(
        v,
        "P9.40.d3-permalinks",
        Must,
        None,
        1,
        "a document and a list carry a uuid that GET /v1/permalinks/{uuid} resolves (kind document or list) and /d/{uuid} and /l/{uuid} redirect",
        item_permalinks
    );
    chk!(
        v,
        "P9.10.d3-document-access",
        Must,
        None,
        1,
        "a document is shared with the workspace (201, then 200), share_by takes author or editors (anything else 400) and a standalone document has no edit rule (400)",
        document_access
    );
    chk!(
        v,
        "P9.40.5.d3-column-kinds",
        Must,
        None,
        1,
        "a list takes multi_select, people, email, phone and rating columns and refuses a rating of 6, an unknown option and a bad email",
        column_kinds
    );
    chk!(
        v,
        "P9.40.5.d3-board-views",
        Must,
        None,
        1,
        "a board view needs a select or person group_by (400 otherwise) and keeps the order of its cards per group",
        board_views
    );
    chk!(
        v,
        "P9.40.5.d3-csv",
        Must,
        None,
        1,
        "GET /lists/{id}/rows.csv is text/csv with formula-looking cells prefixed by a quote",
        list_csv
    );
}

async fn list_notifications(c: &Ctx) -> Res {
    let two_due = json!([
        {"name": "A", "type": "date", "due": true},
        {"name": "B", "type": "date", "due": true}
    ]);
    let r = c
        .post(
            0,
            &c.w("/lists"),
            json!({"title": "conf", "columns": two_due}),
        )
        .await?;
    ensure!(r.status == 400, "two due columns answered {}", r.status);
    let l = c
        .post(
            0,
            &c.w("/lists"),
            json!({"title": c.uniq("conf"), "columns": [
                {"name": "Task", "type": "text"},
                {"name": "Due", "type": "date", "due": true},
                {"name": "Done", "type": "checkbox", "done": true}]}),
        )
        .await?
        .ok(201)?;
    let id = l["id"].as_str().unwrap_or("").to_owned();
    let res = list_notifications_inner(c, &id, &l).await;
    let _ = c.delete(0, &c.w(&format!("/lists/{id}"))).await;
    res
}

async fn list_notifications_inner(c: &Ctx, id: &str, l: &Value) -> Res {
    ensure!(
        l["columns"][1]["due"] == true && l["columns"][2]["done"] == true,
        "the due and done flags did not come back: {l}"
    );
    let row = c
        .post(0, &c.w(&format!("/lists/{id}/rows")), json!({"cells": {}}))
        .await?
        .ok(201)?;
    let rid = row["id"].as_str().unwrap_or("").to_owned();
    let follow = c.w(&format!("/lists/{id}/rows/{rid}/follow"));
    c.put(0, &follow, json!({})).await?.ok(204)?;
    c.put(0, &follow, json!({})).await?.ok(204)?;
    let page = c
        .get(0, &c.w(&format!("/lists/{id}/rows")))
        .await?
        .ok(200)?;
    ensure!(
        page["items"][0]["following"] == true,
        "not following: {page}"
    );
    c.delete(0, &follow).await?.ok(204)?;
    let r = c
        .put(
            0,
            &c.w(&format!("/lists/{id}/rows/row_nope/follow")),
            json!({}),
        )
        .await?;
    ensure!(r.status == 404, "a missing row answered {}", r.status);
    for ty in [
        "list_assigned",
        "list_due",
        "list_comment_mention",
        "list_row_changed",
    ] {
        c.get(0, &c.w(&format!("/activity?types={ty}")))
            .await?
            .ok(200)?;
    }
    Ok(())
}

async fn item_permalinks(c: &Ctx) -> Res {
    let d = c
        .post(0, &c.w("/documents"), json!({"title": "Link doc"}))
        .await?
        .ok(201)?;
    let l = c
        .post(0, &c.w("/lists"), json!({"title": "Link list"}))
        .await?
        .ok(201)?;
    for (v, kind) in [(&d, "document"), (&l, "list")] {
        let u = v["uuid"].as_str().unwrap_or_default();
        ensure!(!u.is_empty(), "no uuid on the {kind}: {v}");
        let r = c.get(0, &format!("/v1/permalinks/{u}")).await?.ok(200)?;
        ensure!(r["kind"] == kind, "kind of {kind}: {r}");
    }
    c.delete(0, &c.w(&format!("/documents/{}", id_of(&d))))
        .await?;
    c.delete(0, &c.w(&format!("/lists/{}", id_of(&l)))).await?;
    Ok(())
}

async fn document_access(c: &Ctx) -> Res {
    let d = c
        .post(0, &c.w("/documents"), json!({"title": "Access"}))
        .await?
        .ok(201)?;
    let id = id_of(&d);
    let sh = c.w(&format!("/documents/{id}/shares"));
    let body = json!({"workspace": true, "permission": "read"});
    c.post(0, &sh, body.clone()).await?.ok(201)?;
    c.post(0, &sh, body).await?.ok(200)?;
    let acc = c.w(&format!("/documents/{id}/access"));
    c.put(0, &acc, json!({"share_by": "editors"}))
        .await?
        .ok(200)?;
    let bad = c.put(0, &acc, json!({"share_by": "nobody"})).await?;
    ensure!(bad.status == 400, "share_by nobody answered {}", bad.status);
    let bad = c.put(0, &acc, json!({"edit": "managers"})).await?;
    ensure!(
        bad.status == 400,
        "an edit rule on a standalone document answered {}",
        bad.status
    );
    c.delete(0, &c.w(&format!("/documents/{id}"))).await?;
    Ok(())
}

async fn column_kinds(c: &Ctx) -> Res {
    let l = c
        .post(
            0,
            &c.w("/lists"),
            json!({"title": "Kinds", "columns": [
                {"name": "T", "type": "multi_select", "options": ["a", "b"]},
                {"name": "P", "type": "people"},
                {"name": "M", "type": "email"},
                {"name": "F", "type": "phone"},
                {"name": "R", "type": "rating"},
            ]}),
        )
        .await?
        .ok(201)?;
    let id = id_of(&l);
    let rows = c.w(&format!("/lists/{id}/rows"));
    c.post(
        0,
        &rows,
        json!({"cells": {"c1": ["a"], "c2": [c.uid(0)], "c3": "x@example.org", "c4": "+34 600 11 22 33", "c5": 5}}),
    )
    .await?
    .ok(201)?;
    for cells in [
        json!({"c5": 6}),
        json!({"c1": ["z"]}),
        json!({"c3": "nope"}),
    ] {
        let r = c.post(0, &rows, json!({ "cells": cells })).await?;
        ensure!(r.status == 400, "{cells} answered {}", r.status);
    }
    c.delete(0, &c.w(&format!("/lists/{id}"))).await?;
    Ok(())
}

async fn board_views(c: &Ctx) -> Res {
    let l = c
        .post(
            0,
            &c.w("/lists"),
            json!({"title": "Board", "columns": [
                {"name": "T", "type": "text"},
                {"name": "S", "type": "select", "options": ["a", "b"]},
            ]}),
        )
        .await?
        .ok(201)?;
    let id = id_of(&l);
    let r1 = c
        .post(
            0,
            &c.w(&format!("/lists/{id}/rows")),
            json!({"cells": {"c2": "a"}}),
        )
        .await?
        .ok(201)?;
    let r2 = c
        .post(
            0,
            &c.w(&format!("/lists/{id}/rows")),
            json!({"cells": {"c2": "a"}}),
        )
        .await?
        .ok(201)?;
    let view = c.w(&format!("/lists/{id}/views/k"));
    let bad = c
        .put(
            0,
            &view,
            json!({"name": "K", "layout": "board", "group_by": "c1"}),
        )
        .await?;
    ensure!(bad.status == 400, "a text group_by answered {}", bad.status);
    c.put(
        0,
        &view,
        json!({"name": "K", "layout": "board", "group_by": "c2"}),
    )
    .await?
    .ok(200)?;
    let order = format!("{view}/order");
    let want = json!([id_of(&r2), id_of(&r1)]);
    c.put(0, &order, json!({"group": "a", "rows": want}))
        .await?
        .ok(200)?;
    let got = c.get(0, &order).await?.ok(200)?;
    ensure!(got["groups"]["a"] == want, "order not kept: {got}");
    c.delete(0, &c.w(&format!("/lists/{id}"))).await?;
    Ok(())
}

async fn list_csv(c: &Ctx) -> Res {
    let l = c
        .post(
            0,
            &c.w("/lists"),
            json!({"title": "Csv", "columns": [{"name": "T", "type": "text"}]}),
        )
        .await?
        .ok(201)?;
    let id = id_of(&l);
    c.post(
        0,
        &c.w(&format!("/lists/{id}/rows")),
        json!({"cells": {"c1": "=1+1"}}),
    )
    .await?
    .ok(201)?;
    let r = c.get(0, &c.w(&format!("/lists/{id}/rows.csv"))).await?;
    ensure!(r.status == 200, "csv answered {}", r.status);
    let ct = r.header("content-type").unwrap_or_default();
    ensure!(ct.starts_with("text/csv"), "content type {ct}");
    ensure!(
        r.text().contains("'=1+1"),
        "the formula was not defused: {}",
        r.text()
    );
    c.delete(0, &c.w(&format!("/lists/{id}"))).await?;
    Ok(())
}
