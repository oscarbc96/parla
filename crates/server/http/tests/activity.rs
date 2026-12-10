//! Activity view and account notification settings (protocol 9.60.1,
//! 9.60.2): the items it lists, reminders as items, and marking items read.

use test_support as common;

use common::adm::uid;
use common::auth::*;
use common::auto::{of_kind, quiet_jsons};
use common::convs_people::{SEC, T0, clock, events_of, quiet};
use common::db::{sql_exec, sql_text};
use common::feat::of_json;
use common::http::{TestServer, text_inline, user_inline};
use common::waits::until_items;
use protocol::ErrorCode;
use serde_json::json;

#[tokio::test]
async fn mentions_replies_reactions_keywords_and_invites_make_items() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let mut wb = b.live().await;
    b.wput("/prefs/keywords", &json!({"keywords": ["deploy"]}))
        .await
        .expect(200);
    a.post_inlines(&g.id, json!([text_inline("hi "), user_inline(&b.user_id)]))
        .await;
    a.post(&g.id, "time to deploy now").await;
    let root = b.post(&g.id, "my thread").await;
    b.follow(&g.id, root.ts).await.expect_success();
    a.reply(&g.id, root.ts, "a reply").await;
    a.react(&g.id, root.ts, ":tada:").await.expect(204);
    let priv_ch = a.create_channel("hush", "private", &[]).await;
    a.wpost(
        &format!("/conversations/{}/members", priv_ch.id),
        &json!({"user_ids": [b.user_id]}),
    )
    .await
    .expect_success();
    let types = b.activity_types().await;
    for t in ["mention", "keyword", "thread_reply", "reaction", "invite"] {
        assert!(types.contains(&t.to_owned()), "{t} in {types:?}");
    }
    assert_eq!(types[0], "invite", "newest first: {types:?}");
    let evs = events_of(&quiet(&mut wb).await);
    assert!(!of_json(&evs, "activity_added").is_empty());
    // The author has nothing.
    assert!(a.activity_types().await.iter().all(|t| t != "mention"));
    let page = b.activity("types=mention,keyword").await;
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert!(page["items"][0]["message"]["ts"].as_u64().unwrap() > 0);
    b.wget("/activity?types=bogus")
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn read_state_is_marked_per_item_or_all_and_reported() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    for _ in 0..3 {
        a.post_inlines(&g.id, json!([user_inline(&b.user_id)]))
            .await;
    }
    let page = b.activity("").await;
    assert_eq!(page["unread"], 3);
    let first = page["items"][0]["id"].as_str().unwrap().to_owned();
    let mut wb = b.live().await;
    let r = b
        .wpost("/activity/read", &json!({ "ids": [first] }))
        .await
        .expect(200)
        .json();
    assert_eq!(r["unread"], 2);
    assert!(!of_json(&events_of(&quiet(&mut wb).await), "activity_read").is_empty());
    assert_eq!(
        b.activity("unread=true").await["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let r = b
        .wpost("/activity/read", &json!({ "all": true }))
        .await
        .expect(200)
        .json();
    assert_eq!(r["unread"], 0);
    // Paging.
    let p = b.activity("limit=2").await;
    assert_eq!(p["items"].as_array().unwrap().len(), 2);
    let cur = p["next_cursor"].as_str().unwrap();
    assert_eq!(
        b.activity(&format!("cursor={cur}")).await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn items_vanish_when_access_is_lost_and_other_users_never_see_them() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let p = a.create_channel("hush", "private", &[&b.user_id]).await;
    a.post_inlines(&p.id, json!([user_inline(&b.user_id)]))
        .await;
    assert_eq!(b.activity("").await["unread"], 1);
    b.wpost(&format!("/conversations/{}/leave", p.id), &json!({}))
        .await
        .expect_success();
    let page = b.activity("").await;
    assert!(page["items"].as_array().unwrap().is_empty(), "{page}");
    assert_eq!(page["unread"], 0);
    assert!(a.activity("").await["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn account_settings_default_validate_merge_and_change_the_activity() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let s = b
        .get("/v1/me/notification-settings")
        .await
        .expect(200)
        .json();
    assert_eq!(s["level"], "mentions");
    assert_eq!(s["thread_replies"], true);
    let mut wb = b.live().await;
    let s = b
        .put_json(
            "/v1/me/notification-settings",
            &json!({"level": "all", "mobile": "none", "thread_replies": false, "sound": {"name": "x"}}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(
        (s["level"].as_str(), s["mobile"].as_str()),
        (Some("all"), Some("none"))
    );
    assert!(
        !of_json(
            &events_of(&quiet(&mut wb).await),
            "notification_settings_changed"
        )
        .is_empty()
    );
    for bad in [
        json!({"level": "loud"}),
        json!({"thread_replies": "yes"}),
        json!({"schedule": {"start": "9", "end": "10", "days": ["mon"]}}),
        json!({"nope": 1}),
    ] {
        b.put_json("/v1/me/notification-settings", &bad)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    // Thread replies off: a followed thread makes no item.
    let g = a.conversation("general").await;
    let root = b.post(&g.id, "thread").await;
    b.follow(&g.id, root.ts).await.expect_success();
    a.reply(&g.id, root.ts, "reply").await;
    assert!(b.activity_types().await.is_empty());
}

#[tokio::test]
async fn a_missed_call_is_an_activity_item() {
    use common::convs_people::clock;
    use common::feat::with_media;
    let clk = clock();
    let srv = TestServer::start_with_clock(clk.clone(), with_media()).await;
    srv.state.start_background();
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let dm = a.dm_with(&b).await;
    a.call_start(&dm, &json!({})).await.expect_success();
    srv.advance(&clk, 40);
    let mut seen = vec![];
    for _ in 0..40 {
        seen = b.activity_types().await;
        if seen.contains(&"missed_call".to_owned()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(seen.contains(&"missed_call".to_owned()), "{seen:?}");
}

#[tokio::test]
async fn a_personal_reminder_is_an_unread_activity_item_for_an_offline_person() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.remind_new(&json!({"text": "stand up", "at": T0 + 120 * SEC}))
        .await
        .expect(201);
    // Alice has no socket when it fires.
    srv.advance(&clk, 121);
    let v = until_items(&a, "reminder_due", 1).await;
    let item = &v[0];
    assert_eq!(item["read"], false);
    assert_eq!(item["reminder"]["text"], "stand up");
    assert!(item["reminder"]["id"].as_str().is_some());
    assert_eq!(a.activity("").await["unread"], 1, "counts as unread");
    assert_eq!(b.activity("").await["unread"], 0, "only the person");
    a.wpost("/activity/read", &json!({"all": true}))
        .await
        .expect(200);
    assert_eq!(a.activity("").await["unread"], 0);
    assert_eq!(
        a.activity("types=reminder_due").await["items"][0]["read"],
        true
    );
}

#[tokio::test]
async fn a_reminder_set_for_someone_reaches_them_and_a_channel_reminder_adds_no_item() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    a.remind_new(&json!({"text": "review", "at": T0 + 60 * SEC, "user": b.user_id}))
        .await
        .expect(201);
    a.remind_new(&json!({"text": "to the room", "at": T0 + 60 * SEC, "conversation": g.id}))
        .await
        .expect(201);
    srv.advance(&clk, 61);
    let v = until_items(&b, "reminder_due", 1).await;
    assert_eq!(v[0]["reminder"]["text"], "review");
    assert_eq!(v[0]["actor"], a.user_id.as_str());
    assert!(
        a.activity("types=reminder_due").await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        b.activity("types=reminder_due").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_live_socket_hears_activity_added() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let mut wa = a.live().await;
    a.remind_new(&json!({"text": "now", "at": T0 + 30 * SEC}))
        .await
        .expect(201);
    let _ = quiet(&mut wa).await;
    srv.advance(&clk, 31);
    let evs = common::convs_people::events_of(&quiet(&mut wa).await);
    assert!(
        common::convs_people::has(&evs, "activity_added"),
        "{:?}",
        common::convs_people::types(&evs)
    );
}

#[tokio::test]
async fn marking_activity_read_names_at_most_500_ids() {
    if common::pg::sqlite_only("it seeds rows through the SQLite file") {
        return;
    }
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let ws = sql_text(&srv, "SELECT id FROM workspaces LIMIT 1");
    let me = uid(&srv, "alice");
    sql_exec(
        &srv,
        &format!(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 520)
             INSERT INTO activity (id, workspace, user, type, conversation, ts, created)
             SELECT 'act_seed' || i, '{ws}', '{me}', 'invite', '{}', 0, {T0} FROM n",
            g.id
        ),
    );
    let ids: Vec<String> = (1..=520).map(|i| format!("act_seed{i}")).collect();
    let mut ev = a.live().await;
    let r = a.wpost("/activity/read", &json!({ "ids": ids })).await;
    r.expect(200);
    // Only the first 500 were marked.
    assert_eq!(r.json()["unread"], 20);
    let frames = quiet_jsons(&mut ev).await;
    let read = of_kind(&frames, "activity_read");
    assert_eq!(read.len(), 1);
    assert_eq!(read[0]["ids"].as_array().unwrap().len(), 500);
}
