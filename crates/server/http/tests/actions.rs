//! Action records over the server's seams: observers, extension records, the
//! missed record after a restart and trimming.

use std::sync::{Arc, Mutex};

use axum::Router;
use parla_server_ext::{
    ActionError, ActionLog, ActionRecord, Actor, EventObserver, NewAction, ObservedEvent, RouterExt,
};
use server_http::Config;
use server_http::store::Storage;
use test_support as common;

use common::convs_people::clock;
use common::http::TestServer;

/// An observer that keeps what it is told and the log it is given.
#[derive(Default)]
pub(crate) struct Watcher {
    pub seen: Mutex<Vec<ActionRecord>>,
    pub log: Mutex<Option<Arc<dyn ActionLog>>>,
}

impl Watcher {
    pub fn log(&self) -> Arc<dyn ActionLog> {
        self.log.lock().unwrap().clone().expect("attached")
    }
}

impl EventObserver for Watcher {
    fn event(&self, _: &ObservedEvent<'_>) {}
    fn action(&self, record: &ActionRecord) {
        self.seen.lock().unwrap().push(record.clone());
    }
    fn attach_actions(&self, log: Arc<dyn ActionLog>) {
        *self.log.lock().unwrap() = Some(log);
    }
}

#[derive(Default)]
struct Demo(Mutex<Option<Arc<dyn ActionLog>>>);

impl RouterExt for Demo {
    fn name(&self) -> &str {
        "demo"
    }
    fn router(&self) -> Router {
        Router::new()
    }
    fn attach_actions(&self, log: Arc<dyn ActionLog>) {
        *self.0.lock().unwrap() = Some(log);
    }
}

fn action(name: &str, target: &str) -> NewAction {
    NewAction::new(name, Actor::System, "thing", target)
}

fn org_of(storage: &Arc<dyn Storage>) -> String {
    storage.get_org().unwrap().id
}

#[tokio::test]
async fn an_extension_record_reaches_the_observer_under_the_extension_name() {
    let watcher = Arc::new(Watcher::default());
    let demo = Arc::new(Demo::default());
    let srv = TestServer::start_built(
        |_| {},
        |b| b.event_observer(watcher.clone()).router_ext(demo.clone()),
    )
    .await;
    let org = org_of(&srv.storage());
    let log = demo.0.lock().unwrap().clone().expect("attached");
    for bad in ["member.removed", "ext.other.done"] {
        let r = log.record(&org, action(bad, "th_1")).await;
        assert!(matches!(r, Err(ActionError::Invalid(_))), "{bad}: {r:?}");
    }
    let written = log
        .record(&org, action("ext.demo.done", "th_1"))
        .await
        .unwrap();
    assert_eq!(written.org, org);
    assert_eq!(
        *watcher.seen.lock().unwrap(),
        std::slice::from_ref(&written)
    );
    let page = watcher.log().read(&org, None, 10).await.unwrap();
    assert_eq!(page.records, [written]);
}

#[tokio::test]
async fn the_source_address_can_be_turned_off() {
    let watcher = Arc::new(Watcher::default());
    let srv = TestServer::start_built(
        |c| c.actions.source_address = false,
        |b| b.event_observer(watcher.clone()),
    )
    .await;
    let org = org_of(&srv.storage());
    let mut a = action("ext.demo.done", "th_1");
    a.source_ip = Some("192.0.2.7".parse().unwrap());
    let written = watcher.log().record(&org, a).await.unwrap();
    assert_eq!(written.action.source_ip, None);
}

#[tokio::test]
async fn a_record_missed_by_a_stop_is_read_from_the_cursor_after_a_restart() {
    if common::pg::sqlite_only("restarts on the same database file") {
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let dir = data.path().to_owned();
    let tweak = move |c: &mut Config| c.data_dir = dir.clone();

    let first = Arc::new(Watcher::default());
    let mut srv = TestServer::start_built(tweak.clone(), |b| b.event_observer(first.clone())).await;
    let org = org_of(&srv.storage());
    first
        .log()
        .record(&org, action("ext.demo.done", "th_seen"))
        .await
        .unwrap();
    let cursor = first.log().read(&org, None, 10).await.unwrap().cursor;
    // Committed, and the process stops before any observer is told.
    srv.storage()
        .record_action(action("ext.demo.done", "th_missed"))
        .unwrap();
    assert_eq!(first.seen.lock().unwrap().len(), 1);
    srv.stop().await;
    drop(srv);

    let second = Arc::new(Watcher::default());
    let _srv = TestServer::start_built(tweak, |b| b.event_observer(second.clone())).await;
    let page = second.log().read(&org, Some(&cursor), 10).await.unwrap();
    let targets: Vec<_> = page.records.iter().map(|r| &r.action.target.id).collect();
    assert_eq!(targets, ["th_missed"]);
}

#[tokio::test]
async fn records_older_than_the_retention_period_are_trimmed() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let storage = srv.storage();
    storage
        .record_action(action("ext.demo.done", "th_1"))
        .unwrap();
    let start = storage.read_actions(None, 1).unwrap().cursor;
    storage
        .record_action(action("ext.demo.done", "th_2"))
        .unwrap();
    srv.advance(&clk, 91 * 24 * 3600);
    for _ in 0..200 {
        if storage.read_actions(None, 10).unwrap().records.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(storage.read_actions(None, 10).unwrap().records.is_empty());
    assert!(storage.read_actions(Some(&start), 10).is_err());
}
