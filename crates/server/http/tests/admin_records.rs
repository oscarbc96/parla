//! The records the server writes for administrative changes: roles, members,
//! settings, and the same requests when they are refused.

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use parla_server_ext::{ActionCursor, ActionRecord, Actor, Outcome};
use serde_json::{Value, json};
use server_http::store::sql;
use test_support as common;

use common::accounts::{PW, invite_token, labs_with_member, new_ws};
use common::adm::{pat_client, uid};
use common::auth::{clock, give_password, start, start_clocked, start_with};
use common::convs_people::{T0, WAIT, poll};
use common::http::{Client, Resp, TestServer};
use common::role_path;

use crate::sign_in_records::behind_proxy;

const SEC: u64 = 1_000_000;

/// Keeps the write lock of the store until the value is dropped.
fn hold_writes(srv: &TestServer) -> mpsc::Sender<()> {
    let storage = srv.storage();
    let (held, is_held) = mpsc::channel();
    let (release, released) = mpsc::channel();
    std::thread::spawn(move || {
        sql(&*storage)
            .write(move |_| {
                held.send(()).unwrap();
                let _ = released.recv();
                Ok(())
            })
            .unwrap();
    });
    is_held.recv().unwrap();
    release
}

/// A server for [`hold_writes`], with token use not recorded: that writer would
/// wait for the held store too, on a connection of the small test pool.
async fn start_to_hold() -> TestServer {
    start_with(|c| c.actions.token_use = false).await
}

/// Without the records of token use, which the tokens here also leave
/// (`read_records` checks those).
fn administrative(records: Vec<ActionRecord>) -> Vec<ActionRecord> {
    records
        .into_iter()
        .filter(|r| r.action.action != "token.used")
        .collect()
}

/// The records written after it was opened, with ids shown as names.
pub(crate) struct Log<'a> {
    srv: &'a TestServer,
    from: ActionCursor,
    names: Vec<(String, String)>,
}

impl<'a> Log<'a> {
    pub(crate) fn open(srv: &'a TestServer, a: &Client) -> Self {
        let mut names = vec![(a.ws.clone(), "ws".to_owned())];
        for who in ["alice", "bob", "carol"] {
            names.push((uid(srv, who), who.to_owned()));
        }
        let from = srv.storage().read_actions(None, 1000).unwrap().cursor;
        Self { srv, from, names }
    }

    pub(crate) fn name(&mut self, id: &str, name: &str) {
        self.names.push((id.to_owned(), name.to_owned()));
    }

    pub(crate) fn records(&mut self) -> Vec<ActionRecord> {
        let page = self
            .srv
            .storage()
            .read_actions(Some(&self.from), 1000)
            .unwrap();
        self.from = page.cursor;
        administrative(page.records)
    }

    /// Checks that `r` refused its request and waits for its record, if any.
    pub(crate) async fn refused(&self, r: Resp) {
        r.expect(403);
        self.settle().await;
    }

    /// Waits for the records written after their answer.
    pub(crate) async fn settle(&self) {
        let idle = tokio::time::timeout(WAIT, self.srv.state.refused.idle());
        idle.await.expect("the records of refusals are written");
    }

    /// `action outcome actor -> kind:target @workspace key=value ..`, one
    /// line per record since the last call.
    pub(crate) fn lines(&mut self) -> Vec<String> {
        let records = self.records();
        records.iter().map(|r| self.line(r)).collect()
    }

    pub(crate) fn line(&self, r: &ActionRecord) -> String {
        let show = |id: &str| {
            let named = self.names.iter().find(|(i, _)| i == id);
            named.map_or(id.to_owned(), |(_, n)| n.clone())
        };
        let a = &r.action;
        let outcome = match a.outcome {
            Outcome::Ok => "ok",
            Outcome::Denied => "denied",
            Outcome::Failed => "failed",
        };
        let actor = match &a.actor {
            Actor::User(u) => show(u),
            Actor::App(u) => format!("app:{}", show(u)),
            Actor::System => "system".into(),
            Actor::Operator => "operator".into(),
        };
        let mut line = format!(
            "{} {outcome} {actor} -> {}:{}",
            a.action,
            a.target.kind,
            show(&a.target.id)
        );
        if let Some(w) = &a.workspace {
            line += &format!(" @{}", show(w));
        }
        for (k, v) in &a.ids {
            line += &format!(" {k}={}", show(v));
        }
        for (k, v) in &a.counts {
            line += &format!(" {k}={v}");
        }
        line
    }
}

fn member(who: &str) -> String {
    format!("/admin/members/{who}")
}

#[tokio::test]
async fn a_role_change_gives_the_old_and_new_role_and_nothing_else() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bob = uid(&srv, "bob");
    let mut log = Log::open(&srv, &a);

    a.patch_member(&bob, &json!({ "role": "admin" }))
        .await
        .expect(200);
    assert_eq!(
        log.lines(),
        ["member.role_changed ok alice -> member:bob @ws new_role=admin old_role=member"]
    );

    // The current role again, and a profile edit, change no role.
    a.patch_member(&bob, &json!({ "role": "admin" }))
        .await
        .expect(200);
    a.patch_member(&bob, &json!({ "title": "Editor" }))
        .await
        .expect(200);
    assert_eq!(log.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn an_ownership_transfer_is_recorded_with_the_role_it_gives() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let mut log = Log::open(&srv, &a);
    let path = a.wpath("/admin/transfer-ownership");
    a.post_json(&path, &json!({ "user_id": uid(&srv, "bob") }))
        .await
        .expect(204);
    assert_eq!(
        log.lines(),
        [
            "member.role_changed ok alice -> member:bob @ws new_role=owner old_role=member",
            "workspace.ownership_transferred ok alice -> member:bob @ws",
        ]
    );
}

#[tokio::test]
async fn channel_managers_are_recorded_when_appointed_and_when_they_stop() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (bob, carol) = (uid(&srv, "bob"), uid(&srv, "carol"));
    let conv = a.create_channel("plans", "channel", &[&bob, &carol]).await;
    let mut log = Log::open(&srv, &a);
    log.name(&conv.id, "plans");
    for who in [&bob, &carol] {
        let path = a.wpath(&role_path(&conv.id, who));
        // Asking twice changes the role once.
        for _ in 0..2 {
            a.patch_json(&path, &json!({ "role": "manager" }))
                .await
                .expect(200);
        }
    }
    let path = a.wpath(&role_path(&conv.id, &bob));
    a.patch_json(&path, &json!({ "role": "member" }))
        .await
        .expect(200);
    // A guest manages nothing.
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    let changed = |who: &str, new: &str, old: &str| {
        format!(
            "conversation.role_changed ok alice -> member:{who} @ws \
             conversation=plans new_role={new} old_role={old}"
        )
    };
    assert_eq!(
        log.lines(),
        [
            changed("bob", "manager", "member"),
            changed("carol", "manager", "member"),
            changed("bob", "member", "manager"),
            "member.role_changed ok alice -> member:carol @ws new_role=guest old_role=member"
                .into(),
            changed("carol", "member", "manager"),
        ]
    );
}

#[tokio::test]
async fn joining_leaving_and_removal_are_recorded() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let labs = new_ws(&a, "Labs").await;
    let mut log = Log::open(&srv, &a);
    log.name(&labs.ws, "labs");
    let token = invite_token(&labs, json!({ "role": "member" })).await;
    let invites = labs.wget("/admin/invites").await.expect(200).json();
    log.name(invites["items"][0]["id"].as_str().unwrap(), "invite");
    b.post_json("/v1/invites/accept", &json!({ "token": token }))
        .await
        .expect(200);
    b.on(&labs.ws).wpost("/leave", &json!({})).await.expect(204);
    a.delete(&a.wpath(&member(&uid(&srv, "carol"))))
        .await
        .expect(204);
    let lines = log.lines();
    assert_eq!(
        lines,
        [
            "invite.created ok alice -> invite:invite @labs role=member",
            "member.joined ok bob -> member:bob @labs role=member",
            "invite.accepted ok bob -> invite:invite @labs",
            "member.left ok bob -> member:bob @labs",
            "member.removed ok alice -> member:carol @ws",
        ]
    );
    assert!(!lines.concat().contains(&token));
}

#[tokio::test]
async fn a_guest_whose_time_is_up_is_recorded_as_expired_by_the_system() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let bob = uid(&srv, "bob");
    a.patch_member(
        &bob,
        &json!({ "role": "guest", "guest_expires": T0 + 3600 * SEC }),
    )
    .await
    .expect(200);
    let mut log = Log::open(&srv, &a);
    srv.advance(&clk, 3601);
    let lines = poll("the guest to expire", || {
        let l = log.lines();
        async move { (!l.is_empty()).then_some(l) }
    })
    .await;
    assert_eq!(lines, ["member.expired ok system -> member:bob @ws"]);
}

#[tokio::test]
async fn deactivation_is_recorded_from_every_place_it_can_be_done() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (bob, carol) = (uid(&srv, "bob"), uid(&srv, "carol"));
    let mut log = Log::open(&srv, &a);
    for deactivated in [true, true, false] {
        a.patch_member(&bob, &json!({ "deactivated": deactivated }))
            .await
            .expect(200);
    }
    for what in ["deactivate", "reactivate"] {
        a.post_json(&format!("/v1/admin/accounts/{carol}/{what}"), &json!({}))
            .await
            .expect(204);
    }
    give_password(&srv, "carol", PW);
    let c = srv.client("carol").await;
    c.post_json("/v1/me/deactivate", &json!({ "password": PW }))
        .await
        .expect(204);
    assert_eq!(
        log.lines(),
        [
            "member.deactivated ok alice -> member:bob @ws",
            "member.reactivated ok alice -> member:bob @ws",
            "member.deactivated ok alice -> member:carol",
            "member.reactivated ok alice -> member:carol",
            "member.deactivated ok carol -> member:carol",
        ]
    );
}

#[tokio::test]
async fn a_settings_change_names_each_setting_that_changed_and_no_value() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let mut log = Log::open(&srv, &a);
    a.patch_settings(&json!({
        "description": "Quarterly numbers",
        "delete_own": false,
        "edit_own": true,
        "permissions": { "invite": "owners", "pin": "members" },
    }))
    .await
    .expect(200);
    let records = log.records();
    let mut lines: Vec<_> = records.iter().map(|r| log.line(r)).collect();
    lines.sort();
    assert_eq!(
        lines,
        [
            "workspace.setting_changed ok alice -> workspace:ws @ws permission=invite setting=permissions",
            "workspace.setting_changed ok alice -> workspace:ws @ws setting=delete_own",
            "workspace.setting_changed ok alice -> workspace:ws @ws setting=description",
        ]
    );
    let all = format!("{records:?}");
    assert!(!all.contains("Quarterly") && !all.contains("owners"));

    let org = srv.storage().get_org().unwrap().id;
    log.name(&org, "org");
    for _ in 0..2 {
        a.patch_json(
            "/v1/admin/org",
            &json!({ "members_create_workspaces": true, "session_lifetime_hours": 12 }),
        )
        .await
        .expect(200);
    }
    let mut lines = log.lines();
    lines.sort();
    assert_eq!(
        lines,
        [
            "org.setting_changed ok alice -> org:org setting=members_create_workspaces",
            "org.setting_changed ok alice -> org:org setting=session_lifetime_hours",
        ]
    );
}

#[tokio::test]
async fn a_request_refused_for_the_role_is_recorded_as_denied() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (alice, carol) = (uid(&srv, "alice"), uid(&srv, "carol"));
    let conv = a
        .create_channel("plans", "channel", &[&b.user_id, &carol])
        .await;
    let mut log = Log::open(&srv, &a);
    log.name(&conv.id, "plans");
    log.name(&srv.storage().get_org().unwrap().id, "org");

    log.refused(b.patch_member(&carol, &json!({ "role": "admin" })).await)
        .await;
    log.refused(
        b.patch_member(&carol, &json!({ "deactivated": true }))
            .await,
    )
    .await;
    log.refused(b.delete(&b.wpath(&member(&carol))).await).await;
    log.refused(
        b.post_json(
            &b.wpath("/admin/transfer-ownership"),
            &json!({ "user_id": carol }),
        )
        .await,
    )
    .await;
    log.refused(
        b.patch_json(
            &b.wpath(&role_path(&conv.id, &carol)),
            &json!({ "role": "manager" }),
        )
        .await,
    )
    .await;
    log.refused(b.patch_settings(&json!({ "delete_own": false })).await)
        .await;
    log.refused(
        b.patch_settings(&json!({ "delete_own": false, "name": "Mine", "edit_own": true }))
            .await,
    )
    .await;
    log.refused(
        b.patch_json("/v1/admin/org", &json!({ "session_lifetime_hours": 12 }))
            .await,
    )
    .await;
    log.refused(
        b.post_json(
            &format!("/v1/admin/accounts/{alice}/deactivate"),
            &json!({}),
        )
        .await,
    )
    .await;
    let records = log.records();
    let lines: Vec<_> = records.iter().map(|r| log.line(r)).collect();
    assert_eq!(
        lines,
        [
            "member.role_changed denied bob -> member:carol @ws new_role=admin old_role=member",
            "member.deactivated denied bob -> member:carol @ws",
            "member.removed denied bob -> member:carol @ws",
            "workspace.ownership_transferred denied bob -> member:carol @ws",
            "conversation.role_changed denied bob -> member:carol @ws conversation=plans new_role=manager old_role=member",
            "workspace.setting_changed denied bob -> workspace:ws @ws setting=delete_own",
            "workspace.setting_changed denied bob -> workspace:ws @ws settings=2",
            "org.setting_changed denied bob -> org:org setting=session_lifetime_hours",
            "member.deactivated denied bob -> member:alice",
        ]
    );
    assert!(records.iter().all(|r| r.action.source_ip.is_some()));
}

#[tokio::test]
async fn a_token_without_the_scope_is_recorded_as_denied() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (token, _) = pat_client(&srv, &a, &["users_read"]).await;
    let bob = uid(&srv, "bob");
    let mut log = Log::open(&srv, &a);
    token
        .on(&a.ws)
        .patch_member(&bob, &json!({ "role": "admin" }))
        .await
        .expect(403);
    log.settle().await;
    assert_eq!(
        log.lines(),
        ["member.role_changed denied alice -> member:bob @ws new_role=admin old_role=member"]
    );
}

#[tokio::test]
async fn a_denied_record_has_the_full_address_of_the_caller() {
    let srv = start_with(behind_proxy).await;
    let a = srv.client("alice").await;
    let mut b = srv.client("bob").await;
    let from = "2001:db8:1:2:3:4:5:6";
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-forwarded-for", from.parse().unwrap());
    let http = reqwest::Client::builder().default_headers(headers);
    b.http = http.build().unwrap();
    let mut log = Log::open(&srv, &a);
    log.refused(b.patch_settings(&json!({ "delete_own": false })).await)
        .await;
    let ips: Vec<_> = log.records().iter().map(|r| r.action.source_ip).collect();
    assert_eq!(ips, [from.parse().ok()]);
}

#[tokio::test]
async fn a_refusal_is_answered_before_its_record_is_written() {
    let srv = start_to_hold().await;
    let a = srv.client("alice").await;
    let (token, _) = pat_client(&srv, &a, &["users_read"]).await;
    let token = token.on(&a.ws);
    let (bob, role) = (uid(&srv, "bob"), json!({ "role": "admin" }));
    let mut log = Log::open(&srv, &a);
    let writes = hold_writes(&srv);
    let answer = tokio::time::timeout(Duration::from_secs(5), token.patch_member(&bob, &role));
    let answer = answer.await;
    drop(writes);
    answer.expect("the answer waited for the store").expect(403);
    let lines = poll("the record", || {
        let l = log.lines();
        async move { (!l.is_empty()).then_some(l) }
    })
    .await;
    assert_eq!(
        lines,
        ["member.role_changed denied alice -> member:bob @ws new_role=admin old_role=member"]
    );
}

#[tokio::test]
async fn a_refused_settings_request_names_the_picture_and_never_compares_too_many() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let mut log = Log::open(&srv, &a);
    let icon = json!({ "icon_file": "f_other" });
    log.refused(b.patch_settings(&icon).await).await;
    let many: serde_json::Map<_, _> = (0..129).map(|i| (format!("s{i}"), json!(i))).collect();
    log.refused(b.patch_settings(&many.into()).await).await;
    assert_eq!(
        log.lines(),
        [
            "workspace.setting_changed denied bob -> workspace:ws @ws setting=icon_url",
            "workspace.setting_changed denied bob -> workspace:ws @ws",
        ]
    );
}

#[tokio::test]
async fn refusals_over_the_bound_are_dropped_with_one_warning() {
    let srv = start_to_hold().await;
    let a = srv.client("alice").await;
    let (token, _) = pat_client(&srv, &a, &["users_read"]).await;
    let token = token.on(&a.ws);
    let (bob, role) = (uid(&srv, "bob"), json!({ "role": "admin" }));
    let mut log = Log::open(&srv, &a);
    let warnings = Arc::new(Mutex::new(vec![]));
    let sink = warnings.clone();
    srv.state.ops.log.set_sink(move |line| {
        if line.contains("not_recorded") {
            sink.lock().unwrap().push(line.to_owned());
        }
    });
    let writes = hold_writes(&srv);
    for _ in 0..7 {
        let answer = tokio::time::timeout(Duration::from_secs(5), token.patch_member(&bob, &role));
        answer.await.expect("no wait for the store").expect(403);
    }
    drop(writes);
    log.settle().await;
    assert_eq!(log.lines().len(), 4);
    let warned = warnings.lock().unwrap().clone();
    assert!(
        warned.len() == 1 && warned[0].contains("count=3"),
        "{warned:?}"
    );

    // Room again.
    log.refused(token.patch_member(&bob, &role).await).await;
    assert_eq!(log.lines().len(), 1);
}

#[tokio::test]
async fn a_shutdown_waits_for_the_records_of_refusals() {
    let mut srv = start_to_hold().await;
    let a = srv.client("alice").await;
    let (token, _) = pat_client(&srv, &a, &["users_read"]).await;
    let token = token.on(&a.ws);
    let bob = uid(&srv, "bob");
    let from = Log::open(&srv, &a).from;
    let writes = hold_writes(&srv);
    let role = json!({ "role": "admin" });
    token.patch_member(&bob, &role).await.expect(403);
    let st = srv.state.clone();
    let release = tokio::spawn(async move {
        poll("the drain", || {
            let draining = st.ops.is_draining();
            async move { draining.then_some(()) }
        })
        .await;
        drop(writes);
    });
    srv.stop().await;
    release.await.unwrap();
    let page = srv.storage().read_actions(Some(&from), 10).unwrap();
    assert_eq!(administrative(page.records).len(), 1);
}

#[tokio::test]
async fn a_drain_that_ends_first_warns_once_how_many_refusals_were_not_recorded() {
    // Token use off as in `start_to_hold`, and a short drain.
    let mut srv = start_with(|c| {
        c.actions.token_use = false;
        c.ops.drain_seconds = 1;
    })
    .await;
    let a = srv.client("alice").await;
    let (token, _) = pat_client(&srv, &a, &["users_read"]).await;
    let token = token.on(&a.ws);
    let (bob, role) = (uid(&srv, "bob"), json!({ "role": "admin" }));
    let (warned, mut warning) = tokio::sync::mpsc::unbounded_channel();
    srv.state.ops.log.set_sink(move |line| {
        if line.contains("refused_administrative") {
            let _ = warned.send(line.to_owned());
        }
    });
    let writes = hold_writes(&srv);
    // Four wait for the store, and two more have no place to wait.
    for _ in 0..6 {
        token.patch_member(&bob, &role).await.expect(403);
    }
    let release = tokio::spawn(async move {
        let first = tokio::time::timeout(Duration::from_secs(10), warning.recv()).await;
        drop(writes);
        (first, warning)
    });
    srv.stop().await;
    let (first, mut warning) = release.await.unwrap();
    let first = first.expect("a warning").unwrap();
    assert!(first.contains("count=6"), "{first}");
    assert!(!first.contains(&bob) && !first.contains("admin/members"));
    // Those that waited end at last, and add no second warning.
    let idle = tokio::time::timeout(WAIT, srv.state.refused.idle());
    idle.await.expect("the writes end");
    assert!(warning.try_recv().is_err());
}

#[tokio::test]
async fn a_denied_record_names_only_a_target_the_caller_shares_a_workspace_with() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let labs = labs_with_member(&srv, &a, &c).await;
    a.delete(&a.wpath(&member(&c.user_id))).await.expect(204);
    let mut log = Log::open(&srv, &a);
    let role = json!({ "role": "admin" });
    let absent = format!("u_{}", "0".repeat(32));
    // Not an id, an id nobody has, and a person of another workspace.
    for who in ["someone%40example.org", "owner", &absent, &c.user_id] {
        log.refused(b.patch_member(who, &role).await).await;
    }
    let unknown = "member.role_changed denied bob -> member:unknown @ws new_role=admin";
    assert_eq!(log.lines(), [unknown; 4]);

    // A workspace the caller is not in is not named either.
    let (token, _) = pat_client(&srv, &b, &["users_read"]).await;
    log.lines();
    token
        .on(&labs.ws)
        .patch_member(&c.user_id, &role)
        .await
        .expect(403);
    log.settle().await;
    assert_eq!(
        log.lines(),
        ["member.role_changed denied bob -> member:unknown new_role=admin"]
    );
}

#[tokio::test]
async fn reads_bad_requests_and_requests_that_change_nothing_give_no_denied_record() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let carol = uid(&srv, "carol");
    let mut log = Log::open(&srv, &a);

    b.get(&b.wpath("/admin/members")).await.expect(403);
    srv.stranger()
        .on(&a.ws)
        .patch_member(&carol, &json!({ "role": "admin" }))
        .await
        .expect(401);
    a.patch_member(&carol, &json!({ "role": "captain" }))
        .await
        .expect(400);
    a.patch_settings(&json!({ "delete_own": "no" }))
        .await
        .expect(400);
    // Refused, but none of them would have changed a role or a setting.
    for body in [
        json!({ "role": "member" }),
        json!({ "role": "captain" }),
        json!({ "deactivated": false }),
        json!({ "title": "Editor" }),
        Value::Null,
    ] {
        b.patch_member(&carol, &body).await;
        log.settle().await;
    }
    for body in [json!({ "delete_own": true }), json!({ "no_such": 1 })] {
        log.refused(b.patch_settings(&body).await).await;
    }
    let raw = b.wpath(&member(&carol));
    b.send(reqwest::Method::PATCH, &raw, Some(b"{".to_vec()))
        .await;
    log.settle().await;
    assert_eq!(log.lines(), Vec::<String>::new());
}
