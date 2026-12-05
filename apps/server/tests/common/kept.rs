//! Helpers of the kept-lists, scheduler and retention tests.
#![allow(dead_code, clippy::missing_panics_doc)]

use parla_protocol::DurableEvent;
use serde_json::{Value, json};

use super::http::{Client, Resp};

impl Client {
    pub async fn put_empty(&self, path: &str) -> Resp {
        self.send(reqwest::Method::PUT, path, None).await
    }

    pub async fn pin(&self, c: &str, ts: u64) -> Resp {
        self.put_empty(&self.wpath(&format!("/conversations/{c}/pins/{ts}")))
            .await
    }

    pub async fn unpin(&self, c: &str, ts: u64) -> Resp {
        self.delete(&self.wpath(&format!("/conversations/{c}/pins/{ts}")))
            .await
    }

    pub async fn pins(&self, c: &str, query: &str) -> Resp {
        self.get(&self.wpath(&format!("/conversations/{c}/pins?{query}")))
            .await
    }

    pub async fn bookmark_new(&self, c: &str, body: &Value) -> Resp {
        self.post_json(&self.wpath(&format!("/conversations/{c}/bookmarks")), body)
            .await
    }

    pub async fn bookmarks(&self, c: &str) -> Resp {
        self.get(&self.wpath(&format!("/conversations/{c}/bookmarks")))
            .await
    }

    pub async fn bookmark_titles(&self, c: &str) -> Vec<String> {
        let v = self.bookmarks(c).await.expect(200).json();
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["title"].as_str().unwrap().to_owned())
            .collect()
    }

    pub async fn save(&self, c: &str, ts: u64, body: &Value) -> Resp {
        self.put_json(&self.wpath(&format!("/saved/{c}/{ts}")), body)
            .await
    }

    pub async fn unsave(&self, c: &str, ts: u64) -> Resp {
        self.delete(&self.wpath(&format!("/saved/{c}/{ts}"))).await
    }

    pub async fn saved(&self, query: &str) -> Resp {
        self.get(&self.wpath(&format!("/saved?{query}"))).await
    }

    pub async fn emoji_new(&self, body: &Value) -> Resp {
        self.post_json(&self.wpath("/emoji"), body).await
    }

    pub async fn emoji_list(&self, query: &str) -> Resp {
        self.get(&self.wpath(&format!("/emoji?{query}"))).await
    }

    pub async fn emoji_delete(&self, name: &str) -> Resp {
        self.delete(&self.wpath(&format!("/emoji/{name}"))).await
    }

    pub async fn sched_new(&self, conv: &str, text: &str, post_at: u64) -> Resp {
        self.post_json(
            &self.wpath("/scheduled"),
            &json!({"conversation": conv, "text": text, "post_at": post_at}),
        )
        .await
    }

    pub async fn sched_list(&self) -> Vec<Value> {
        self.get(&self.wpath("/scheduled")).await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .clone()
    }

    pub async fn remind_new(&self, body: &Value) -> Resp {
        self.post_json(&self.wpath("/reminders"), body).await
    }

    pub async fn remind_list(&self) -> Vec<Value> {
        self.get(&self.wpath("/reminders")).await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .clone()
    }
}

/// The wire form of an event.
pub fn ev_json(e: &DurableEvent) -> Value {
    serde_json::to_value(&e.event).unwrap()
}

/// How many events of type `ty` are in `evs`.
pub fn count(evs: &[DurableEvent], ty: &str) -> usize {
    evs.iter().filter(|e| ev_json(e)["type"] == ty).count()
}

/// Message texts of a conversation's history, newest first.
pub async fn texts(c: &Client, conv: &str) -> Vec<String> {
    c.history(conv, "")
        .await
        .messages
        .into_iter()
        .map(|m| m.text)
        .collect()
}

/// Waits (at most 5 s) until the newest message of `conv` reads `text`, and
/// returns whether it did. Delivery runs on a background task.
pub async fn wait_newest(c: &Client, conv: &str, text: &str) -> bool {
    for _ in 0..170 {
        if texts(c, conv).await.first().map(String::as_str) == Some(text) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    false
}
