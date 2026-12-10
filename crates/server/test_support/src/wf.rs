//! Workflows made, published and run for a test.

use super::http::*;
use super::waits::sleep_ms;
use serde_json::{Value, json};

pub async fn make(c: &Client, name: &str, trigger: Value, steps: Value) -> Resp {
    c.wpost(
        "/workflows",
        &json!({ "schema_version": 1, "name": name, "trigger": trigger, "steps": steps }),
    )
    .await
}

pub async fn wf_create(c: &Client, trigger: Value, steps: Value) -> Resp {
    c.wpost(
        "/workflows",
        &json!({ "schema_version": 1, "name": "w", "trigger": trigger, "steps": steps }),
    )
    .await
}

pub async fn wf_make(c: &Client, trigger: Value, steps: Value) -> String {
    let r = wf_create(c, trigger, steps).await;
    r.expect(201);
    r.json()["id"].as_str().unwrap().to_owned()
}

pub async fn wf_publish(c: &Client, id: &str) -> Resp {
    c.wpost(&format!("/workflows/{id}/publish"), &json!({}))
        .await
}

/// `c` runs, `viewer` (the owner) watches the run.
pub async fn run_watched(c: &Client, viewer: &Client, id: &str, conv: &str, vars: Value) -> Value {
    let r = c
        .wpost(
            &format!("/workflows/{id}/run"),
            &json!({ "conversation": conv, "variables": vars }),
        )
        .await;
    r.expect(202);
    let run = r.json()["run"].as_str().unwrap().to_owned();
    for _ in 0..100 {
        let j = viewer
            .wget(&format!("/workflows/{id}/runs/{run}"))
            .await
            .json();
        if matches!(
            j["status"].as_str(),
            Some("completed" | "failed" | "stopped")
        ) {
            return j;
        }
        sleep_ms(50).await;
    }
    panic!("run did not finish");
}

pub fn manual() -> Value {
    json!({ "kind": "manual" })
}
