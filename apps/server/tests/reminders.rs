//! Reminders (P 9.4, spec 5.6): create for oneself and for others, list,
//! complete, snooze, delete, firing as an event, recurrence in the user's time
//! zone.

use crate::common;

use common::convs_people::{SEC, T0, clock, events_of, has, poll, quiet, types};
use common::http::{Client, TestServer};
use common::ids;
use common::kept::{count, ev_json, texts};
use parla_protocol::ErrorCode;
use parla_server::store::ManualClock;
use serde_json::json;

const DAY: u64 = 86_400 * SEC;

fn us(date: &str) -> u64 {
    // "2027-03-27T08:00:00Z"
    jiff::Timestamp::strptime("%Y-%m-%dT%H:%M:%S%z", format!("{date}+0000"))
        .unwrap()
        .as_microsecond() as u64
}

#[tokio::test]
async fn fires_once_to_the_user_only_and_stays_until_completed() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let r = a
        .remind_new(&json!({"text": "stand up", "at": T0 + 120 * SEC}))
        .await
        .expect(201)
        .json();
    assert_eq!(
        (r["text"].as_str(), r["complete"].as_bool()),
        (Some("stand up"), Some(false))
    );
    assert_eq!(r["user"], a.user_id);
    assert_eq!(r["creator"], a.user_id);
    assert!(r["recurrence"].is_null());
    let id = r["id"].as_str().unwrap().to_owned();
    assert_eq!(
        count(&events_of(&quiet(&mut wa).await), "reminders_changed"),
        1
    );
    assert!(quiet(&mut wb).await.is_empty());
    assert!(b.remind_list().await.is_empty());
    srv.advance(&clk, 119);
    assert!(quiet(&mut wa).await.is_empty());
    srv.advance(&clk, 2);
    let evs = events_of(&quiet(&mut wa).await);
    let due: Vec<_> = evs
        .iter()
        .filter(|e| ev_json(e)["type"] == "reminder_due")
        .collect();
    assert_eq!(due.len(), 1, "{:?}", types(&evs));
    assert_eq!(ev_json(due[0])["reminder"]["id"], id);
    assert!(quiet(&mut wb).await.is_empty(), "bob hears nothing");
    // A one-off reminder stays listed, not complete, and does not fire again.
    srv.advance(&clk, 3 * 3600);
    assert!(!has(&events_of(&quiet(&mut wa).await), "reminder_due"));
    assert_eq!(a.remind_list().await[0]["complete"], false);
    // Complete, idempotently; it leaves no trace of firing again.
    a.post_json(&a.wpath(&format!("/reminders/{id}/complete")), &json!({}))
        .await
        .expect(200);
    assert_eq!(a.remind_list().await[0]["complete"], true);
    assert!(has(&events_of(&quiet(&mut wa).await), "reminders_changed"));
    a.post_json(&a.wpath(&format!("/reminders/{id}/complete")), &json!({}))
        .await
        .expect(200);
    b.post_json(&b.wpath(&format!("/reminders/{id}/complete")), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    b.delete(&b.wpath(&format!("/reminders/{id}")))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.delete(&a.wpath(&format!("/reminders/{id}")))
        .await
        .expect(204);
    assert!(a.remind_list().await.is_empty());
    a.delete(&a.wpath(&format!("/reminders/{id}")))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn validation_message_reference_and_idempotency() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "look at this").await;
    for body in [
        json!({"text": "x", "at": T0 - SEC}),
        json!({"text": "", "at": T0 + 60 * SEC}),
        json!({"text": "x".repeat(1001), "at": T0 + 60 * SEC}),
        json!({"text": "x", "at": T0 + 60 * SEC, "recurrence": "hourly"}),
        json!({"text": "x", "at": T0 + 60 * SEC, "message": {"conversation": g.id, "ts": 1}}),
    ] {
        let r = a.remind_new(&body).await;
        assert!(r.status == 400 || r.status == 404, "{body}: {}", r.status);
    }
    // Reminders for others are covered below; a stranger is unknown.
    a.remind_new(&json!({"text": "x", "at": T0 + 60 * SEC, "user": "u_nobody"}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let ok = a
        .remind_new(&json!({"text": "x", "at": T0 + 60 * SEC, "user": a.user_id, "message": {"conversation": g.id, "ts": m.ts}}))
        .await
        .expect(201)
        .json();
    assert_eq!(ok["message"]["ts"], m.ts);
    // A message the user cannot read cannot be referenced.
    let sec = a.create_channel("hidden", "private", &[]).await;
    let sm = a.post(&sec.id, "secret").await;
    b.remind_new(&json!({"text": "x", "at": T0 + 60 * SEC, "message": {"conversation": sec.id, "ts": sm.ts}}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let body = json!({"text": "once", "at": T0 + 90 * SEC, "idempotency_key": "r1"});
    let first = a.remind_new(&body).await.expect(201).json();
    assert_eq!(a.remind_new(&body).await.json()["id"], first["id"]);
    assert_eq!(a.remind_list().await.len(), 2);
}

#[tokio::test]
async fn snooze_moves_the_time_and_rearms() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let mut wa = a.live().await;
    let r = a
        .remind_new(&json!({"text": "tea", "at": T0 + 60 * SEC}))
        .await
        .expect(201)
        .json();
    let id = r["id"].as_str().unwrap();
    srv.advance(&clk, 61);
    assert!(has(&events_of(&quiet(&mut wa).await), "reminder_due"));
    let s = a
        .post_json(
            &a.wpath(&format!("/reminders/{id}/snooze")),
            &json!({"at": T0 + 61 * SEC + 600 * SEC}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(s["at"], T0 + 661 * SEC);
    assert_eq!(s["complete"], false);
    a.post_json(
        &a.wpath(&format!("/reminders/{id}/snooze")),
        &json!({"at": T0}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let _ = quiet(&mut wa).await;
    srv.advance(&clk, 500);
    assert!(!has(&events_of(&quiet(&mut wa).await), "reminder_due"));
    srv.advance(&clk, 120);
    assert_eq!(count(&events_of(&quiet(&mut wa).await), "reminder_due"), 1);
}

#[tokio::test]
async fn recurrence_daily_weekdays_weekly_monthly_in_the_users_zone() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let mut wa = a.live().await;
    // T0 is Friday 2026-11-20 12:00 UTC.
    let weekdays = a
        .remind_new(&json!({"text": "wd", "at": T0 + 60 * SEC, "recurrence": "weekdays"}))
        .await
        .expect(201)
        .json();
    let weekly = a
        .remind_new(&json!({"text": "wk", "at": T0 + 60 * SEC, "recurrence": "weekly"}))
        .await
        .expect(201)
        .json();
    let monthly = a
        .remind_new(&json!({"text": "mo", "at": T0 + 60 * SEC, "recurrence": "monthly"}))
        .await
        .expect(201)
        .json();
    let daily = a
        .remind_new(&json!({"text": "da", "at": T0 + 60 * SEC, "recurrence": "daily"}))
        .await
        .expect(201)
        .json();
    assert_eq!(daily["recurrence"], "daily");
    srv.advance(&clk, 61);
    let _ = quiet(&mut wa).await;
    let find = |list: &Vec<serde_json::Value>, t: &str| {
        list.iter().find(|r| r["text"] == t).unwrap().clone()
    };
    let list = a.remind_list().await;
    // Friday 12:00 -> Monday for weekdays, +1 day, +7 days, +1 month.
    assert_eq!(find(&list, "wd")["at"], T0 + 60 * SEC + 3 * DAY);
    assert_eq!(find(&list, "da")["at"], T0 + 60 * SEC + DAY);
    assert_eq!(find(&list, "wk")["at"], T0 + 60 * SEC + 7 * DAY);
    assert_eq!(find(&list, "mo")["at"], us("2026-12-20T12:01:00"));
    assert_eq!(find(&list, "mo")["complete"], false);
    let _ = (weekdays, weekly, monthly);
}

#[tokio::test]
async fn recurrence_follows_the_wall_clock_across_a_time_change() {
    // 2027-03-27 is the Saturday before the clocks change in Madrid.
    let start = us("2027-03-26T12:00:00");
    let clk = std::sync::Arc::new(ManualClock::new(start));
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    a.patch_json("/v1/me/profile", &json!({"tz": "Europe/Madrid"}))
        .await
        .expect(200);
    let first = us("2027-03-27T08:00:00"); // 09:00 in Madrid
    let mut wa = a.live().await;
    a.remind_new(&json!({"text": "nine", "at": first, "recurrence": "daily"}))
        .await
        .expect(201);
    srv.advance_to(&clk, first + SEC);
    let _ = quiet(&mut wa).await;
    // The next one is 09:00 in Madrid on the 28th, now summer time: 07:00 UTC.
    assert_eq!(a.remind_list().await[0]["at"], us("2027-03-28T07:00:00"));
    srv.advance_to(&clk, us("2027-03-28T07:00:01"));
    let _ = quiet(&mut wa).await;
    assert_eq!(a.remind_list().await[0]["at"], us("2027-03-29T07:00:00"));
}

#[tokio::test]
async fn a_long_gap_fires_once_and_resumes_the_series() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let mut wa = a.live().await;
    a.remind_new(&json!({"text": "da", "at": T0 + 60 * SEC, "recurrence": "daily"}))
        .await
        .expect(201);
    let _ = quiet(&mut wa).await;
    srv.advance(&clk, 10 * 86_400);
    let evs = events_of(&quiet(&mut wa).await);
    assert_eq!(
        count(&evs, "reminder_due"),
        1,
        "no storm of missed occurrences"
    );
    let at = a.remind_list().await[0]["at"].as_u64().unwrap();
    assert!(at > T0 + 10 * DAY && at <= T0 + 11 * DAY + 60 * SEC, "{at}");
}

async fn guest_carol(srv: &TestServer) -> Client {
    let c = srv.client("carol").await;
    srv.storage()
        .add_workspace_member(&c.ws, &c.user_id, "guest")
        .unwrap();
    c
}

#[tokio::test]
async fn reminder_for_another_member_reaches_only_them() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let r = a
        .remind_new(&json!({"text": "sign the form", "at": T0 + 60 * SEC, "user": b.user_id}))
        .await
        .expect(201)
        .json();
    assert_eq!(
        (r["creator"].as_str(), r["user"].as_str()),
        (Some(a.user_id.as_str()), Some(b.user_id.as_str()))
    );
    let id = r["id"].as_str().unwrap().to_owned();
    // Bob sees it in his list; Alice does not, in her own list.
    assert_eq!(b.remind_list().await[0]["id"], id);
    assert!(a.remind_list().await.is_empty());
    assert!(has(&events_of(&quiet(&mut wb).await), "reminders_changed"));
    srv.advance(&clk, 61);
    let evs = events_of(&quiet(&mut wb).await);
    assert_eq!(count(&evs, "reminder_due"), 1);
    assert!(!has(&events_of(&quiet(&mut wa).await), "reminder_due"));
    // The target dismisses it; the setter cannot complete or snooze it.
    a.post_json(&a.wpath(&format!("/reminders/{id}/complete")), &json!({}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.post_json(
        &a.wpath(&format!("/reminders/{id}/snooze")),
        &json!({"at": T0 + 9000 * SEC}),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    b.post_json(&b.wpath(&format!("/reminders/{id}/complete")), &json!({}))
        .await
        .expect(200);
}

#[tokio::test]
async fn setter_lists_and_deletes_what_they_set() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let mine = a
        .remind_new(&json!({"text": "mine", "at": T0 + 60 * SEC}))
        .await
        .expect(201)
        .json();
    let theirs = a
        .remind_new(&json!({"text": "theirs", "at": T0 + 70 * SEC, "user": b.user_id}))
        .await
        .expect(201)
        .json();
    let set = a
        .get(&a.wpath("/reminders?set=by_me"))
        .await
        .expect(200)
        .json();
    assert_eq!(ids(&set), vec![theirs["id"].as_str().unwrap().to_owned()]);
    assert!(
        b.get(&b.wpath("/reminders?set=by_me"))
            .await
            .expect(200)
            .json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let tid = theirs["id"].as_str().unwrap();
    // A stranger to the reminder cannot delete it; the setter can.
    let c = srv.client("carol").await;
    c.delete(&c.wpath(&format!("/reminders/{tid}")))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.delete(&a.wpath(&format!("/reminders/{tid}")))
        .await
        .expect(204);
    assert!(b.remind_list().await.is_empty());
    assert_eq!(a.remind_list().await[0]["id"], mine["id"]);
}

#[tokio::test]
async fn guests_remind_only_themselves_and_targets_must_be_members() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let c = guest_carol(&srv).await;
    c.remind_new(&json!({"text": "x", "at": T0 + 60 * SEC, "user": b.user_id}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.remind_new(&json!({"text": "x", "at": T0 + 60 * SEC, "user": c.user_id}))
        .await
        .expect(201);
    // A guest can still be the target of a member.
    a.remind_new(&json!({"text": "hi", "at": T0 + 60 * SEC, "user": c.user_id}))
        .await
        .expect(201);
    a.remind_new(&json!({"text": "x", "at": T0 + 60 * SEC, "user": "u_nobody"}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Both a person and a channel is a malformed request.
    let g = a.conversation("general").await;
    a.remind_new(
        &json!({"text": "x", "at": T0 + 60 * SEC, "user": b.user_id, "conversation": g.id}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn channel_reminder_posts_a_system_message_and_obeys_posting_rights() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a.create_channel("standup", "channel", &[&b.user_id]).await;
    let mut wa = a.live().await;
    let r = b
        .remind_new(&json!({"text": "standup now", "at": T0 + 60 * SEC, "conversation": ch.id}))
        .await
        .expect(201)
        .json();
    assert_eq!(r["conversation"], ch.id);
    assert_eq!(r["user"], b.user_id);
    srv.advance(&clk, 61);
    assert!(has(&events_of(&quiet(&mut wa).await), "message_posted"));
    let m = a.history(&ch.id, "").await;
    let last = m.messages.last().unwrap();
    assert_eq!(last.author, None);
    assert!(last.text.contains("standup now"), "{}", last.text);
    // Announcement channel: bob lacks posting rights.
    a.patch_conv(&ch.id, &json!({"posting": "admins"}))
        .await
        .expect(200);
    b.remind_new(&json!({"text": "x", "at": T0 + 600 * SEC, "conversation": ch.id}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // A private channel bob is not in does not exist for him.
    let sec = a.create_channel("hidden", "private", &[]).await;
    b.remind_new(&json!({"text": "x", "at": T0 + 600 * SEC, "conversation": sec.id}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Guests cannot remind a channel.
    let c = guest_carol(&srv).await;
    let g = a.conversation("general").await;
    c.remind_new(&json!({"text": "x", "at": T0 + 600 * SEC, "conversation": g.id}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let _ = texts;
}

#[tokio::test]
async fn reminders_for_others_are_rate_limited() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let mut limited = 0;
    for n in 0..40 {
        let r = a
            .remind_new(&json!({"text": format!("r{n}"), "at": T0 + 600 * SEC, "user": b.user_id}))
            .await;
        if r.status == 429 {
            limited += 1;
        } else {
            r.expect(201);
        }
    }
    assert!(limited > 0);
    let _ = ev_json;
}

#[tokio::test]
async fn reminders_do_not_outlive_their_setter_or_their_channel() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let ch = a.create_channel("standup", "channel", &[&b.user_id]).await;
    let mut wc = c.live().await;
    // Bob sets one for Carol and one for the channel, then is deactivated.
    b.remind_new(&json!({"text": "for carol", "at": T0 + 60 * SEC, "user": c.user_id}))
        .await
        .expect(201);
    b.remind_new(&json!({"text": "for channel", "at": T0 + 60 * SEC, "conversation": ch.id}))
        .await
        .expect(201);
    a.patch_member(&b.user_id, &json!({"deactivated": true}))
        .await
        .expect(200);
    let _ = quiet(&mut wc).await;
    srv.advance(&clk, 61);
    // The due reminders are processed by the job; wait for it rather than for
    // a quiet window that a loaded machine can outlast.
    poll("the dropped reminders", || async {
        c.remind_list().await.is_empty().then_some(())
    })
    .await;
    assert!(!has(&events_of(&quiet(&mut wc).await), "reminder_due"));
    let last = a.history(&ch.id, "").await;
    assert!(
        last.messages
            .iter()
            .all(|m| !m.text.contains("for channel")),
        "nothing posted for a deactivated setter"
    );
    // A recurring channel reminder goes with its channel.
    let ch2 = a.create_channel("weekly", "channel", &[&c.user_id]).await;
    c.remind_new(
        &json!({"text": "weekly", "at": T0 + 3600 * SEC, "recurrence": "daily",
                         "conversation": ch2.id}),
    )
    .await
    .expect(201);
    assert_eq!(c.remind_list().await.len(), 1);
    a.delete(&a.wpath(&format!("/conversations/{}", ch2.id)))
        .await
        .expect(204);
    assert!(c.remind_list().await.is_empty(), "deleted with the channel");
}

#[tokio::test]
async fn a_reminder_for_someone_never_points_at_what_they_cannot_read() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let secret = a.create_channel("war-room", "private", &[]).await;
    let m = a.post(&secret.id, "plans").await;
    let msg = json!({"conversation": secret.id, "ts": m.ts});
    b.remind_new(&json!({"text": "x", "at": T0 + 60 * SEC, "message": msg}))
        .await
        .expect_error(404, parla_protocol::ErrorCode::NotFound);
    // For herself, Alice may.
    a.remind_new(&json!({"text": "x", "at": T0 + 60 * SEC, "message": msg}))
        .await
        .expect(201);
    // For Bob, who cannot read it, she may not.
    a.remind_new(&json!({"text": "x", "at": T0 + 60 * SEC, "message": msg, "user": b.user_id}))
        .await
        .expect_error(404, parla_protocol::ErrorCode::NotFound);
}

#[tokio::test]
async fn a_channel_reminder_needs_a_channel() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let dm = a.direct(&[&b.user_id]).await.expect(200).json();
    a.remind_new(&json!({"text": "x", "at": T0 + 60 * SEC,
                         "conversation": dm["id"].as_str().unwrap()}))
        .await
        .expect_error(400, parla_protocol::ErrorCode::InvalidRequest);
    let private = a.create_channel("quiet", "private", &[]).await;
    a.remind_new(&json!({"text": "x", "at": T0 + 60 * SEC, "conversation": private.id}))
        .await
        .expect(201);
}
