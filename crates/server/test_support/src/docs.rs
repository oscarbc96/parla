//! Documents and lists made for a test.

use super::blocks::para;
use super::http::*;
use serde_json::{Value, json};

/// A list of alice with columns task (c1), owner (c2, person), due (c3, a due
/// date) and done (c4, marks a row done), shared for editing with `with`.
pub async fn make_list(a: &Client, with: &[&Client]) -> String {
    let l = a
        .wpost(
            "/lists",
            &json!({ "title": "Sprint", "columns": [
                { "name": "Task", "type": "text" },
                { "name": "Owner", "type": "person" },
                { "name": "Due", "type": "date", "due": true },
                { "name": "Done", "type": "checkbox", "done": true },
            ] }),
        )
        .await;
    l.expect(201);
    let id = l.json()["id"].as_str().unwrap().to_owned();
    for c in with {
        a.wpost(
            &format!("/lists/{id}/shares"),
            &json!({ "user": c.user_id, "permission": "edit" }),
        )
        .await
        .expect(201);
    }
    id
}

pub async fn add_row(a: &Client, list: &str, cells: Value) -> String {
    let r = a
        .wpost(&format!("/lists/{list}/rows"), &json!({ "cells": cells }))
        .await;
    r.expect(201);
    r.json()["id"].as_str().unwrap().to_owned()
}

pub async fn patch_row(a: &Client, list: &str, row: &str, cells: Value) -> Value {
    let cur = a
        .wget(&format!("/lists/{list}/rows"))
        .await
        .expect(200)
        .json();
    let rev = cur["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == row)
        .unwrap()["revision"]
        .clone();
    let r = a
        .wpatch(
            &format!("/lists/{list}/rows/{row}"),
            &json!({ "revision": rev, "cells": cells }),
        )
        .await;
    r.expect(200);
    r.json()
}

pub async fn new_list(c: &Client, title: &str, columns: Value) -> Value {
    c.wpost("/lists", &json!({ "title": title, "columns": columns }))
        .await
        .expect(201)
        .json()
}

/// A document of `owner` shared with each of `with`; returns its id and the
/// share ids in order.
pub async fn doc_shared_with(owner: &Client, with: &[&Client]) -> (String, Vec<String>) {
    let doc = owner
        .wpost(
            "/documents",
            &json!({ "title": "Quarterly plan", "content": { "blocks": [para("body")] } }),
        )
        .await
        .expect(201)
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut shares = vec![];
    for w in with {
        let r = owner
            .wpost(
                &format!("/documents/{doc}/shares"),
                &json!({ "user": w.user_id, "permission": "edit" }),
            )
            .await
            .expect(201)
            .json();
        shares.push(r["id"].as_str().unwrap().to_owned());
    }
    (doc, shares)
}

pub async fn new_doc(c: &Client, title: &str) -> Value {
    c.wpost(
        "/documents",
        &json!({ "title": title, "content": { "blocks": [para("hello")] } }),
    )
    .await
    .expect(201)
    .json()
}
