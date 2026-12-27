//! Records of data leaving the server: file downloads and public links,
//! exports, CSV downloads and API-token use. Read records are written outside
//! the request, so every check waits for them.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use parla_server_ext::{ActionRecord, Actor, EventObserver, ObservedEvent, Outcome};
use serde_json::json;
use server_http::store::sql;
use test_support as common;

use common::adm::{pat_client, uid};
use common::auto::full_bot;
use common::convs_people::{SEC, clock};
use common::docs::new_list;
use common::files_search::png;
use common::http::{Client, TestServer};

fn all(srv: &TestServer) -> Vec<ActionRecord> {
    let mut records = srv.storage().read_actions(None, 1000).unwrap().records;
    // The users a test server signs in join, and it makes channels: both are
    // recorded too (`admin_records` and `structural_records` check that).
    let setup = ["member.joined", "conversation.created"];
    records.retain(|r| !setup.contains(&r.action.action.as_str()));
    records
}

fn named(srv: &TestServer, name: &str) -> Vec<ActionRecord> {
    all(srv)
        .into_iter()
        .filter(|r| r.action.action == name)
        .collect()
}

/// The records named `name`, once there are at least `n` of them.
async fn wait_for(srv: &TestServer, name: &str, n: usize) -> Vec<ActionRecord> {
    for _ in 0..400 {
        let got = named(srv, name);
        if got.len() >= n {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("{n} `{name}` records expected: {:?}", all(srv));
}

fn loopback() -> std::net::IpAddr {
    "127.0.0.1".parse().unwrap()
}

#[tokio::test]
async fn a_download_records_actor_file_address_and_outcome() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let f = a.upload("n.txt", "text/plain", b"hello".to_vec()).await;
    a.content_resp(&f.id, "", &[]).await.expect(200);
    let r = wait_for(&srv, "file.downloaded", 1).await.remove(0);
    assert_eq!(r.action.actor, Actor::User(uid(&srv, "alice")));
    assert_eq!(r.action.target.kind, "file");
    assert_eq!(r.action.target.id, f.id);
    assert_eq!(r.action.source_ip, Some(loopback()));
    assert_eq!(r.action.outcome, Outcome::Ok);
    assert_eq!(r.action.workspace.as_deref(), Some(a.ws.as_str()));

    // A member who may not see the file is recorded as refused.
    let b = srv.client("bob").await;
    b.content_resp(&f.id, "", &[]).await.expect(404);
    let r = wait_for(&srv, "file.downloaded", 2).await.remove(1);
    assert_eq!(r.action.actor, Actor::User(uid(&srv, "bob")));
    assert_eq!(r.action.outcome, Outcome::Denied);
}

#[tokio::test]
async fn ranges_give_one_record_and_thumbnails_and_not_modified_give_none() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let img = a.upload("p.png", "image/png", png(100, 100)).await;
    let other = a.upload("o.txt", "text/plain", b"o".to_vec()).await;

    let first = a.content_resp(&img.id, "", &[("range", "bytes=0-3")]).await;
    first.expect(206);
    for range in ["bytes=4-7", "bytes=8-"] {
        a.content_resp(&img.id, "", &[("range", range)])
            .await
            .expect(206);
    }
    let etag = first.headers["etag"].to_str().unwrap().to_owned();
    a.content_resp(&img.id, "?w=64", &[]).await.expect(200);
    a.content_resp(&img.id, "", &[("if-none-match", &etag)])
        .await
        .expect(304);
    // Records are written in the order of the requests.
    a.content_resp(&other.id, "", &[]).await.expect(200);
    let got = wait_for(&srv, "file.downloaded", 2).await;
    let targets: Vec<_> = got.iter().map(|r| r.action.target.id.clone()).collect();
    assert_eq!(targets, [img.id.clone(), other.id.clone()]);

    // After the window a further range is a further download.
    clk.advance(61 * SEC);
    a.content_resp(&img.id, "", &[("range", "bytes=0-3")])
        .await
        .expect(206);
    wait_for(&srv, "file.downloaded", 3).await;
}

#[tokio::test]
async fn a_public_link_records_its_file_and_no_actor() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let f = a.upload("n.txt", "text/plain", b"words".to_vec()).await;
    a.patch_settings(&json!({"public_links": true}))
        .await
        .expect(200);
    let url = a
        .wput(&format!("/files/{}/public-link", f.id), &json!({}))
        .await
        .expect(201)
        .json()["url"]
        .as_str()
        .unwrap()
        .to_owned();
    let got = reqwest::get(&url).await.unwrap();
    assert_eq!(got.status(), 200);
    let r = wait_for(&srv, "file.downloaded", 1).await.remove(0);
    assert_eq!(r.action.actor, Actor::System);
    assert_eq!(r.action.target.id, f.id);
    assert_eq!(
        r.action.ids.get("via").map(String::as_str),
        Some("public_link")
    );
    assert_eq!(r.action.source_ip, Some(loopback()));
    assert_eq!(r.action.workspace.as_deref(), Some(a.ws.as_str()));
}

#[tokio::test]
async fn an_export_records_request_completion_link_and_download() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let id = a
        .post_json("/v1/admin/exports", &json!({ "no_files": true }))
        .await
        .expect(202)
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_for(&srv, "export.completed", 1).await;
    let url = a
        .post_json(&format!("/v1/admin/exports/{id}/link"), &json!({}))
        .await
        .expect(200)
        .json()["url"]
        .as_str()
        .unwrap()
        .to_owned();
    let got = reqwest::get(&url).await.unwrap();
    assert_eq!(got.status(), 200);
    got.bytes().await.unwrap();

    let alice = Actor::User(uid(&srv, "alice"));
    for (name, actor) in [
        ("export.requested", alice.clone()),
        ("export.completed", Actor::System),
        ("export.linked", alice),
        ("export.downloaded", Actor::System),
    ] {
        let r = wait_for(&srv, name, 1).await.remove(0);
        assert_eq!(r.action.target.kind, "export", "{name}");
        assert_eq!(r.action.target.id, id, "{name}");
        assert_eq!(r.action.actor, actor, "{name}");
        assert_eq!(r.action.outcome, Outcome::Ok, "{name}");
    }
}

#[tokio::test]
async fn a_scheduled_export_names_its_schedule() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let made = a
        .wpost(
            "/export-schedules",
            &json!({ "frequency": "daily", "no_files": true }),
        )
        .await;
    made.expect(201);
    let schedule = made.json()["id"].as_str().unwrap().to_owned();
    let storage = srv.storage();
    sql(&*storage).fire_export_schedule(&schedule).unwrap();
    srv.state.jobs.wake_org(&storage.get_org().unwrap().id);
    for name in ["export.requested", "export.completed"] {
        let r = wait_for(&srv, name, 1).await.remove(0);
        assert_eq!(
            r.action.ids.get("schedule"),
            Some(&schedule),
            "{name}: {r:?}"
        );
        assert_eq!(r.action.workspace.as_deref(), Some(a.ws.as_str()));
    }
}

#[tokio::test]
async fn csv_downloads_are_recorded() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let list = new_list(&a, "L", json!([{ "name": "Title", "type": "text" }])).await;
    let list = list["id"].as_str().unwrap().to_owned();
    a.wget("/admin/members.csv").await.expect(200);
    a.wget(&format!("/lists/{list}/rows.csv")).await.expect(200);
    for (name, kind, id) in [
        ("members.csv_downloaded", "workspace", a.ws.clone()),
        ("list.csv_downloaded", "list", list),
    ] {
        let r = wait_for(&srv, name, 1).await.remove(0);
        assert_eq!(r.action.target.kind, kind);
        assert_eq!(r.action.target.id, id);
        assert_eq!(r.action.actor, Actor::User(uid(&srv, "alice")));
        assert_eq!(r.action.source_ip, Some(loopback()));
    }
}

#[tokio::test]
async fn token_use_is_recorded_once_per_token_address_and_interval() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let (p, body) = pat_client(&srv, &a, &test_support::sc::of(&[test_support::sc::READS])).await;
    let token = body["id"].as_str().unwrap().to_owned();
    let again = |c: Client| async move {
        c.get("/v1/session").await.expect(200);
    };
    again(p.clone()).await;
    again(p.clone()).await;
    let r = wait_for(&srv, "token.used", 1).await.remove(0);
    assert_eq!(r.action.target.kind, "token");
    assert_eq!(r.action.target.id, token);
    assert_eq!(r.action.actor, Actor::User(uid(&srv, "alice")));
    assert_eq!(r.action.source_ip, Some(loopback()));
    // The default interval is an hour.
    clk.advance(3601 * SEC);
    again(p.clone()).await;
    let got = wait_for(&srv, "token.used", 2).await;
    assert_eq!(got.len(), 2, "{got:?}");
}

#[tokio::test]
async fn a_failed_read_is_recorded_and_hides_no_later_download() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let f = a
        .upload("n.txt", "text/plain", b"hello world".to_vec())
        .await;
    let blobs = srv.dir.path().join("files/blobs");
    let aside = srv.dir.path().join("files/blobs-aside");
    std::fs::rename(&blobs, &aside).unwrap();
    let range = [("range", "bytes=0-3")];
    assert_ne!(a.content_resp(&f.id, "", &range).await.status, 206);
    let r = wait_for(&srv, "file.downloaded", 1).await.remove(0);
    assert_eq!(r.action.outcome, Outcome::Failed);

    std::fs::rename(&aside, &blobs).unwrap();
    a.content_resp(&f.id, "", &range).await.expect(206);
    let got = wait_for(&srv, "file.downloaded", 2).await;
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[1].action.outcome, Outcome::Ok);
}

#[tokio::test]
async fn a_refused_request_is_recorded_once_and_hides_no_later_download() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let f = a
        .upload("n.txt", "text/plain", b"hello world".to_vec())
        .await;
    let range = [("range", "bytes=0-3")];
    b.content_resp(&f.id, "", &range).await.expect(404);
    b.content_resp(&f.id, "", &range).await.expect(404);
    let ch = a.create_channel("files", "channel", &[&b.user_id]).await;
    a.post_resp(&ch.id, &json!({ "text": "see", "files": [f.id] }))
        .await
        .expect(201);
    b.content_resp(&f.id, "", &range).await.expect(206);
    let got = wait_for(&srv, "file.downloaded", 2).await;
    let outcomes: Vec<_> = got.iter().map(|r| r.action.outcome).collect();
    assert_eq!(outcomes, [Outcome::Denied, Outcome::Ok], "{got:?}");
    // A file that is there is named, also to someone who may not see it.
    assert_eq!(got[0].action.target.id, f.id);
}

#[tokio::test]
async fn an_export_of_a_workspace_with_an_odd_id_works_by_hand_and_by_schedule() {
    // The store test covers PostgreSQL; this one edits the SQLite file.
    if common::pg::sqlite_only("renames a workspace with SQL") {
        return;
    }
    let srv = TestServer::start().await;
    let mut a = srv.client("alice").await;
    let alice = uid(&srv, "alice");
    // Imports keep the source's ids.
    common::db::sql_exec(
        &srv,
        &format!(
            "CREATE TEMP TABLE w AS SELECT * FROM workspaces WHERE id = '{ws}';
             UPDATE w SET id = 'acme-1', name = 'Imported';
             INSERT INTO workspaces SELECT * FROM w;
             CREATE TEMP TABLE m AS SELECT * FROM memberships
                 WHERE workspace = '{ws}' AND user = '{alice}';
             UPDATE m SET workspace = 'acme-1';
             INSERT INTO memberships SELECT * FROM m;",
            ws = a.ws
        ),
    );
    a.ws = "acme-1".into();
    let made = a
        .wpost(
            "/export-schedules",
            &json!({ "frequency": "daily", "no_files": true }),
        )
        .await;
    made.expect(201);
    let schedule = made.json()["id"].as_str().unwrap().to_owned();
    let storage = srv.storage();
    sql(&*storage).fire_export_schedule(&schedule).unwrap();
    srv.state.jobs.wake_org(&storage.get_org().unwrap().id);
    wait_for(&srv, "export.completed", 1).await;
    a.wpost("/exports", &json!({ "no_files": true }))
        .await
        .expect(202);
    for r in wait_for(&srv, "export.requested", 2).await {
        assert_eq!(r.action.workspace.as_deref(), Some("unknown"), "{r:?}");
    }
}

#[tokio::test]
async fn head_on_a_csv_records_nothing() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let list = new_list(&a, "L", json!([{ "name": "Title", "type": "text" }])).await;
    let list = list["id"].as_str().unwrap().to_owned();
    for path in [
        "/admin/members.csv".to_owned(),
        format!("/lists/{list}/rows.csv"),
    ] {
        let got = a.send(reqwest::Method::HEAD, &a.wpath(&path), None).await;
        got.expect(200);
    }
    // Records are written in order: this one comes after any the HEADs made.
    a.wget("/admin/members.csv").await.expect(200);
    wait_for(&srv, "members.csv_downloaded", 1).await;
    assert_eq!(all(&srv).len(), 1, "{:?}", all(&srv));
}

#[tokio::test]
async fn the_token_use_interval_is_configurable() {
    let clk = clock();
    let srv = TestServer::start_built(
        |c| c.actions.token_use_interval_seconds = 10,
        |b| b.clock(clk.clone()),
    )
    .await;
    let a = srv.client("alice").await;
    let (p, _) = pat_client(&srv, &a, &test_support::sc::of(&[test_support::sc::READS])).await;
    p.get("/v1/session").await.expect(200);
    clk.advance(11 * SEC);
    p.get("/v1/session").await.expect(200);
    wait_for(&srv, "token.used", 2).await;
}

/// Blocks on every `file.downloaded` record until released.
#[derive(Default)]
struct Stall {
    released: Mutex<bool>,
    wake: Condvar,
}

impl EventObserver for Stall {
    fn event(&self, _: &ObservedEvent<'_>) {}
    fn action(&self, record: &ActionRecord) {
        if record.action.action != "file.downloaded" {
            return;
        }
        let mut released = self.released.lock().unwrap();
        while !*released {
            released = self.wake.wait(released).unwrap();
        }
    }
}

#[tokio::test]
async fn downloads_complete_while_an_observer_stalls() {
    let stall = Arc::new(Stall::default());
    let srv = TestServer::start_built(|_| {}, |b| b.event_observer(stall.clone())).await;
    let a = srv.client("alice").await;
    let f = a.upload("n.txt", "text/plain", b"hello".to_vec()).await;
    let all = tokio::time::timeout(Duration::from_secs(10), async {
        for _ in 0..20 {
            a.content_resp(&f.id, "", &[]).await.expect(200);
        }
    })
    .await;
    // The first record reached the observer, which is still holding it.
    wait_for(&srv, "file.downloaded", 1).await;
    *stall.released.lock().unwrap() = true;
    stall.wake.notify_all();
    all.expect("a download waited for the observer");
}

#[tokio::test]
async fn groups_turned_off_write_nothing() {
    let srv = TestServer::start_built(
        |c| {
            c.actions.file_downloads = false;
            c.actions.exports = false;
            c.actions.csv_downloads = false;
            c.actions.token_use = false;
        },
        |b| b,
    )
    .await;
    let a = srv.client("alice").await;
    let f = a.upload("n.txt", "text/plain", b"hello".to_vec()).await;
    a.content_resp(&f.id, "", &[]).await.expect(200);
    a.wget("/admin/members.csv").await.expect(200);
    let (p, _) = pat_client(&srv, &a, &test_support::sc::of(&[test_support::sc::READS])).await;
    p.get("/v1/session").await.expect(200);
    a.post_json("/v1/admin/exports", &json!({ "no_files": true }))
        .await
        .expect(202);
    // Longer than the writer waits to fill a batch.
    tokio::time::sleep(Duration::from_millis(600)).await;
    // Making the token is recorded all the same: no group here covers that.
    let got: Vec<_> = all(&srv).into_iter().map(|r| r.action.action).collect();
    assert_eq!(got, ["token.created"]);
}

#[tokio::test]
async fn a_bot_is_an_app_in_the_records() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let general = a.conversation("general").await.id;
    let (bot, b) = full_bot(&srv, &a, "reader", Some(&general)).await;
    let f = a.upload("n.txt", "text/plain", b"hello".to_vec()).await;
    a.post_with_files(&general, "see", &[&f.id])
        .await
        .expect(201);
    b.content_resp(&f.id, "", &[]).await.expect(200);
    let list = new_list(&b, "L", json!([{ "name": "Title", "type": "text" }])).await;
    let list = list["id"].as_str().unwrap().to_owned();
    b.wget(&format!("/lists/{list}/rows.csv")).await.expect(200);
    // A bot may ask for the archive of its own messages.
    b.post_json("/v1/me/export", &json!({ "no_files": true }))
        .await
        .expect(202);
    let app = Actor::App(bot);
    for name in [
        "file.downloaded",
        "token.used",
        "list.csv_downloaded",
        "export.requested",
    ] {
        let got = wait_for(&srv, name, 1).await;
        assert_eq!(got[0].action.actor, app, "{got:?}");
    }
}

#[tokio::test]
async fn a_refused_download_of_no_file_holds_none_of_the_typed_text() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    a.content_resp("hunter_two", "", &[]).await.expect(404);
    let got = wait_for(&srv, "file.downloaded", 1).await;
    assert_eq!(got[0].action.target.id, "unknown", "{got:?}");
    assert_eq!(got[0].action.workspace.as_deref(), Some(a.ws.as_str()));
    a.send(
        reqwest::Method::GET,
        "/v1/workspaces/open_sesame/files/hunter_two/content",
        None,
    )
    .await;
    // Written in order: this one comes after any the request above made.
    a.content_resp("another_word", "", &[]).await.expect(404);
    wait_for(&srv, "file.downloaded", 3).await;
    let got = format!("{:?}", named(&srv, "file.downloaded"));
    for typed in ["hunter_two", "open_sesame", "another_word"] {
        assert!(!got.contains(typed), "{got}");
    }
}

/// Download latency and throughput, records on and off. Run by hand on a quiet
/// machine, from `apps/server`:
/// `cargo test --release -p server_http --test it -- read_records::measure_downloads --ignored --nocapture`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement, not a check"]
async fn measure_downloads() {
    const SEQUENTIAL: usize = 2000;
    const WORKERS: usize = 16;
    const EACH: usize = 500;
    for round in 1..=3 {
        for on in [false, true] {
            let mut srv = TestServer::start_built(
                |c| {
                    c.actions.file_downloads = on;
                    c.rate_limits.enabled = false;
                },
                |b| b,
            )
            .await;
            let a = srv.client("alice").await;
            let f = a
                .upload("f.bin", "application/octet-stream", vec![7; 64 * 1024])
                .await;
            let mut took = Vec::with_capacity(SEQUENTIAL);
            for _ in 0..SEQUENTIAL {
                let t = std::time::Instant::now();
                a.content_resp(&f.id, "", &[]).await.expect(200);
                took.push(t.elapsed());
            }
            took.sort();
            let start = std::time::Instant::now();
            let workers: Vec<_> = (0..WORKERS)
                .map(|_| {
                    let (a, id) = (a.clone(), f.id.clone());
                    tokio::spawn(async move {
                        for _ in 0..EACH {
                            a.content_resp(&id, "", &[]).await.expect(200);
                        }
                    })
                })
                .collect();
            for w in workers {
                w.await.unwrap();
            }
            let rate = (WORKERS * EACH) as f64 / start.elapsed().as_secs_f64();
            println!(
                "round {round} records={on}: p50 {:?} p99 {:?}, {rate:.0} downloads/s",
                took[SEQUENTIAL / 2],
                took[SEQUENTIAL * 99 / 100],
            );
            srv.stop().await;
        }
    }
}
