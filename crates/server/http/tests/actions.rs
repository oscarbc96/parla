//! Action records over the server's seams: observers, extension records, the
//! missed record after a restart and trimming.

use std::sync::{Arc, Mutex};

use axum::Router;
use parla_server_ext::{
    ActionError, ActionLog, ActionRecord, Actor, BoxFuture, EventObserver, JobSource, NewAction,
    ObservedEvent, OrgContext, RouterExt,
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
        "com.example.demo"
    }
    fn router(&self) -> Router {
        Router::new()
    }
    fn attach_actions(&self, log: Arc<dyn ActionLog>) {
        *self.0.lock().unwrap() = Some(log);
    }
}

/// An id in the server's own form.
fn tid(n: u32) -> String {
    format!("th_{n:032x}")
}

fn action(name: &str, target: &str) -> NewAction {
    NewAction::new(name, Actor::System, "thing", target)
}

fn org_of(storage: &Arc<dyn Storage>) -> String {
    storage.get_org().unwrap().id
}

#[test]
fn an_app_id_of_the_old_form_fits_and_nothing_close_to_it() {
    let fits = |id: &str| action("probe", id).validate().is_ok();
    assert!(fits("ic_AbCdEfGh-_012345"));
    for bad in [
        "ics_AbCdEfGh-_012345",
        "ic_AbCdEfGh-_01234",
        "ic_AbCdEfGh-_0123456",
        "ic_AbCdEfGh.0123456",
        "wh_AbCdEfGh-_012345",
    ] {
        assert!(!fits(bad), "{bad}");
    }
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
        let r = log.record(&org, action(bad, &tid(1))).await;
        assert!(matches!(r, Err(ActionError::Invalid(_))), "{bad}: {r:?}");
    }
    let written = log
        .record(&org, action("ext.com.example.demo.done", &tid(1)))
        .await
        .unwrap();
    assert_eq!(written.org, org);
    assert_eq!(
        *watcher.seen.lock().unwrap(),
        std::slice::from_ref(&written)
    );
    // After the records of the people the demo organisation starts with.
    let page = watcher.log().read(&org, None, 1000).await.unwrap();
    assert_eq!(page.records.last(), Some(&written));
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
    let mut a = action("ext.demo.done", &tid(1));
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
        .record(&org, action("ext.demo.done", &tid(3)))
        .await
        .unwrap();
    let cursor = first.log().read(&org, None, 10).await.unwrap().cursor;
    // Committed, and the process stops before any observer is told.
    srv.storage()
        .record_action(action("ext.demo.done", &tid(4)))
        .unwrap();
    assert_eq!(first.seen.lock().unwrap().len(), 1);
    srv.stop().await;
    drop(srv);

    let second = Arc::new(Watcher::default());
    let _srv = TestServer::start_built(tweak, |b| b.event_observer(second.clone())).await;
    let page = second.log().read(&org, Some(&cursor), 10).await.unwrap();
    let targets: Vec<_> = page.records.iter().map(|r| &r.action.target.id).collect();
    assert_eq!(targets, [&tid(4)]);
}

#[tokio::test]
async fn records_older_than_the_retention_period_are_trimmed() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let storage = srv.storage();
    storage
        .record_action(action("ext.demo.done", &tid(1)))
        .unwrap();
    let start = storage.read_actions(None, 1).unwrap().cursor;
    storage
        .record_action(action("ext.demo.done", &tid(2)))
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

struct Named(&'static str, Mutex<Option<Arc<dyn ActionLog>>>);

impl RouterExt for Named {
    fn name(&self) -> &str {
        self.0
    }
    fn router(&self) -> Router {
        Router::new()
    }
    fn attach_actions(&self, log: Arc<dyn ActionLog>) {
        *self.1.lock().unwrap() = Some(log);
    }
}

impl JobSource<dyn Storage> for Named {
    fn name(&self) -> &str {
        self.0
    }
    fn next_due_us(&self, _: u64) -> Option<u64> {
        None
    }
    fn run<'a>(&'a self, _: &'a OrgContext<dyn Storage>, _: u64) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
    fn attach_actions(&self, log: Arc<dyn ActionLog>) {
        *self.1.lock().unwrap() = Some(log);
    }
}

#[tokio::test]
async fn names_with_a_hyphen_can_record() {
    let ext = Arc::new(Named("com.example.link-tools", Mutex::default()));
    let job = Arc::new(Named("tick_tock-2", Mutex::default()));
    let srv = TestServer::start_built(
        |_| {},
        |b| b.router_ext(ext.clone()).job_source(job.clone()),
    )
    .await;
    let org = org_of(&srv.storage());
    for (named, name) in [
        (&ext, "ext.com.example.link-tools.done"),
        (&job, "ext.tick_tock-2.done"),
    ] {
        let log = named.1.lock().unwrap().clone().expect("attached");
        log.record(&org, action(name, &tid(1))).await.expect(name);
    }
}

#[tokio::test]
async fn a_job_source_name_that_cannot_record_is_refused_at_start() {
    for bad in ["Retention Sweep", "a.b", "", "-x"] {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config::new("http://127.0.0.1:1", dir.path());
        let built = server_http::Server::builder(cfg)
            .job_source(Arc::new(Named(bad, Mutex::default())))
            .build();
        let err = built.err().expect(bad);
        assert!(err.contains("job source"), "{err}");
    }
}

/// Why a server with these route extensions and job sources does not start.
fn start_error(exts: &[&'static str], jobs: &[&'static str]) -> Option<String> {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config::new("http://127.0.0.1:1", dir.path());
    let mut b = server_http::Server::builder(cfg);
    for n in exts {
        b = b.router_ext(Arc::new(Named(n, Mutex::default())));
    }
    for n in jobs {
        b = b.job_source(Arc::new(Named(n, Mutex::default())));
    }
    b.build().err()
}

#[test]
fn names_whose_record_names_overlap_are_refused_at_start() {
    for (exts, jobs, a, b) in [
        (
            vec!["com.example", "com.example.audit"],
            vec![],
            "com.example",
            "com.example.audit",
        ),
        (
            vec!["com.example.audit", "com.example"],
            vec![],
            "com.example",
            "com.example.audit",
        ),
        (
            vec!["com.example.audit"],
            vec!["com"],
            "com",
            "com.example.audit",
        ),
    ] {
        let e = start_error(&exts, &jobs).expect("refused");
        assert!(
            e.contains(&format!("`{a}`")) && e.contains(&format!("`{b}`")),
            "{e}"
        );
    }
    assert_eq!(start_error(&["com.example", "com.example2"], &[]), None);
}

#[tokio::test]
async fn the_log_holds_what_follows_a_name_to_the_strict_rule() {
    let demo = Arc::new(Named("demo", Mutex::default()));
    let tick = Arc::new(Named("tick", Mutex::default()));
    let ext = Arc::new(Named("com.example.audit", Mutex::default()));
    let srv = TestServer::start_built(
        |_| {},
        |b| {
            b.job_source(demo.clone())
                .job_source(tick.clone())
                .router_ext(ext.clone())
        },
    )
    .await;
    let org = org_of(&srv.storage());
    let mut accepted = vec![];
    for (who, name) in [
        (&demo, "ext.demo.10.0.0.1"),
        (&tick, "ext.tick.192.168.1.20"),
        (&demo, "ext.demo.2026-12-27.done"),
        (&demo, "ext.demo.00000000-0000-4000-8000-000000000000.done"),
        (&demo, "ext.demo.done-x"),
        (&ext, "ext.com.example.audit.10.0.0.1"),
    ] {
        let log = who.1.lock().unwrap().clone().expect("attached");
        let r = log.record(&org, action(name, &tid(1))).await;
        if !matches!(r, Err(ActionError::Invalid(_))) {
            accepted.push(name);
        }
    }
    assert!(accepted.is_empty(), "{accepted:?}");
}

#[tokio::test]
async fn a_name_of_96_characters_can_record() {
    let name: &'static str = format!("com.{}.{}", "a".repeat(63), "b".repeat(28)).leak();
    assert_eq!(start_error(&[name], &[]), None);
    let ext = Arc::new(Named(name, Mutex::default()));
    let srv = TestServer::start_built(|_| {}, |b| b.router_ext(ext.clone())).await;
    let org = org_of(&srv.storage());
    let log = ext.1.lock().unwrap().clone().expect("attached");
    log.record(&org, action(&format!("ext.{name}.done"), &tid(1)))
        .await
        .unwrap();
    // 128 bytes is the longest action name, as before.
    let long = format!("ext.{name}.{}", "x".repeat(28));
    assert_eq!(long.len(), 129);
    let r = log.record(&org, action(&long, &tid(2))).await;
    assert!(matches!(r, Err(ActionError::Invalid(_))), "{r:?}");
}
