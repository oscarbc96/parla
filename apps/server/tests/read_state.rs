//! Read markers, counts, bounded bootstrap and notification prefs (P 8.5,
//! 8.6), and who has seen a message.

use crate::common;

use common::auth::start;
use common::convs_people::{clock, events_of, has, of, quiet};
use common::http::{Client, TestServer, of_type, user_inline};
use common::{new_user, open_opts};
use parla_protocol::{
    ConversationKind, CreateConversation, ErrorCode, Event, NotifyLevel, PostMessage,
};
use parla_server::store::{ManualClock, SqliteStorage, Storage, statements_on_this_thread};
use serde_json::json;
use std::sync::Arc;
use std::time::Instant;

#[tokio::test]
async fn markers_move_both_ways_and_tell_only_the_users_own_sockets() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let m1 = a.post(&g.id, "one").await;
    let m2 = a.post(&g.id, "two").await;
    let (mut b1, mut b2, mut wa) = (
        b.events(None, None).await,
        b.events(None, None).await,
        a.events(None, None).await,
    );
    b1.hello().await;
    b2.hello().await;
    wa.hello().await;

    let before = b.conversation_by_id(&g.id).await;
    assert!(before.unread);
    b.mark_read(&g.id, m2.ts).await.expect(204);
    let c = b.conversation_by_id(&g.id).await;
    assert_eq!((c.last_read, c.unread), (Some(m2.ts), false));
    // Backwards: mark unread.
    b.mark_read(&g.id, m1.ts).await.expect(204);
    let c = b.conversation_by_id(&g.id).await;
    assert_eq!((c.last_read, c.unread), (Some(m1.ts), true));
    b.mark_read(&g.id, 0).await.expect(204);
    assert_eq!(b.conversation_by_id(&g.id).await.last_read, Some(0));

    for w in [&mut b1, &mut b2] {
        let evs = w.settle().await;
        let markers = of_type(&evs, "read_marker");
        assert_eq!(markers.len(), 3);
        assert_eq!(
            markers[0],
            &Event::ReadMarker {
                conversation: g.id.clone(),
                ts: m2.ts,
                unread: false,
                mentions: 0
            }
        );
        // Frames are the state at delivery time; the last one is the final marker.
        assert!(matches!(
            markers[2],
            Event::ReadMarker {
                ts: 0,
                unread: true,
                ..
            }
        ));
    }
    assert!(
        of_type(&wa.settle().await, "read_marker").is_empty(),
        "alice hears nothing"
    );
}

#[tokio::test]
async fn markers_are_clamped_validated_and_need_membership() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "one").await;
    // A marker in the future would swallow messages not posted yet.
    b.mark_read(&g.id, u64::MAX >> 12).await.expect(204);
    let cv = b.conversation_by_id(&g.id).await;
    assert_eq!(cv.last_read, Some(m.ts));
    let m2 = a.post(&g.id, "two").await;
    assert!(b.conversation_by_id(&g.id).await.unread);
    assert_eq!(b.conversation_by_id(&g.id).await.latest, Some(m2.ts));

    b.post_json(
        &b.wpath(&format!("/conversations/{}/read", g.id)),
        &json!({}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    b.post_json(
        &b.wpath(&format!("/conversations/{}/read", g.id)),
        &json!({"ts": -1}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let l = a.conversation("leads").await;
    c.mark_read(&l.id, 1)
        .await
        .expect_error(404, ErrorCode::NotFound);
    let rnd = a.conversation("random").await;
    c.mark_read(&rnd.id, 1)
        .await
        .expect_error(403, ErrorCode::NotMember);
}

#[tokio::test]
async fn own_posts_advance_the_authors_marker_only_when_caught_up() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let seen = a.conversation_by_id(&g.id).await;
    let m = b.post(&g.id, "from bob").await;
    // alice is behind by one message: her own post does not skip it
    assert!(a.conversation_by_id(&g.id).await.unread);
    let mine = a.post(&g.id, "mine").await;
    let cv = a.conversation_by_id(&g.id).await;
    assert_eq!(cv.last_read, seen.last_read);
    assert!(cv.unread);
    // caught up, then posting keeps her caught up
    a.mark_read(&g.id, mine.ts).await.expect(204);
    let mine2 = a.post(&g.id, "again").await;
    let cv = a.conversation_by_id(&g.id).await;
    assert_eq!((cv.last_read, cv.unread), (Some(mine2.ts), false));
    let _ = m;
}

#[tokio::test]
async fn counts_lists_every_conversation_with_its_read_state() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let l = a.conversation("leads").await;
    let m = a.post(&g.id, "x").await;
    a.post(&l.id, "y").await;
    let counts = b.counts().await;
    let boot = b.bootstrap().await;
    assert_eq!(counts.len(), boot.conversations.len());
    for c in &boot.conversations {
        let e = counts.iter().find(|e| e.conversation == c.id).unwrap();
        assert_eq!(
            (e.latest, e.last_read, e.unread, e.mentions),
            (c.latest, c.last_read, c.unread, c.mentions)
        );
    }
    let e = counts.iter().find(|e| e.conversation == g.id).unwrap();
    assert_eq!(e.latest, Some(m.ts));
    assert!(e.unread);
    b.mark_read(&g.id, m.ts).await.expect(204);
    let e = b
        .counts()
        .await
        .into_iter()
        .find(|e| e.conversation == g.id)
        .unwrap();
    assert!(!e.unread);
    // Only the user's own conversations.
    let c = srv.client("carol").await;
    assert!(c.counts().await.iter().all(|e| e.conversation != l.id));
    srv.stranger()
        .get(&a.wpath("/counts"))
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
}

#[test]
fn bootstrap_runs_a_bounded_number_of_statements_on_500_conversations() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let s = SqliteStorage::open(
        dir.path().join("org.db"),
        open_opts(&clock).with_statement_count(),
    )
    .unwrap();
    s.create_org("Acme").unwrap();
    let ws = s.create_workspace("Main").unwrap().id;
    let mut users = vec![];
    for h in ["alice", "bob", "carol"] {
        let u = s.create_user(new_user(h)).unwrap();
        s.add_workspace_member(&ws, &u.id, "member").unwrap();
        users.push(u.id);
    }
    let (a, b) = (users[0].clone(), users[1].clone());
    let make = |n: usize| {
        for i in 0..n {
            let c = s
                .create_conversation(
                    &ws,
                    &a,
                    CreateConversation {
                        kind: Some(ConversationKind::Channel),
                        name: Some(format!("c{}-{i}", n)),
                        member_ids: vec![b.clone()],
                        ..Default::default()
                    },
                )
                .unwrap()
                .value;
            s.post_message(&ws, &a, &c.id, PostMessage::text("hi"))
                .unwrap();
        }
    };
    let measure = || {
        let before = statements_on_this_thread();
        let boot = s.bootstrap(&ws, &b).unwrap();
        (
            statements_on_this_thread() - before,
            boot.conversations.len(),
        )
    };
    make(5);
    // a group conversation and a direct one exercise the other branches
    s.open_direct(&ws, &a, &[b.clone(), users[2].clone()])
        .unwrap();
    s.open_direct(&ws, &a, std::slice::from_ref(&b)).unwrap();
    let (small, n_small) = measure();
    assert_eq!(n_small, 7);
    make(495);
    let started = Instant::now();
    let (big, n_big) = measure();
    let took = started.elapsed();
    assert_eq!(n_big, 502);
    assert_eq!(
        small, big,
        "statements must not grow with the number of conversations"
    );
    // One of them reads the conversation managers.
    assert!(big <= 13, "{big} statements");
    assert!(
        took.as_millis() < 1500,
        "bootstrap of 500 conversations took {took:?}"
    );
    let before = statements_on_this_thread();
    let counts = s.counts(&ws, &b).unwrap();
    assert_eq!(counts.len(), 502);
    assert!(statements_on_this_thread() - before <= 8);
}

#[tokio::test]
async fn prefs_are_per_user_validated_and_event_to_the_user_only() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (mut b1, mut b2, mut wa) = (
        b.events(None, None).await,
        b.events(None, None).await,
        a.events(None, None).await,
    );
    b1.hello().await;
    b2.hello().await;
    wa.hello().await;

    let r = b
        .put_prefs(
            &g.id,
            &json!({"is_muted": true, "notify_level": "mentions"}),
        )
        .await;
    r.expect(200);
    let cv: parla_protocol::Conversation = r.typed();
    assert!(cv.is_muted && cv.notify_level == NotifyLevel::Mentions && cv.is_open);
    // Partial update leaves the rest.
    b.put_prefs(&g.id, &json!({"is_muted": false}))
        .await
        .expect(200);
    let cv = b.conversation_by_id(&g.id).await;
    assert!(!cv.is_muted);
    assert_eq!(cv.notify_level, NotifyLevel::Mentions);
    // Not a change: no event.
    b.put_prefs(&g.id, &json!({"is_muted": false}))
        .await
        .expect(200);
    b.put_prefs(&g.id, &json!({})).await.expect(200);
    // Other users keep their own.
    assert!(!a.conversation_by_id(&g.id).await.is_muted);
    assert_eq!(
        a.conversation_by_id(&g.id).await.notify_level,
        NotifyLevel::Default
    );

    for w in [&mut b1, &mut b2] {
        let evs = w.settle().await;
        let ev = of_type(&evs, "prefs_changed");
        assert_eq!(ev.len(), 2);
        let Event::PrefsChanged {
            conversation,
            prefs,
        } = ev[1]
        else {
            unreachable!()
        };
        assert_eq!(conversation, &g.id);
        assert_eq!(prefs.is_muted, Some(false));
        assert_eq!(prefs.is_open, Some(true));
        assert_eq!(prefs.notify_level, Some(NotifyLevel::Mentions));
    }
    assert!(wa.settle().await.is_empty());

    b.put_prefs(&g.id, &json!({"notify_level": "loud"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.put_prefs(&g.id, &json!({"is_muted": "yes"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let c = srv.client("carol").await;
    let l = a.conversation("leads").await;
    c.put_prefs(&l.id, &json!({"is_muted": true}))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let rnd = a.conversation("random").await;
    c.put_prefs(&rnd.id, &json!({"is_muted": true}))
        .await
        .expect_error(403, ErrorCode::NotMember);
}

#[tokio::test]
async fn closing_a_direct_conversation_hides_it_and_muted_still_reports_unread() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let dm = a
        .bootstrap()
        .await
        .conversations
        .into_iter()
        .find(|c| c.kind == ConversationKind::Direct)
        .unwrap();
    b.put_prefs(&dm.id, &json!({"is_open": false}))
        .await
        .expect(200);
    assert!(
        b.bootstrap()
            .await
            .conversations
            .iter()
            .all(|c| c.id != dm.id)
    );
    assert!(
        a.bootstrap()
            .await
            .conversations
            .iter()
            .any(|c| c.id == dm.id)
    );

    let g = a.conversation("general").await;
    b.put_prefs(&g.id, &json!({"is_muted": true}))
        .await
        .expect(200);
    let m = a.post(&g.id, "ping").await;
    let cv = b.conversation_by_id(&g.id).await;
    assert!(cv.is_muted);
    assert!(
        cv.unread,
        "muted conversations still report unread; the client decides the badge"
    );
    assert_eq!(cv.latest, Some(m.ts));
}

fn seen_path(c: &Client, conv: &str, ts: u64) -> String {
    c.wpath(&format!("/conversations/{conv}/messages/{ts}/seen"))
}

#[tokio::test]
async fn the_author_and_admins_see_who_has_seen_a_message_from_read_state() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let m = b.post(&g.id, "hello all").await;
    let v = b.get(&seen_path(&b, &g.id, m.ts)).await.expect(200).json();
    assert_eq!(
        (v["seen_count"].as_u64(), v["member_count"].as_u64()),
        (Some(0), Some(2))
    );
    assert_eq!(v["seen_by"], json!([]));
    c.mark_read(&g.id, m.ts).await.expect(204);
    let v = b.get(&seen_path(&b, &g.id, m.ts)).await.expect(200).json();
    assert_eq!(v["seen_count"], 1);
    assert_eq!(v["seen_by"], json!([c.user_id]));
    // An admin reads it too; another member does not; the author is not counted.
    a.mark_read(&g.id, m.ts).await.expect(204);
    let v = a.get(&seen_path(&a, &g.id, m.ts)).await.expect(200).json();
    assert_eq!(v["seen_count"], 2);
    assert_eq!(v["member_count"], 2);
    c.get(&seen_path(&c, &g.id, m.ts))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Unknown messages and thread replies.
    b.get(&seen_path(&b, &g.id, m.ts + 1))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let reply = b.reply(&g.id, m.ts, "in a thread").await;
    b.get(&seen_path(&b, &g.id, reply.ts))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // A newer message is not seen by someone who read up to the older one.
    let m2 = b.post(&g.id, "second").await;
    let v = b.get(&seen_path(&b, &g.id, m2.ts)).await.expect(200).json();
    assert_eq!(v["seen_count"], 0);
}

#[tokio::test]
async fn a_workspace_setting_turns_message_activity_off() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let m = b.post(&g.id, "hi").await;
    assert_eq!(a.settings().await["message_seen_enabled"], true);
    b.get(&seen_path(&b, &g.id, m.ts)).await.expect(200);
    a.patch_settings(&json!({ "message_seen_enabled": false }))
        .await
        .expect(200);
    assert_eq!(a.settings().await["message_seen_enabled"], false);
    let e = b
        .get(&seen_path(&b, &g.id, m.ts))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "message_seen_enabled");
    a.patch_settings(&json!({ "message_seen_enabled": true }))
        .await
        .expect(200);
    b.get(&seen_path(&b, &g.id, m.ts)).await.expect(200);
}

#[tokio::test]
async fn who_saw_a_message_is_listed_only_for_small_conversations() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let big = a.create_channel("big-room", "channel", &[]).await;
    let st = srv.storage();
    let s = parla_server::store::sql(&*st);
    for n in 0..51 {
        let u = s
            .create_account(&a.ws, common::new_user(&format!("crowd{n}")), "x")
            .unwrap()
            .value;
        st.join_conversation(&a.ws, &u.id, &big.id).unwrap();
    }
    st.join_conversation(&a.ws, &b.user_id, &big.id).unwrap();
    let m = a.post(&big.id, "to the crowd").await;
    b.mark_read(&big.id, m.ts).await.expect(204);
    let v = a
        .get(&seen_path(&a, &big.id, m.ts))
        .await
        .expect(200)
        .json();
    assert_eq!(v["member_count"], 52);
    assert_eq!(v["seen_count"], 1);
    assert!(v.get("seen_by").is_none(), "no list above 50 members: {v}");
    // A direct conversation lists its other member.
    let dm = a.dm_with(&b).await;
    let d = a.post(&dm, "just us").await;
    b.mark_read(&dm, d.ts).await.expect(204);
    let v = a.get(&seen_path(&a, &dm, d.ts)).await.expect(200).json();
    assert_eq!(v["seen_by"], json!([b.user_id]));
}

#[tokio::test]
async fn mark_everything_read_in_one_call() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let one = a.create_channel("one", "channel", &[&b.user_id]).await;
    let two = a.create_channel("two", "private", &[&b.user_id]).await;
    let dm = a.dm_with(&b).await;
    let root = b.post(&one.id, "bob's thread").await;
    a.reply(&one.id, root.ts, "a reply").await;
    a.post(&one.id, "more").await;
    a.post_inlines(&two.id, json!([user_inline(&b.user_id)]))
        .await;
    a.post(&dm, "psst").await;
    let unread = |cs: Vec<parla_protocol::CountsEntry>| cs.iter().filter(|c| c.unread).count();
    let before = unread(b.counts().await);
    assert!(before >= 3);
    assert_eq!(b.inbox("").await.items[0].unread_count, 1);
    let mut ev = b.live().await;
    let r = b.wpost("/read-all", &json!({})).await;
    r.expect(200);
    let body = r.json();
    assert_eq!(body["conversations"], before);
    assert_eq!(body["threads"], 1);
    assert_eq!(unread(b.counts().await), 0);
    assert!(b.counts().await.iter().all(|c| c.mentions == 0));
    assert_eq!(b.inbox("").await.items[0].unread_count, 0);
    // One read_marker per affected conversation and one summarising inbox event.
    let seen = ev.settle().await;
    assert_eq!(of(&seen, "read_marker").len(), before);
    assert_eq!(of(&seen, "thread_inbox_changed").len(), 1);
    // Nothing left to do: no change, no events; others are untouched.
    let body = b.wpost("/read-all", &json!({})).await.expect(200).json();
    assert_eq!(
        (body["conversations"].as_u64(), body["threads"].as_u64()),
        (Some(0), Some(0))
    );
    assert!(ev.settle().await.is_empty());
    assert!(a.counts().await.iter().any(|c| c.unread));
    // New messages are unread again.
    a.post(&one.id, "again").await;
    assert_eq!(unread(b.counts().await), 1);
    srv.stranger()
        .post_json(&b.wpath("/read-all"), &json!({}))
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
}

#[tokio::test]
async fn ignoring_channel_mentions_keeps_personal_ones() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let ch = a
        .create_channel("noise", "channel", &[&b.user_id, &c.user_id])
        .await;
    let mut wb = b.live().await;
    let put = b
        .put_prefs(&ch.id, &json!({"ignore_channel_mentions": true}))
        .await
        .expect(200)
        .json();
    assert_eq!(put["ignore_channel_mentions"], true);
    assert!(has(&events_of(&quiet(&mut wb).await), "prefs_changed"));
    assert!(b.conversation_by_id(&ch.id).await.ignore_channel_mentions);
    assert!(!c.conversation_by_id(&ch.id).await.ignore_channel_mentions);
    a.post_inlines(&ch.id, json!([common::http::broadcast_inline("channel")]))
        .await;
    assert_eq!(b.conversation_by_id(&ch.id).await.mentions, 0);
    assert_eq!(c.conversation_by_id(&ch.id).await.mentions, 1);
    assert!(!b.activity_types().await.contains(&"broadcast".to_owned()));
    assert!(c.activity_types().await.contains(&"broadcast".to_owned()));
    // A mention of Bob by name still reaches him, together with @channel.
    a.post_inlines(
        &ch.id,
        json!([
            common::http::broadcast_inline("channel"),
            common::http::user_inline(&b.user_id)
        ]),
    )
    .await;
    assert_eq!(b.conversation_by_id(&ch.id).await.mentions, 1);
    // Turning it off again restores channel-wide mentions.
    b.put_prefs(&ch.id, &json!({"ignore_channel_mentions": false}))
        .await
        .expect(200);
    a.post_inlines(&ch.id, json!([common::http::broadcast_inline("channel")]))
        .await;
    assert_eq!(b.conversation_by_id(&ch.id).await.mentions, 2);
}

#[tokio::test]
async fn push_level_is_separate_from_the_desktop_level() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a.create_channel("quiet", "channel", &[&b.user_id]).await;
    let storage = srv.storage();
    let s = parla_server::store::sql(&*storage);
    let ask = |dev: &str, mention: bool| {
        s.would_notify(&b.ws, &b.user_id, &ch.id, dev, mention, false, false)
            .unwrap()
    };
    b.put_prefs(&ch.id, &json!({"notify_level": "all"}))
        .await
        .expect(200);
    assert!(ask("desktop", false) && ask("mobile", false));
    let r = b
        .put_prefs(&ch.id, &json!({"push_level": "mentions"}))
        .await
        .expect(200)
        .json();
    assert_eq!(r["push_level"], "mentions");
    assert!(ask("desktop", false));
    assert!(!ask("mobile", false));
    assert!(ask("mobile", true));
    b.put_prefs(&ch.id, &json!({"push_level": "none"}))
        .await
        .expect(200);
    assert!(!ask("mobile", true));
    assert!(ask("desktop", true));
    // `default` follows the conversation level again.
    b.put_prefs(&ch.id, &json!({"push_level": "default"}))
        .await
        .expect(200);
    assert!(ask("mobile", false));
    b.put_prefs(&ch.id, &json!({"push_level": "loud"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    assert_eq!(
        b.conversation_by_id(&ch.id).await.push_level.as_str(),
        "default"
    );
}

#[tokio::test]
async fn message_activity_of_a_webhook_message_is_refused_cleanly() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let r = a
        .post_json(
            &a.wpath("/webhooks"),
            &json!({ "conversation": g.id, "name": "Deploys" }),
        )
        .await
        .expect(201)
        .json();
    let url = r["url"].as_str().unwrap().to_owned();
    let path = url.strip_prefix(&a.base).unwrap().to_owned();
    let ts = a
        .without_token()
        .post_json(&path, &json!({ "text": "build passed" }))
        .await
        .expect(201)
        .json()["ts"]
        .as_u64()
        .unwrap();
    let r = a
        .get(&a.wpath(&format!("/conversations/{}/messages/{ts}/seen", g.id)))
        .await;
    r.expect_error(400, ErrorCode::InvalidRequest);
}
