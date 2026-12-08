//! Threads (P§8.4): replies, counters, followers, thread read state, inbox.

use crate::common;

use common::http::{TestServer, of_type};
use parla_protocol::{ErrorCode, Event, MessageKind};
use parla_server::store::Storage;
use serde_json::json;

#[tokio::test]
async fn replies_keep_counters_and_the_most_recent_repliers() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    assert_eq!(root.reply_count, 0);
    assert!(root.reply_users.is_empty() && root.latest_reply.is_none());

    let r1 = b.reply(&g.id, root.ts, "one").await;
    let r2 = c.reply(&g.id, root.ts, "two").await;
    let r3 = b.reply(&g.id, root.ts, "three").await;
    assert_eq!(r1.thread_root, Some(root.ts));
    assert!(!r1.broadcast);

    let m = a.message(&g.id, root.ts).await;
    assert_eq!(m.reply_count, 3);
    assert_eq!(m.latest_reply, Some(r3.ts));
    // Distinct repliers, most recent first.
    assert_eq!(m.reply_users, vec![b.user_id.clone(), c.user_id.clone()]);
    assert!(r1.ts < r2.ts && r2.ts < r3.ts);

    // The same numbers in history and in the thread view.
    let h = a.history(&g.id, "").await;
    let top = h.messages.iter().find(|x| x.ts == root.ts).unwrap();
    assert_eq!(top.reply_count, 3);
    let t = a.thread(&g.id, root.ts).await;
    assert_eq!(t.messages[0].ts, root.ts);
    assert_eq!(t.messages[0].reply_count, 3);
    assert_eq!(t.messages.len(), 4);
}

#[tokio::test]
async fn reply_users_are_capped_at_five() {
    use common::{fx, new_user};
    let f = fx();
    let c = f.channel("general", &[]);
    let root = f.post(&f.alice, &c.id, "root");
    let mut ids = vec![];
    for n in 0..7 {
        let u = f.s.create_user(new_user(&format!("u{n}"))).unwrap();
        f.s.add_workspace_member(&f.ws, &u.id, "member").unwrap();
        f.s.join_conversation(&f.ws, &u.id, &c.id).unwrap();
        ids.push(u.id);
    }
    for u in &ids {
        f.s.post_message(
            &f.ws,
            u,
            &c.id,
            parla_protocol::PostMessage {
                text: Some("hi".into()),
                thread_root: Some(root.ts),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let m = f.s.get_message(&f.ws, &f.alice, &c.id, root.ts).unwrap();
    assert_eq!(m.reply_count, 7);
    let want: Vec<String> = ids.iter().rev().take(5).cloned().collect();
    assert_eq!(m.reply_users, want);
}

#[tokio::test]
async fn reply_to_a_reply_attaches_to_the_root_and_bad_roots_fail() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let l = a.conversation("leads").await;
    let root = a.post(&g.id, "root").await;
    let r1 = b.reply(&g.id, root.ts, "first").await;
    // Replying to the reply lands in the same thread.
    let r2 = a.reply(&g.id, r1.ts, "second").await;
    assert_eq!(r2.thread_root, Some(root.ts));
    assert_eq!(a.message(&g.id, root.ts).await.reply_count, 2);
    assert_eq!(a.message(&g.id, r1.ts).await.reply_count, 0);

    // A root that does not exist, or lives in another conversation.
    a.reply_resp(&g.id, 42, "x")
        .await
        .expect_error(404, ErrorCode::NotFound);
    let other = a.post(&l.id, "elsewhere").await;
    a.reply_resp(&g.id, other.ts, "x")
        .await
        .expect_error(404, ErrorCode::NotFound);
    // broadcast without a root
    a.post_resp(&g.id, &json!({"text": "x", "broadcast": true}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // not a member: not_member for a public channel
    let c = srv.client("carol").await;
    let rnd = a.conversation("random").await;
    let rroot = a.post(&rnd.id, "alone").await;
    c.reply_resp(&rnd.id, rroot.ts, "x")
        .await
        .expect_error(403, ErrorCode::NotMember);
}

#[tokio::test]
async fn thread_updated_and_posts_go_to_members_only() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let l = a.conversation("leads").await; // alice and bob; carol is not in it
    let root = a.post(&l.id, "plan").await;
    let (mut wa, mut wb, mut wc) = (
        a.events(None, None).await,
        b.events(None, None).await,
        c.events(None, None).await,
    );
    wa.hello().await;
    wb.hello().await;
    wc.hello().await;
    let r = b.reply(&l.id, root.ts, "ok").await;

    for ws in [&mut wa, &mut wb] {
        let evs = ws.settle().await;
        let posted = of_type(&evs, "message_posted");
        assert_eq!(posted.len(), 1);
        match of_type(&evs, "thread_updated")[0] {
            Event::ThreadUpdated {
                conversation,
                root_ts,
                reply_count,
                latest_reply,
                reply_users,
            } => {
                assert_eq!(conversation, &l.id);
                assert_eq!(*root_ts, root.ts);
                assert_eq!(*reply_count, 1);
                assert_eq!(*latest_reply, Some(r.ts));
                assert_eq!(reply_users, &vec![b.user_id.clone()]);
            }
            _ => unreachable!(),
        }
    }
    assert!(wc.settle().await.is_empty(), "carol is not in leads");
}

#[tokio::test]
async fn replies_move_latest_and_unread_only_when_broadcast() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    // carol catches up
    c.mark_read(&g.id, root.ts).await.expect(204);
    let before = c.conversation_by_id(&g.id).await;
    assert!(!before.unread);
    assert_eq!(before.latest, Some(root.ts));

    b.reply(&g.id, root.ts, "quiet").await;
    let after = c.conversation_by_id(&g.id).await;
    assert_eq!(
        after.latest,
        Some(root.ts),
        "a plain reply is not the latest"
    );
    assert!(!after.unread);
    assert_eq!(
        c.counts()
            .await
            .iter()
            .find(|e| e.conversation == g.id)
            .unwrap()
            .latest,
        Some(root.ts)
    );

    let loud = b
        .post_resp(
            &g.id,
            &json!({"text": "loud", "thread_root": root.ts, "broadcast": true}),
        )
        .await
        .expect(201)
        .typed::<parla_protocol::Message>();
    assert!(loud.broadcast);
    let after = c.conversation_by_id(&g.id).await;
    assert_eq!(after.latest, Some(loud.ts));
    assert!(after.unread);
    // The broadcast reply shows in the conversation history, the quiet one does not.
    let h = a.history(&g.id, "").await;
    assert!(h.messages.iter().any(|m| m.ts == loud.ts));
    assert_eq!(
        h.messages
            .iter()
            .filter(|m| m.thread_root.is_some())
            .count(),
        1
    );
}

#[tokio::test]
async fn followers_inbox_and_unread_counts() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    // Nothing yet: threads without replies are not in the inbox.
    assert!(a.inbox("").await.items.is_empty());

    let r1 = b.reply(&g.id, root.ts, "hello").await;
    let ia = a.inbox("").await;
    assert_eq!(ia.items.len(), 1, "the author of the root follows");
    let item = &ia.items[0];
    assert_eq!(item.conversation, g.id);
    assert_eq!(item.root.ts, root.ts);
    assert_eq!(item.root.reply_count, 1);
    assert_eq!(item.unread_count, 1);
    assert_eq!(item.last_read, Some(root.ts));
    let ib = b.inbox("").await;
    assert_eq!(ib.items.len(), 1, "a replier follows");
    assert_eq!(ib.items[0].unread_count, 0, "their own reply is not unread");
    assert!(c.inbox("").await.items.is_empty(), "a bystander does not");

    // Explicit follow and unfollow, both idempotent.
    c.follow(&g.id, root.ts).await.expect(204);
    c.follow(&g.id, root.ts).await.expect(204);
    let ic = c.inbox("").await;
    assert_eq!(ic.items.len(), 1);
    assert_eq!(ic.items[0].unread_count, 0, "following starts caught up");
    let r2 = a.reply(&g.id, root.ts, "welcome").await;
    assert_eq!(c.inbox("").await.items[0].unread_count, 1);
    c.unfollow(&g.id, root.ts).await.expect(204);
    c.unfollow(&g.id, root.ts).await.expect(204);
    assert!(c.inbox("").await.items.is_empty());
    // Another reply does not bring an unfollowed thread back.
    b.reply(&g.id, root.ts, "again").await;
    assert!(c.inbox("").await.items.is_empty());
    // Replying does.
    c.reply(&g.id, root.ts, "back").await;
    assert_eq!(c.inbox("").await.items.len(), 1);
    let _ = (r1, r2);
}

#[tokio::test]
async fn inbox_orders_by_latest_activity_and_pages_with_a_cursor() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let l = a.conversation("leads").await;
    let r1 = a.post(&g.id, "first").await;
    let r2 = a.post(&g.id, "second").await;
    let r3 = a.post(&l.id, "third").await;
    b.reply(&g.id, r1.ts, "x").await;
    b.reply(&g.id, r2.ts, "x").await;
    b.reply(&l.id, r3.ts, "x").await;
    b.reply(&g.id, r1.ts, "x again").await; // r1 is now the newest activity

    let all = a.inbox("").await;
    let order: Vec<u64> = all.items.iter().map(|i| i.root.ts).collect();
    assert_eq!(order, vec![r1.ts, r3.ts, r2.ts]);
    assert!(all.next_cursor.is_none());

    let p1 = a.inbox("limit=2").await;
    assert_eq!(p1.items.len(), 2);
    let cursor = p1.next_cursor.clone().expect("more pages");
    let p2 = a.inbox(&format!("limit=2&cursor={cursor}")).await;
    assert_eq!(p2.items.len(), 1);
    assert_eq!(p2.items[0].root.ts, r2.ts);
    assert!(p2.next_cursor.is_none());
    a.inbox_resp("cursor=garbage")
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn thread_read_state_moves_both_ways_and_reaches_only_its_owner() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    let r1 = b.reply(&g.id, root.ts, "one").await;
    let r2 = b.reply(&g.id, root.ts, "two").await;
    assert_eq!(a.inbox("").await.items[0].unread_count, 2);

    let (mut wa, mut wa2, mut wb) = (
        a.events(None, None).await,
        a.events(None, None).await,
        b.events(None, None).await,
    );
    wa.hello().await;
    wa2.hello().await;
    wb.hello().await;
    a.read_thread(&g.id, root.ts, r1.ts).await.expect(204);
    assert_eq!(a.inbox("").await.items[0].unread_count, 1);
    assert_eq!(a.inbox("").await.items[0].last_read, Some(r1.ts));
    a.read_thread(&g.id, root.ts, r2.ts).await.expect(204);
    assert_eq!(a.inbox("").await.items[0].unread_count, 0);
    // Backwards: mark unread.
    a.read_thread(&g.id, root.ts, root.ts).await.expect(204);
    assert_eq!(a.inbox("").await.items[0].unread_count, 2);

    for w in [&mut wa, &mut wa2] {
        let evs = w.settle().await;
        let markers = of_type(&evs, "thread_read_marker");
        assert_eq!(markers.len(), 3);
        assert_eq!(
            markers[0],
            &Event::ThreadReadMarker {
                conversation: g.id.clone(),
                root_ts: root.ts,
                ts: r1.ts
            }
        );
        // The event carries the state at delivery time: the last marker.
        assert!(matches!(markers[2], Event::ThreadReadMarker { ts, .. } if *ts == root.ts));
    }
    assert!(
        wb.settle().await.is_empty(),
        "bob hears nothing of alice's reading"
    );
    // Not a member, bad thread.
    let c = srv.client("carol").await;
    let l = a.conversation("leads").await;
    c.read_thread(&l.id, 1, 1)
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.read_thread(&g.id, 7, 1)
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn thread_inbox_changed_reaches_followers_only() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    let (mut wa, mut wb, mut wc) = (
        a.events(None, None).await,
        b.events(None, None).await,
        c.events(None, None).await,
    );
    wa.hello().await;
    wb.hello().await;
    wc.hello().await;
    b.reply(&g.id, root.ts, "hi").await;
    let (ea, eb, ec) = (wa.settle().await, wb.settle().await, wc.settle().await);
    assert_eq!(
        of_type(&ea, "thread_inbox_changed").len(),
        1,
        "root author follows"
    );
    assert_eq!(
        of_type(&eb, "thread_inbox_changed").len(),
        1,
        "replier follows"
    );
    assert!(
        of_type(&ec, "thread_inbox_changed").is_empty(),
        "bystander does not"
    );
    // carol still sees the reply itself, as a member of general
    assert_eq!(of_type(&ec, "thread_updated").len(), 1);

    // following and unfollowing tell the user's own sockets
    c.follow(&g.id, root.ts).await.expect(204);
    assert_eq!(of_type(&wc.settle().await, "thread_inbox_changed").len(), 1);
    c.follow(&g.id, root.ts).await.expect(204); // idempotent: nothing new
    assert!(wc.settle().await.is_empty());
    assert!(wa.settle().await.is_empty() && wb.settle().await.is_empty());
}

#[tokio::test]
async fn deleting_replies_and_roots() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    let r1 = b.reply(&g.id, root.ts, "one").await;
    let r2 = b.reply(&g.id, root.ts, "two").await;

    let mut wa = a.events(None, None).await;
    wa.hello().await;
    // Deleting the newest reply updates the counters and tells the followers.
    b.delete_message(&g.id, r2.ts).await.expect(204);
    let m = a.message(&g.id, root.ts).await;
    assert_eq!((m.reply_count, m.latest_reply), (1, Some(r1.ts)));
    let evs = wa.settle().await;
    assert_eq!(of_type(&evs, "message_deleted").len(), 1);
    assert!(matches!(of_type(&evs, "thread_updated")[0],
        Event::ThreadUpdated { reply_count: 1, latest_reply, .. } if *latest_reply == Some(r1.ts)));
    assert_eq!(of_type(&evs, "thread_inbox_changed").len(), 1);

    // Deleting a root with replies leaves a tombstone; the thread lives on.
    a.delete_message(&g.id, root.ts).await.expect(204);
    let t = a.message(&g.id, root.ts).await;
    assert_eq!(t.kind, MessageKind::Deleted);
    assert_eq!(t.reply_count, 1);
    let th = a.thread(&g.id, root.ts).await;
    assert_eq!(th.messages.len(), 2);
    assert_eq!(th.messages[1].ts, r1.ts);
    assert_eq!(b.inbox("").await.items.len(), 1);
    // A tombstone still takes replies.
    let r3 = a.reply(&g.id, root.ts, "still here").await;
    assert_eq!(a.message(&g.id, root.ts).await.reply_count, 2);

    // Deleting the last replies makes the tombstone and the thread go away.
    b.delete_message(&g.id, r1.ts).await.expect(204);
    a.delete_message(&g.id, r3.ts).await.expect(204);
    a.get(&a.wpath(&format!("/conversations/{}/messages/{}", g.id, root.ts)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    assert!(a.inbox("").await.items.is_empty());
    assert!(b.inbox("").await.items.is_empty());
}

#[tokio::test]
async fn capabilities_are_advertised() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let caps = a.bootstrap().await.capabilities;
    for c in ["threads", "thread_inbox", "notify_prefs"] {
        assert!(caps.iter().any(|x| x == c), "{c} in {caps:?}");
    }
}

#[test]
fn reply_counters_are_exact_under_concurrent_replies() {
    use common::fx;
    let f = fx();
    let c = f.channel("general", &[&f.bob, &f.carol]);
    let root = f.post(&f.alice, &c.id, "root");
    let mut handles = vec![];
    for who in [&f.alice, &f.bob, &f.carol, &f.alice, &f.bob, &f.carol] {
        let (s, ws, conv, who) = (f.s.clone(), f.ws.clone(), c.id.clone(), who.clone());
        let root_ts = root.ts;
        handles.push(std::thread::spawn(move || {
            let mut ts = vec![];
            for n in 0..25 {
                let m = s
                    .post_message(
                        &ws,
                        &who,
                        &conv,
                        parla_protocol::PostMessage {
                            text: Some(format!("r{n}")),
                            thread_root: Some(root_ts),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                ts.push(m.value.ts);
            }
            ts
        }));
    }
    let mut all: Vec<u64> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 150, "every reply has its own ts");
    let m = f.s.get_message(&f.ws, &f.alice, &c.id, root.ts).unwrap();
    assert_eq!(m.reply_count, 150);
    assert_eq!(m.latest_reply, all.last().copied());
    assert_eq!(m.reply_users.len(), 3);
    let rows = f.s.events_raw(&f.ws, 0, 10_000).unwrap();
    let updated = rows.iter().filter(|r| r.kind == "thread_updated").count();
    assert_eq!(updated, 150);
    // The log is gap-free and in order.
    assert!(rows.windows(2).all(|w| w[1].seq == w[0].seq + 1));
    // Unread counts of followers: replies by others.
    let inbox = f.s.thread_inbox(&f.ws, &f.alice, None, None).unwrap();
    assert_eq!(inbox.items.len(), 1);
    let thread =
        f.s.thread_replies(
            &f.ws,
            &f.alice,
            &c.id,
            root.ts,
            &parla_protocol::ThreadQuery {
                after: None,
                limit: Some(200),
            },
        )
        .unwrap();
    assert_eq!(thread.messages.len(), 151);
    let others = thread.messages[1..]
        .iter()
        .filter(|r| r.author.as_deref() != Some(f.alice.as_str()))
        .count() as u32;
    assert!(inbox.items[0].unread_count <= others);
}
