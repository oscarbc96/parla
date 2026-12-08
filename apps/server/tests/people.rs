//! People: directory, profiles, status, typing, user groups and
//! deactivation; people search, pickers, avatars, pronunciation, phone, email
//! visibility and synced preferences. Black box over HTTP and the event socket.

use crate::common;

use common::accounts::labs_with_member;
use common::adm::uid;
use common::auth::{Browser, clock, sign_in, start};
use common::auto::*;
use common::convs_people::{SEC, events_of, has, of, quiet, typing_count, wait_for};
use common::db::sql_exec;
use common::http::{Client, TestServer};
use common::ids;
use common::kept::ev_json;
use common::waits::{next_frame, wait_export};
use parla_protocol::{
    ErrorCode, Event, Member, MemberProfile, Page, ServerFrame, UploadTicket, UserGroup,
    WorkspaceSettings,
};
use serde_json::{Value, json};
use std::time::Duration;

async fn trio() -> (TestServer, Client, Client, Client) {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    (srv, a, b, c)
}

fn member_events(evs: &[parla_protocol::DurableEvent]) -> Vec<Member> {
    of(evs, "member_updated")
        .into_iter()
        .map(|e| match e {
            Event::MemberUpdated { member } => member.clone(),
            _ => unreachable!(),
        })
        .collect()
}

#[tokio::test]
async fn lookup_by_ids_is_capped_and_skips_strangers() {
    let (_s, a, b, c) = trio().await;
    let q = format!("/members?ids={},{},u_nobody", a.user_id, c.user_id);
    let p: Page<Member> = b.get(&b.wpath(&q)).await.expect(200).typed();
    let mut ids: Vec<_> = p.items.iter().map(|m| m.id.clone()).collect();
    ids.sort();
    let mut want = vec![a.user_id.clone(), c.user_id.clone()];
    want.sort();
    assert_eq!(ids, want);
    let many: Vec<String> = (0..101).map(|i| format!("u_{i}")).collect();
    b.get(&b.wpath(&format!("/members?ids={}", many.join(","))))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let hundred: Vec<String> = (0..100).map(|i| format!("u_{i}")).collect();
    b.get(&b.wpath(&format!("/members?ids={}", hundred.join(","))))
        .await
        .expect(200);
}

#[tokio::test]
async fn the_directory_matches_prefixes_and_pages() {
    let (_s, a, b, c) = trio().await;
    c.patch_json(
        "/v1/me/profile",
        &json!({"real_name": "Ada Lovelace", "display_name": "Countess"}),
    )
    .await
    .expect(200);
    let ids = |p: Page<Member>| p.items.into_iter().map(|m| m.id).collect::<Vec<_>>();
    let q = |s: &str| b.wpath(&format!("/members?query={s}"));
    assert_eq!(
        ids(b.get(&q("ALI")).await.expect(200).typed()),
        std::slice::from_ref(&a.user_id)
    );
    assert_eq!(
        ids(b.get(&q("count")).await.expect(200).typed()),
        std::slice::from_ref(&c.user_id)
    );
    assert_eq!(
        ids(b.get(&q("love")).await.expect(200).typed()),
        std::slice::from_ref(&c.user_id)
    );
    assert_eq!(
        ids(b.get(&q("ada")).await.expect(200).typed()),
        std::slice::from_ref(&c.user_id)
    );
    assert!(ids(b.get(&q("zzz")).await.expect(200).typed()).is_empty());
    assert!(
        ids(b.get(&q("lice")).await.expect(200).typed()).is_empty(),
        "prefix, not substring"
    );
    let mut all = vec![];
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            Some(cur) => b.wpath(&format!("/members?limit=1&cursor={cur}")),
            None => b.wpath("/members?limit=1"),
        };
        let p: Page<Member> = b.get(&path).await.expect(200).typed();
        assert!(p.items.len() <= 1);
        all.extend(ids(Page {
            items: p.items,
            next_cursor: None,
        }));
        match p.next_cursor {
            Some(n) => cursor = Some(n),
            None => break,
        }
    }
    assert_eq!(all.len(), 3);
}

#[tokio::test]
async fn profiles_change_and_everyone_in_the_workspace_hears() {
    let (_s, a, b, c) = trio().await;
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let resp = b
        .patch_json(
            "/v1/me/profile",
            &json!({
                "display_name": "Bobby", "real_name": "Robert", "title": "Engineer",
                "pronouns": "he/him", "tz": "Europe/Madrid"
            }),
        )
        .await
        .expect(200)
        .typed::<MemberProfile>();
    let p = resp;
    assert_eq!(p.member.display_name, "Bobby");
    assert_eq!(p.title.as_deref(), Some("Engineer"));
    for w in [&mut wa, &mut wb] {
        let evs = events_of(&quiet(w).await);
        let m = member_events(&evs);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].display_name, "Bobby");
        assert_eq!(m[0].tz.as_deref(), Some("Europe/Madrid"));
    }
    let prof: MemberProfile = a
        .get(&a.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect(200)
        .typed();
    assert_eq!(prof.pronouns.as_deref(), Some("he/him"));
    assert_eq!(prof.real_name_of(), Some("Robert"));
    b.patch_json("/v1/me/profile", &json!({"title": null}))
        .await
        .expect(200);
    let prof: MemberProfile = a
        .get(&a.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect(200)
        .typed();
    assert!(prof.title.is_none());
    assert_eq!(
        prof.pronouns.as_deref(),
        Some("he/him"),
        "absent fields stay"
    );
    b.patch_json("/v1/me/profile", &json!({"tz": "Mars/Olympus"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.patch_json("/v1/me/profile", &json!({"display_name": "x".repeat(101)}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.get(&a.wpath("/members/u_nobody/profile"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let _ = c;
}

trait RealName {
    fn real_name_of(&self) -> Option<&str>;
}
impl RealName for MemberProfile {
    fn real_name_of(&self) -> Option<&str> {
        self.member.real_name.as_deref()
    }
}

#[tokio::test]
async fn handles_follow_rules_and_stay_unique() {
    let (_s, a, b, _c) = trio().await;
    for bad in [
        "",
        "Has Space",
        "UPPER",
        "x".repeat(33).as_str(),
        "-lead",
        "a/b",
    ] {
        b.patch_json("/v1/me/profile", &json!({"handle": bad}))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    b.patch_json("/v1/me/profile", &json!({"handle": "alice"}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    let p: MemberProfile = b
        .patch_json("/v1/me/profile", &json!({"handle": "bobby.b"}))
        .await
        .expect(200)
        .typed();
    assert_eq!(p.member.handle, "bobby.b");
    let found: Page<Member> = a
        .get(&a.wpath("/members?query=bobby"))
        .await
        .expect(200)
        .typed();
    assert_eq!(found.items.len(), 1);
}

#[tokio::test]
async fn workspaces_define_custom_profile_fields() {
    let (_s, a, b, _c) = trio().await;
    b.patch_json(&b.wpath("/settings"), &json!({"profile_fields": []}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let s: WorkspaceSettings = a
        .patch_json(
            &a.wpath("/settings"),
            &json!({"profile_fields": [{"id": "team", "label": "Team"}, {"id": "office", "label": "Office"}]}),
        )
        .await
        .expect(200)
        .typed();
    assert_eq!(s.profile_fields.len(), 2);
    let s: WorkspaceSettings = b.get(&b.wpath("/settings")).await.expect(200).typed();
    assert_eq!(s.profile_fields[0].id, "team");
    a.patch_json(
        &a.wpath("/settings"),
        &json!({"profile_fields": [{"id": "Bad Id", "label": "x"}]}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let mut wa = a.live().await;
    b.patch_json(
        "/v1/me/profile",
        &json!({"workspace": b.ws, "fields": {"team": "Platform"}}),
    )
    .await
    .expect(200);
    assert!(has(&events_of(&quiet(&mut wa).await), "member_updated"));
    let p: MemberProfile = a
        .get(&a.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect(200)
        .typed();
    assert_eq!(p.fields.get("team"), Some(&json!("Platform")));
    b.patch_json(
        "/v1/me/profile",
        &json!({"workspace": b.ws, "fields": {"nope": "x"}}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    b.patch_json(
        "/v1/me/profile",
        &json!({"workspace": b.ws, "fields": {"office": "Madrid", "team": null}}),
    )
    .await
    .expect(200);
    let p: MemberProfile = a
        .get(&a.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect(200)
        .typed();
    assert_eq!(p.fields.len(), 1);
    assert_eq!(p.fields.get("office"), Some(&json!("Madrid")));
}

#[tokio::test]
async fn status_is_set_cleared_and_expires_on_the_next_due_time() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let mut wa = a.live().await;
    let now = common::convs_people::T0;
    b.put_json(
        "/v1/me/status",
        &json!({"emoji": ":palm_tree:", "text": "Away", "expires": now + 60 * SEC}),
    )
    .await
    .expect(204);
    let m = member_events(&events_of(&quiet(&mut wa).await));
    assert_eq!(m[0].status.as_ref().unwrap().text, "Away");
    assert_eq!(m[0].status.as_ref().unwrap().expires, Some(now + 60 * SEC));
    srv.advance(&clk, 30);
    assert!(quiet(&mut wa).await.is_empty(), "nothing before it is due");
    srv.advance(&clk, 31);
    let f = wait_for(&mut wa, Duration::from_secs(2), |f| {
        matches!(f, ServerFrame::Event(e) if matches!(&e.event, Event::MemberUpdated { member } if member.status.is_none()))
    })
    .await;
    assert!(
        f.is_some(),
        "expiry clears the status and tells the workspace"
    );
    let me: Page<Member> = a
        .get(&a.wpath(&format!("/members?ids={}", b.user_id)))
        .await
        .expect(200)
        .typed();
    assert!(me.items[0].status.is_none());
}

#[tokio::test]
async fn a_new_earlier_expiry_wakes_the_timer() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let now = common::convs_people::T0;
    b.put_json(
        "/v1/me/status",
        &json!({"emoji": ":a:", "text": "late", "expires": now + 3600 * SEC}),
    )
    .await
    .expect(204);
    c.put_json(
        "/v1/me/status",
        &json!({"emoji": ":b:", "text": "soon", "expires": now + 10 * SEC}),
    )
    .await
    .expect(204);
    let mut wa = a.live().await;
    srv.advance(&clk, 11);
    let f = wait_for(&mut wa, Duration::from_secs(2), |f| {
        matches!(f, ServerFrame::Event(e) if matches!(&e.event, Event::MemberUpdated { member } if member.id == c.user_id && member.status.is_none()))
    })
    .await;
    assert!(f.is_some());
    let bob: Page<Member> = a
        .get(&a.wpath(&format!("/members?ids={}", b.user_id)))
        .await
        .expect(200)
        .typed();
    assert!(
        bob.items[0].status.is_some(),
        "the later status is untouched"
    );
}

#[tokio::test]
async fn status_values_are_checked_and_null_clears() {
    let (_s, a, b, _c) = trio().await;
    b.put_json(
        "/v1/me/status",
        &json!({"emoji": ":x:", "text": "t".repeat(101)}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    b.put_json(
        "/v1/me/status",
        &json!({"emoji": ":x:", "text": "ok", "expires": 5}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    b.put_json(
        "/v1/me/status",
        &json!({"emoji": ":x:", "text": "t".repeat(100)}),
    )
    .await
    .expect(204);
    let mut wa = a.live().await;
    b.put_json("/v1/me/status", &Value::Null).await.expect(204);
    let m = member_events(&events_of(&quiet(&mut wa).await));
    assert_eq!(m.len(), 1);
    assert!(m[0].status.is_none());
    b.put_json("/v1/me/status", &Value::Null).await.expect(204);
    assert!(
        events_of(&quiet(&mut wa).await).is_empty(),
        "clearing nothing changes nothing"
    );
}

#[tokio::test]
async fn typing_is_limited_to_once_per_three_seconds_and_never_echoed() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let typing = |c: &Client| {
        let path = c.wpath(&format!("/conversations/{}/typing", g.id));
        let c = c.clone();
        async move { c.post_json(&path, &json!({})).await }
    };
    typing(&b).await.expect(204);
    typing(&b).await.expect(204);
    srv.advance(&clk, 2);
    typing(&b).await.expect(204);
    assert_eq!(typing_count(&quiet(&mut wa).await), 1);
    srv.advance(&clk, 2);
    typing(&b).await.expect(204);
    assert_eq!(
        typing_count(&quiet(&mut wa).await),
        1,
        "allowed again after 3 s"
    );
    assert_eq!(
        typing_count(&quiet(&mut wb).await),
        0,
        "never echoed to the sender"
    );
    typing(&a).await.expect(204);
    assert_eq!(
        typing_count(&quiet(&mut wb).await),
        1,
        "other users have their own allowance"
    );
}

#[tokio::test]
async fn user_groups_are_managed_by_admins_and_keep_resolving_mentions() {
    let (_s, a, b, c) = trio().await;
    let ug = b.wpath("/user-groups");
    b.post_json(&ug, &json!({"handle": "eng", "name": "Engineering"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let mut wc = c.live().await;
    let g: UserGroup = a
        .post_json(
            &ug,
            &json!({"handle": "eng", "name": "Engineering", "member_ids": [b.user_id]}),
        )
        .await
        .expect(201)
        .typed();
    assert_eq!(g.member_ids, std::slice::from_ref(&b.user_id));
    assert!(has(
        &events_of(&quiet(&mut wc).await),
        "user_groups_changed"
    ));
    a.post_json(&ug, &json!({"handle": "eng", "name": "Dup"}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    for bad in ["here", "Has Space", ""] {
        a.post_json(&ug, &json!({"handle": bad, "name": "x"}))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    let list: Page<UserGroup> = c.get(&ug).await.expect(200).typed();
    assert_eq!(list.items.len(), 1);
    let one: UserGroup = c.get(&format!("{ug}/{}", g.id)).await.expect(200).typed();
    assert_eq!(one.handle, "eng");
    let general = a.conversation("general").await;
    a.post_inlines(&general.id, json!([{"type": "user_group", "id": g.id}]))
        .await;
    assert_eq!(b.conversation_by_id(&general.id).await.mentions, 1);
    assert_eq!(c.conversation_by_id(&general.id).await.mentions, 0);
    let g2: UserGroup = a
        .patch_json(
            &format!("{}/user-groups/{}", a.wpath(""), g.id),
            &json!({"name": "Engineers", "member_ids": [b.user_id, c.user_id]}),
        )
        .await
        .expect(200)
        .typed();
    assert_eq!((g2.name.as_str(), g2.member_ids.len()), ("Engineers", 2));
    let g3: UserGroup = a.delete_member(&g.id, &b.user_id).await.expect(200).typed();
    assert_eq!(g3.member_ids, std::slice::from_ref(&c.user_id));
    b.delete(&format!("{ug}/{}", g.id))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.delete(&format!("{ug}/{}", g.id)).await.expect(204);
    c.get(&format!("{ug}/{}", g.id))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

trait GroupMembers {
    async fn delete_member(&self, group: &str, user: &str) -> common::http::Resp;
}
impl GroupMembers for Client {
    async fn delete_member(&self, group: &str, user: &str) -> common::http::Resp {
        self.delete(&self.wpath(&format!("/user-groups/{group}/members/{user}")))
            .await
    }
}

#[tokio::test]
async fn deactivation_blocks_sign_in_and_shows_the_member_as_deleted() {
    let (srv, a, b, c) = trio().await;
    let (mut wb, mut wc) = (b.live().await, c.live().await);
    let path = |u: &str| a.wpath(&format!("/admin/members/{u}"));
    b.patch_json(&path(&c.user_id), &json!({"deactivated": true}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_json(&path(&a.user_id), &json!({"deactivated": true}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let m: Member = a
        .patch_json(&path(&c.user_id), &json!({"deactivated": true}))
        .await
        .expect(200)
        .typed();
    assert!(m.deleted);
    let eb = events_of(&quiet(&mut wb).await);
    assert!(
        member_events(&eb)
            .iter()
            .any(|m| m.id == c.user_id && m.deleted)
    );
    assert_eq!(wc.close_code().await, Some(4003));
    c.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert!(c.try_events(None, None).await.is_err());
    let list: Page<Member> = b
        .get(&b.wpath(&format!("/members?ids={}", c.user_id)))
        .await
        .expect(200)
        .typed();
    assert!(list.items[0].deleted);
    let found: Page<Member> = b
        .get(&b.wpath("/members?query=carol"))
        .await
        .expect(200)
        .typed();
    assert!(
        found.items.is_empty(),
        "the directory search skips deactivated people"
    );
    let m: Member = a
        .patch_json(&path(&c.user_id), &json!({"deactivated": false}))
        .await
        .expect(200)
        .typed();
    assert!(!m.deleted);
    c.get("/v1/session").await.expect(200);
    let _ = srv;
}

#[tokio::test]
async fn the_capabilities_of_this_stage_are_advertised() {
    let (_s, a, _b, _c) = trio().await;
    let caps = a.bootstrap().await.capabilities;
    for cap in [
        "open_direct",
        "groups",
        "member_lookup",
        "status",
        "presence",
        "presence_watch",
        "dnd",
        "user_groups",
    ] {
        assert!(caps.iter().any(|c| c == cap), "missing {cap}: {caps:?}");
    }
}

#[tokio::test]
async fn a_workspace_can_hide_email_addresses_from_non_admins() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let path = format!("/members/{}/profile", b.user_id);
    let email_of = |r: Value| r["email"].as_str().map(str::to_owned);
    assert!(email_of(c.wget(&path).await.expect(200).json()).is_some());
    assert_eq!(a.settings().await["hide_member_email"], false);
    a.patch_settings(&json!({ "hide_member_email": true }))
        .await
        .expect(200);
    assert_eq!(a.settings().await["hide_member_email"], true);
    assert!(email_of(c.wget(&path).await.expect(200).json()).is_none());
    // The member and admins still see it.
    assert!(email_of(b.wget(&path).await.expect(200).json()).is_some());
    assert!(email_of(a.wget(&path).await.expect(200).json()).is_some());
    a.patch_settings(&json!({ "hide_member_email": "yes" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.patch_settings(&json!({ "hide_member_email": false }))
        .await
        .expect(200);
    assert!(email_of(c.wget(&path).await.expect(200).json()).is_some());
}

#[tokio::test]
async fn admins_define_suggested_statuses() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    assert_eq!(b.settings().await["suggested_statuses"], json!([]));
    let list = json!([
        { "emoji": ":palm_tree:", "text": "On vacation", "expires_in_minutes": 1440 },
        { "emoji": ":spiral_calendar_pad:", "text": "In a meeting", "expires_in_minutes": 60 },
        { "emoji": ":house:", "text": "Working remotely" }
    ]);
    b.patch_settings(&json!({ "suggested_statuses": list }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_settings(&json!({ "suggested_statuses": list }))
        .await
        .expect(200);
    // Every member reads them with the settings, in order.
    assert_eq!(b.settings().await["suggested_statuses"], list);
    for bad in [
        json!("lunch"),
        json!([{ "emoji": ":x:" }]),
        json!([{ "emoji": ":x:", "text": "t".repeat(101) }]),
        json!([{ "emoji": ":x:", "text": "t", "expires_in_minutes": 0 }]),
        json!([{ "emoji": ":x:", "text": "t", "expires_in_minutes": 600_000 }]),
        json!(
            (0..21)
                .map(|n| json!({ "emoji": ":x:", "text": format!("s{n}") }))
                .collect::<Vec<_>>()
        ),
    ] {
        a.patch_settings(&json!({ "suggested_statuses": bad }))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    assert_eq!(b.settings().await["suggested_statuses"], list);
    a.patch_settings(&json!({ "suggested_statuses": [] }))
        .await
        .expect(200);
    assert_eq!(b.settings().await["suggested_statuses"], json!([]));
}

async fn prof(cl: &common::http::Client, id: &str) -> serde_json::Value {
    cl.get(&cl.wpath(&format!("/members/{id}/profile")))
        .await
        .expect(200)
        .json()
}

#[tokio::test]
async fn phone_is_validated_and_shown_to_self_admins_or_everyone_by_setting() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    b.patch_json("/v1/me/profile", &json!({"phone": "abc"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.patch_json("/v1/me/profile", &json!({"phone": "+34 600 123 456"}))
        .await
        .expect(200);
    assert_eq!(prof(&b, &b.user_id).await["phone"], "+34 600 123 456");
    assert_eq!(prof(&a, &b.user_id).await["phone"], "+34 600 123 456");
    assert!(prof(&c, &b.user_id).await["phone"].is_null());
    a.patch_settings(&json!({"show_phone": true}))
        .await
        .expect(200);
    assert_eq!(prof(&c, &b.user_id).await["phone"], "+34 600 123 456");
    b.patch_json("/v1/me/profile", &json!({"phone": null}))
        .await
        .expect(200);
    assert!(prof(&c, &b.user_id).await["phone"].is_null());
}

async fn found(c: &Client, q: &str) -> Vec<String> {
    ids(&c
        .get(&c.wpath(&format!("/members?{q}")))
        .await
        .expect(200)
        .json())
}

#[tokio::test]
async fn search_matches_title_and_custom_fields_and_filters_by_group_and_role() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.patch_settings(&json!({ "profile_fields": [{ "id": "team", "label": "Team" }] }))
        .await
        .expect(200);
    b.patch_json("/v1/me/profile", &json!({"title": "Quartermaster"}))
        .await
        .expect(200);
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": c.ws, "fields": {"team": "Zephyr crew"}}),
    )
    .await
    .expect(200);
    assert_eq!(found(&a, "query=quarter").await, vec![b.user_id.clone()]);
    assert_eq!(found(&a, "query=zephyr").await, vec![c.user_id.clone()]);
    assert_eq!(found(&a, "query=crew").await, vec![c.user_id.clone()]);
    // A field value change moves the match.
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": c.ws, "fields": {"team": null}}),
    )
    .await
    .expect(200);
    assert!(found(&a, "query=zephyr").await.is_empty());
    // Group and role filters.
    let g = a
        .post_json(
            &a.wpath("/user-groups"),
            &json!({"handle": "eng", "name": "Engineering", "member_ids": [b.user_id]}),
        )
        .await
        .expect(201)
        .json();
    let gid = g["id"].as_str().unwrap();
    assert_eq!(
        found(&a, &format!("group={gid}")).await,
        vec![b.user_id.clone()]
    );
    assert!(found(&a, "group=ug_unknown").await.is_empty());
    let admins = found(&a, "role=admin").await;
    assert!(!admins.contains(&b.user_id), "{admins:?}");
    assert!(found(&a, "role=owner").await.len() + admins.len() >= 1);
    assert!(found(&a, "role=member").await.contains(&b.user_id));
    // The filters combine with the text query.
    assert_eq!(
        found(&a, &format!("group={gid}&query=quarter")).await,
        vec![b.user_id.clone()]
    );
    assert!(
        found(&a, &format!("group={gid}&query=zzz"))
            .await
            .is_empty()
    );
    a.get(&a.wpath("/members?role=wizard"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn preferences_merge_validate_and_reach_other_devices() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    assert!(
        a.bootstrap()
            .await
            .capabilities
            .contains(&"user_preferences".to_owned())
    );
    let first = a.get("/v1/me/preferences").await.expect(200).json();
    assert_eq!(first["preferences"], json!({}));
    let (mut w1, mut wb) = (a.live().await, b.live().await);
    let put = a
        .patch_json(
            "/v1/me/preferences",
            &json!({"skin_tone": 3, "frequent_emoji": [":+1:", "\u{1F389}"], "x_sidebar_width": 280}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(put["preferences"]["skin_tone"], 3);
    let evs = events_of(&quiet(&mut w1).await);
    let ev = evs
        .iter()
        .map(ev_json)
        .find(|e| e["type"] == "preferences_changed")
        .expect("preferences_changed");
    assert_eq!(ev["preferences"]["x_sidebar_width"], 280);
    assert!(quiet(&mut wb).await.is_empty(), "other people hear nothing");
    // Merge: null removes a key, others stay.
    let m = a
        .patch_json("/v1/me/preferences", &json!({"skin_tone": null}))
        .await
        .expect(200)
        .json();
    assert!(m["preferences"].get("skin_tone").is_none());
    assert_eq!(m["preferences"]["x_sidebar_width"], 280);
    // The same change again sends nothing.
    let _ = quiet(&mut w1).await;
    a.patch_json("/v1/me/preferences", &json!({"x_sidebar_width": 280}))
        .await
        .expect(200);
    assert!(quiet(&mut w1).await.is_empty());
    // Per person.
    assert_eq!(
        b.get("/v1/me/preferences").await.expect(200).json()["preferences"],
        json!({})
    );
    // Validation.
    for bad in [
        json!({"skin_tone": 9}),
        json!({"skin_tone": "dark"}),
        json!({"frequent_emoji": ["abc"]}),
        json!({"frequent_emoji": vec![":+1:"; 60]}),
        json!({"Bad Key": 1}),
        json!({"": 1}),
        json!([1]),
    ] {
        a.patch_json("/v1/me/preferences", &bad)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    // Size cap on the whole document.
    a.patch_json("/v1/me/preferences", &json!({"x_blob": "z".repeat(20_000)}))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    let many: serde_json::Map<String, Value> =
        (0..120).map(|n| (format!("x_k{n}"), json!(1))).collect();
    a.patch_json("/v1/me/preferences", &Value::Object(many))
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // Nothing of the refused writes stayed.
    let now = a.get("/v1/me/preferences").await.expect(200).json();
    assert!(now["preferences"].get("x_blob").is_none());
}

#[tokio::test]
async fn pronunciation_is_part_of_the_profile() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    assert!(
        b.bootstrap()
            .await
            .capabilities
            .contains(&"name_pronunciation".to_owned())
    );
    let mine = b
        .patch_json("/v1/me/profile", &json!({"pronunciation": "  ZAH-vee-er "}))
        .await
        .expect(200)
        .json();
    assert_eq!(mine["pronunciation"], "ZAH-vee-er");
    let seen = a
        .get(&a.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect(200)
        .json();
    assert_eq!(seen["pronunciation"], "ZAH-vee-er");
    let mut wa = a.live().await;
    b.patch_json("/v1/me/profile", &json!({"pronunciation": "zah-VEE-er"}))
        .await
        .expect(200);
    assert!(has(&events_of(&quiet(&mut wa).await), "member_updated"));
    for bad in [
        json!({"pronunciation": "x".repeat(101)}),
        json!({"pronunciation": "a\nb"}),
    ] {
        b.patch_json("/v1/me/profile", &bad)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    b.patch_json("/v1/me/profile", &json!({"pronunciation": null}))
        .await
        .expect(200);
    assert!(
        a.get(&a.wpath(&format!("/members/{}/profile", b.user_id)))
            .await
            .json()
            .get("pronunciation")
            .is_none()
    );
}

#[tokio::test]
async fn pronunciation_survives_export_and_import() {
    if common::pg::sqlite_only("it drives the command line on the SQLite data directory") {
        return;
    }
    let srv = TestServer::start().await;
    let b = srv.client("bob").await;
    b.patch_json("/v1/me/profile", &json!({"pronunciation": "BAWB"}))
        .await
        .expect(200);
    let a = srv.client("alice").await;
    let started = a
        .post_json("/v1/admin/exports", &json!({"no_files": true}))
        .await;
    started.expect(202);
    let id = started.json()["id"].as_str().unwrap().to_owned();
    wait_export(&a, &format!("/v1/admin/exports/{id}")).await;
    let link = a
        .post_json(&format!("/v1/admin/exports/{id}/link"), &json!({}))
        .await
        .expect(200)
        .json();
    let dl = srv
        .stranger()
        .get(&link["url"].as_str().unwrap().replace(&srv.base, ""))
        .await;
    let text = String::from_utf8_lossy(&dl.body).into_owned();
    assert!(text.contains("\"pronunciation\":\"BAWB\""), "exported");
}

#[tokio::test]
async fn the_avatar_address_uses_the_first_workspace_by_id_on_a_tie() {
    if common::pg::sqlite_only("it edits the SQLite file") {
        return;
    }
    let srv = start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let labs_with_member = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Labs"}))
        .await
        .expect(201)
        .json();
    let lid = labs_with_member["id"].as_str().unwrap().to_owned();
    srv.storage()
        .add_workspace_member(&lid, &c.user_id, "member")
        .unwrap();
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute(
        "UPDATE memberships SET joined = 5 WHERE user = ?1",
        [&c.user_id],
    )
    .unwrap();
    db.execute(
        "UPDATE users SET avatar_file = 'f_x' WHERE id = ?1",
        [&c.user_id],
    )
    .unwrap();
    let first = if lid < a.ws {
        lid.clone()
    } else {
        a.ws.clone()
    };
    let me = c
        .patch_json("/v1/me/profile", &json!({"pronouns": "they"}))
        .await
        .expect(200)
        .json();
    let url = me["avatar_url"].as_str().unwrap_or_default();
    assert!(
        url.contains(&format!("/workspaces/{first}/")),
        "{url} main={} labs={lid}",
        a.ws
    );
}

#[tokio::test]
async fn a_token_with_the_email_scope_finds_a_member_by_exact_email() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let id = make_bot(&a, "finder").await;
    let with = bot_client(&srv, &a, &id, &["users_read", "users_email_read"]).await;
    let id2 = make_bot(&a, "blind").await;
    let without = bot_client(&srv, &a, &id2, &["users_read"]).await;

    for e in ["bob@example.org", "  BOB@Example.ORG "] {
        let r = with
            .wget(&format!("/members?email={}", e.trim().replace('@', "%40")))
            .await;
        r.expect(200);
        let items = r.json()["items"].as_array().unwrap().clone();
        assert_eq!(items.len(), 1, "{e}");
        assert_eq!(items[0]["id"], b.user_id.as_str());
    }
    // Exact: a prefix finds nothing.
    let r = with.wget("/members?email=bob%40example").await;
    r.expect(200);
    assert!(r.json()["items"].as_array().unwrap().is_empty());
    // Without the scope the call is refused, with the same answer whether or
    // not the address exists.
    for e in ["bob%40example.org", "nobody%40example.org"] {
        let r = without.wget(&format!("/members?email={e}")).await;
        r.expect_error(403, ErrorCode::Forbidden);
        assert_eq!(r.json()["error"]["detail"]["scope"], "users_email_read");
    }
}

#[tokio::test]
async fn people_find_by_email_by_the_visibility_rule_and_search_matches_email_only_if_visible() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let found = |r: common::http::Resp| -> Vec<String> {
        r.expect(200);
        r.json()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect()
    };
    // Visible by default.
    assert_eq!(
        found(b.wget("/members?email=alice%40example.org").await),
        vec![a.user_id.clone()]
    );
    assert_eq!(
        found(b.wget("/members?query=alice%40exam").await),
        vec![a.user_id.clone()]
    );
    // Hidden: people see nothing by email, an admin still does.
    a.patch_settings(&json!({ "hide_member_email": true }))
        .await
        .expect(200);
    assert!(found(b.wget("/members?email=alice%40example.org").await).is_empty());
    assert!(found(b.wget("/members?query=alice%40exam").await).is_empty());
    assert_eq!(
        found(a.wget("/members?email=bob%40example.org").await),
        vec![b.user_id.clone()]
    );
    // A token follows its scope: without it, search ignores email.
    let id = make_bot(&a, "reader").await;
    let plain = bot_client(&srv, &a, &id, &["users_read"]).await;
    let scoped = bot_client(&srv, &a, &id, &["users_read", "users_email_read"]).await;
    assert!(found(plain.wget("/members?query=bob%40exam").await).is_empty());
    assert_eq!(
        found(scoped.wget("/members?query=bob%40exam").await),
        vec![b.user_id.clone()]
    );
}

async fn uploaded(c: &Client, name: &str) -> String {
    let png = common::files_search::png(8, 8);
    let t: UploadTicket = c
        .create_file_resp(name, "image/png", png.len(), None)
        .await
        .expect(201)
        .typed();
    c.put_bytes(&t, png).await.expect(204);
    c.complete_resp(&t.file.id).await.expect(200);
    t.file.id
}

#[tokio::test]
async fn a_webhook_avatar_survives_cleanup_and_is_seen_by_readers() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let f = uploaded(&a, "hook.png").await;
    a.post_json(
        &a.wpath("/webhooks"),
        &json!({ "conversation": g.id, "name": "pic", "avatar_file": f }),
    )
    .await
    .expect(201);
    b.content_resp(&f, "", &[]).await.expect(200);
    let st = srv.storage();
    let fs = parla_server::store::files_of(&*st).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros() as u64;
    fs.cleanup_orphans(now + 25 * 3_600_000_000).unwrap();
    a.file_meta(&f).await.expect(200);
}

#[tokio::test]
async fn a_pending_file_is_not_an_avatar_and_an_avatar_is_seen_in_every_workspace() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let png = common::files_search::png(8, 8);
    let pending: UploadTicket = a
        .create_file_resp("p.png", "image/png", png.len(), None)
        .await
        .expect(201)
        .typed();
    a.patch_json("/v1/me/profile", &json!({ "avatar_file": pending.file.id }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // A second workspace with carol in it too.
    let labs_with_member = a
        .post_json("/v1/admin/workspaces", &json!({ "name": "Labs" }))
        .await
        .expect(201)
        .json();
    let labs_with_member = labs_with_member["id"].as_str().unwrap().to_owned();
    srv.storage()
        .add_workspace_member(&labs_with_member, &uid(&srv, "carol"), "member")
        .unwrap();
    let f = uploaded(&a, "me.png").await;
    a.patch_json("/v1/me/profile", &json!({ "avatar_file": f }))
        .await
        .expect(200);
    let c = srv.client("carol").await;
    c.on(&labs_with_member)
        .content_resp(&f, "", &[])
        .await
        .expect(200);
}

#[tokio::test]
async fn people_search_matches_only_fields_the_workspace_defines() {
    let srv = TestServer::start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    a.patch_settings(&json!({"profile_fields": [{"id": "team", "label": "Team"}]}))
        .await
        .expect(200);
    let labs_with_member = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Labs"}))
        .await
        .expect(201)
        .json();
    let labs_id = labs_with_member["id"].as_str().unwrap().to_owned();
    srv.storage()
        .add_workspace_member(&labs_id, &c.user_id, "member")
        .unwrap();
    a.on(&labs_id)
        .patch_settings(&json!({"profile_fields": [{"id": "badge", "label": "Badge"}]}))
        .await
        .expect(200);
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": c.ws, "fields": {"team": "zephyr crew"}}),
    )
    .await
    .expect(200);
    c.patch_json(
        "/v1/me/profile",
        &json!({"workspace": labs_id, "fields": {"badge": "walrus tusk"}}),
    )
    .await
    .expect(200);
    let found = |ws: &Client, q: &str| {
        let (ws, q) = (ws.clone(), q.to_owned());
        async move {
            ids(&ws
                .get(&ws.wpath(&format!("/members?query={q}")))
                .await
                .expect(200)
                .json())
        }
    };
    // The main workspace defines `team`, not `badge`.
    assert_eq!(found(&a, "zephyr").await, vec![c.user_id.clone()]);
    assert!(
        found(&a, "walrus").await.is_empty(),
        "a field of another workspace"
    );
    // Labs defines `badge`, not `team`.
    let labs_a = a.on(&labs_id);
    assert_eq!(found(&labs_a, "walrus").await, vec![c.user_id.clone()]);
    assert!(found(&labs_a, "zephyr").await.is_empty());
    // A field that is no longer defined stops matching.
    a.patch_settings(&json!({"profile_fields": []}))
        .await
        .expect(200);
    assert!(found(&a, "zephyr").await.is_empty(), "a deleted field");
}

/// A single-conversation guest of `conv`, signed in.
async fn guest_in(srv: &TestServer, a: &Client, conv: &str, handle: &str) -> Client {
    let inv = a
        .post_json(
            &a.wpath("/admin/invites"),
            &json!({"role": "guest", "guest_kind": "single", "conversations": [conv]}),
        )
        .await
        .expect(201)
        .json();
    let path = inv["url"]
        .as_str()
        .unwrap()
        .strip_prefix(&srv.base)
        .unwrap()
        .to_owned();
    let mut br = Browser::new(srv);
    let pg = br.get(&path).await;
    let email = format!("{handle}@example.com");
    let pg = br
        .post(
            &path,
            &[
                ("csrf", pg.csrf().as_str()),
                ("handle", handle),
                ("display_name", "Guest"),
                ("email", email.as_str()),
                ("password", "guest passphrase here"),
            ],
        )
        .await;
    assert_eq!(pg.status, 200, "{}", pg.body);
    sign_in(srv, handle, "guest passphrase here")
        .await
        .client(srv)
        .await
}

fn who_modal() -> Value {
    json!({ "title": "Plan", "callback": "plan", "fields": [
        { "name": "who", "label": "Who", "type": "person" } ] })
}

#[tokio::test]
async fn a_guest_picks_only_people_they_share_a_conversation_with() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let _ = &c;
    // Gus is a guest of one side channel with Alice; Bob is not in it.
    let side = a.create_channel("side", "channel", &[]).await;
    let c = guest_in(&srv, &a, &side.id, "gus").await;
    let (_, bot) = full_bot(&srv, &a, "planner", Some(&side.id)).await;
    bot.wpost("/commands", &json!({ "name": "plan", "description": "d" }))
        .await
        .expect(201);
    let mut bot_ev = bot.live().await;
    let mut user_ev = c.live().await;
    c.wpost(
        "/commands/plan/invoke",
        &json!({ "conversation": side.id, "text": "" }),
    )
    .await
    .expect(202);
    let inv = next_frame(&mut bot_ev, "command_invoked").await;
    let handle = inv["response"].as_str().unwrap().to_owned();
    bot.wpost(
        &format!("/responses/{handle}"),
        &json!({ "mode": "modal", "modal": who_modal() }),
    )
    .await
    .expect(200);
    let opened = next_frame(&mut user_ev, "form_opened").await;
    let url = format!("/forms/{}", opened["form"].as_str().unwrap());
    let r = c.wpost(&url, &json!({"values": {"who": b.user_id}})).await;
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
    c.wpost(&url, &json!({"values": {"who": a.user_id}}))
        .await
        .expect(202);
}

#[tokio::test]
async fn a_guest_picks_only_people_they_share_a_conversation_with_in_that_workspace() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let side = a.create_channel("side", "channel", &[]).await;
    let inv = a
        .post_json(
            &a.wpath("/admin/invites"),
            &json!({"role": "guest", "guest_kind": "single", "conversations": [side.id]}),
        )
        .await
        .expect(201)
        .json();
    let path = inv["url"]
        .as_str()
        .unwrap()
        .strip_prefix(&srv.base)
        .unwrap()
        .to_owned();
    let mut br = Browser::new(&srv);
    let pg = br.get(&path).await;
    let pg = br
        .post(
            &path,
            &[
                ("csrf", pg.csrf().as_str()),
                ("handle", "gus"),
                ("display_name", "Gus"),
                ("email", "gus@example.com"),
                ("password", "guest passphrase here"),
            ],
        )
        .await;
    assert_eq!(pg.status, 200, "{}", pg.body);
    let gus = sign_in(&srv, "gus", "guest passphrase here")
        .await
        .client(&srv)
        .await;
    // Gus and Bob meet only in a channel of another workspace.
    let labs_with_member = a
        .post_json("/v1/admin/workspaces", &json!({"name": "Labs"}))
        .await
        .expect(201)
        .json();
    let lid = labs_with_member["id"].as_str().unwrap().to_owned();
    for (u, role) in [(&b.user_id, "member"), (&gus.user_id, "guest")] {
        srv.storage().add_workspace_member(&lid, u, role).unwrap();
    }
    let lab = a
        .on(&lid)
        .create_channel("lab", "channel", &[&b.user_id, &gus.user_id])
        .await;
    let _ = lab;
    let (_, bot) = full_bot(&srv, &a, "planner", Some(&side.id)).await;
    bot.wpost("/commands", &json!({ "name": "plan", "description": "d" }))
        .await
        .expect(201);
    let mut bot_ev = bot.live().await;
    let mut user_ev = gus.live().await;
    gus.wpost(
        "/commands/plan/invoke",
        &json!({ "conversation": side.id, "text": "" }),
    )
    .await
    .expect(202);
    let inv = next_frame(&mut bot_ev, "command_invoked").await;
    let handle = inv["response"].as_str().unwrap().to_owned();
    bot.wpost(
        &format!("/responses/{handle}"),
        &json!({ "mode": "modal", "modal": json!({ "title": "Plan", "callback": "plan", "fields": [
            { "name": "who", "label": "Who", "type": "person" } ] }) }),
    )
    .await
    .expect(200);
    let opened = next_frame(&mut user_ev, "form_opened").await;
    let url = format!("/forms/{}", opened["form"].as_str().unwrap());
    let r = gus
        .wpost(&url, &json!({"values": {"who": b.user_id}}))
        .await;
    assert_eq!(r.status, 400, "{}", String::from_utf8_lossy(&r.body));
}

#[tokio::test]
async fn a_guest_sees_only_people_they_share_a_conversation_with_in_that_workspace() {
    if common::pg::sqlite_only("it edits the SQLite file to make Carol share nothing") {
        return;
    }
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let labs_with_member = labs_with_member(&srv, &a, &c).await;
    srv.storage()
        .add_workspace_member(&labs_with_member.ws, &b.user_id, "member")
        .unwrap();
    // Carol is a guest of the main workspace and shares a channel with Bob
    // only in Labs.
    a.patch_member(&c.user_id, &json!({ "role": "guest" }))
        .await
        .expect(200);
    // In the main workspace she shares nothing with Bob.
    sql_exec(
        &srv,
        &format!(
            "DELETE FROM conversation_members WHERE user = '{}'",
            c.user_id
        ),
    );
    let bl = b.on(&labs_with_member.ws);
    bl.create_channel("side", "private", &[&c.user_id]).await;
    c.get(&c.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let dir = c.get(&c.wpath("/members")).await.expect(200).json();
    let ids: Vec<&str> = dir["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(!ids.contains(&b.user_id.as_str()), "{ids:?}");
}
