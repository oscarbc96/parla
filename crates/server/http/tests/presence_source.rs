//! A custom `PresenceSource` plugged through the builder is the one the
//! server asks for presence and tells about socket transitions.

use test_support as common;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use common::convs_people::{frames, presence};
use common::http::TestServer;
use parla_server_ext::{PresenceSink, PresenceSource};
use serde_json::json;

#[derive(Default)]
struct Spy {
    sink: OnceLock<Arc<dyn PresenceSink>>,
    transitions: Mutex<Vec<(String, bool)>>,
    asked: Mutex<Vec<String>>,
    active: Mutex<Vec<String>>,
}

impl PresenceSource for Spy {
    fn attach(&self, sink: Arc<dyn PresenceSink>) {
        let _ = self.sink.set(sink);
    }
    fn local_transition(&self, _org: &str, user: &str, connected: bool, _away: bool) {
        self.transitions
            .lock()
            .unwrap()
            .push((user.to_owned(), connected));
    }
    fn away_changed(&self, _: &str, _: &str, _: bool) {}
    fn user_removed(&self, _: &str, _: &str) {}
    fn is_active(&self, _org: &str, user: &str) -> bool {
        self.asked.lock().unwrap().push(user.to_owned());
        self.active.lock().unwrap().iter().any(|u| u == user)
    }
}

#[tokio::test]
async fn a_custom_source_is_consulted_and_told_about_transitions() {
    let spy = Arc::new(Spy::default());
    let s = spy.clone();
    let srv = TestServer::start_built(|_| {}, move |b| b.presence_source(s)).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    spy.active.lock().unwrap().push(b.user_id.clone());
    let mut wa = a.live().await;
    let wb = b.live().await;
    let wb2 = b.live().await;
    wa.send_text(&json!({"type": "presence_subscribe", "users": [b.user_id]}).to_string())
        .await;
    let got = presence(&frames(&mut wa, Duration::from_millis(500)).await);
    // The snapshot comes from the source, not from the local map.
    assert_eq!(got, [(b.user_id.clone(), true)]);
    assert!(spy.asked.lock().unwrap().contains(&b.user_id));
    // Only none-to-some and some-to-none are reported: bob's two sockets
    // make one transition each way.
    drop(wb);
    drop(wb2);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let t = spy.transitions.lock().unwrap().clone();
    let bob: Vec<bool> = t
        .iter()
        .filter(|(u, _)| *u == b.user_id)
        .map(|(_, c)| *c)
        .collect();
    assert_eq!(bob, [true, false]);
    // The source tells the server through its sink.
    let org = srv.state.resolver.resolve(None, "/").unwrap().org_id;
    spy.sink.get().unwrap().changed(&org, &b.user_id, false);
    let got = presence(&frames(&mut wa, Duration::from_millis(500)).await);
    assert_eq!(got, [(b.user_id.clone(), false)]);
}
