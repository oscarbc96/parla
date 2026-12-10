//! More client calls the tests share: activity, notification settings, push,
//! invite requests and email codes.
#![allow(dead_code, clippy::missing_panics_doc)]

use serde_json::{Value, json};

use super::http::{Client, Resp};

impl Client {
    pub async fn activity(&self, query: &str) -> Value {
        self.wget(&format!("/activity?{query}"))
            .await
            .expect(200)
            .json()
    }

    pub async fn activity_types(&self) -> Vec<String> {
        self.activity("").await["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["type"].as_str().unwrap().to_owned())
            .collect()
    }

    pub async fn save_due(&self, conv: &str, ts: u64, due: u64) -> Resp {
        self.save(conv, ts, &json!({ "due": due })).await
    }
}

impl Resp {
    /// Asserts a 2xx status.
    pub fn expect_success(&self) -> &Self {
        assert!(
            (200..300).contains(&self.status),
            "status {} body: {}",
            self.status,
            String::from_utf8_lossy(&self.body)
        );
        self
    }
}
