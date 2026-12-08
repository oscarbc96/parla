//! Mentions (P§8.7, §10.6): resolution from inlines, counts, `mentions_changed`.

use crate::common;

use common::fx;
use common::http::{
    Client, TestServer, broadcast_inline as bcast, of_type, rich, text_inline as t,
    user_inline as user,
};
use parla_protocol::{ErrorCode, Event, NotifyLevel, PostMessage};
use parla_server::store::Storage;
use serde_json::json;

async fn mentions_in(c: &Client, conv: &str) -> u32 {
    c.conversation_by_id(conv).await.mentions
}

fn changed(evs: &[parla_protocol::DurableEvent]) -> Vec<(u32, u64)> {
    of_type(evs, "mentions_changed")
        .into_iter()
        .map(|e| match e {
            Event::MentionsChanged { mentions, ts, .. } => (*mentions, *ts),
            _ => unreachable!(),
        })
        .collect()
}

#[tokio::test]
async fn a_user_mention_counts_for_that_user_and_tells_only_them() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let (mut wa, mut wb, mut wc) = (
        a.events(None, None).await,
        b.events(None, None).await,
        c.events(None, None).await,
    );
    wa.hello().await;
    wb.hello().await;
    wc.hello().await;

    let m = a
        .post_inlines(&g.id, json!([t("hi "), user(&b.user_id)]))
        .await;
    assert_eq!(mentions_in(&b, &g.id).await, 1);
    assert_eq!(mentions_in(&c, &g.id).await, 0);
    let counts = b.counts().await;
    assert_eq!(
        counts
            .iter()
            .find(|e| e.conversation == g.id)
            .unwrap()
            .mentions,
        1
    );
    let (ea, eb, ec) = (wa.settle().await, wb.settle().await, wc.settle().await);
    assert_eq!(changed(&eb), vec![(1, m.ts)]);
    assert!(changed(&ea).is_empty() && changed(&ec).is_empty());
    assert_eq!(of_type(&ec, "message_posted").len(), 1);

    // Mentioning yourself is nothing; `@bob` in plain text is not a mention.
    a.post_inlines(&g.id, json!([user(&a.user_id)])).await;
    a.post(&g.id, "hello @bob and @carol").await;
    assert_eq!(mentions_in(&a, &g.id).await, 0);
    assert_eq!(mentions_in(&b, &g.id).await, 1);
    assert!(changed(&wb.settle().await).is_empty());
}

#[tokio::test]
async fn read_markers_reset_and_recompute_mentions() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let mut ms = vec![];
    for n in 0..3 {
        ms.push(
            a.post_inlines(&g.id, json!([t(&format!("{n} ")), user(&b.user_id)]))
                .await,
        );
    }
    assert_eq!(mentions_in(&b, &g.id).await, 3);
    let mut wb = b.events(None, None).await;
    wb.hello().await;
    b.mark_read(&g.id, ms[2].ts).await.expect(204);
    assert_eq!(mentions_in(&b, &g.id).await, 0);
    // Mark unread from the second message: the second and third count again.
    b.mark_read(&g.id, ms[0].ts).await.expect(204);
    assert_eq!(mentions_in(&b, &g.id).await, 2);
    b.mark_read(&g.id, 0).await.expect(204);
    assert_eq!(mentions_in(&b, &g.id).await, 3);
    let evs = wb.settle().await;
    let m: Vec<u32> = of_type(&evs, "read_marker")
        .iter()
        .map(|e| match e {
            Event::ReadMarker { mentions, .. } => *mentions,
            _ => 99,
        })
        .collect();
    // Frames are the state at delivery time, which for live fan-out is the commit.
    assert_eq!(m, vec![0, 2, 3]);
    assert!(
        changed(&evs).is_empty(),
        "the read marker carries the count"
    );
}

#[tokio::test]
async fn edits_add_and_remove_mentions() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "nobody").await;
    let (mut wb, mut wc) = (b.events(None, None).await, c.events(None, None).await);
    wb.hello().await;
    wc.hello().await;
    a.edit_resp(&g.id, m.ts, &rich(json!([user(&b.user_id)])))
        .await
        .expect(200);
    assert_eq!(mentions_in(&b, &g.id).await, 1);
    // bob -> carol: bob loses it, carol gains it
    a.edit_resp(&g.id, m.ts, &rich(json!([user(&c.user_id)])))
        .await
        .expect(200);
    assert_eq!(
        (mentions_in(&b, &g.id).await, mentions_in(&c, &g.id).await),
        (0, 1)
    );
    // an edit that keeps the mention changes nothing
    a.edit_resp(&g.id, m.ts, &rich(json!([t("hey "), user(&c.user_id)])))
        .await
        .expect(200);
    assert_eq!(mentions_in(&c, &g.id).await, 1);
    a.edit_resp(&g.id, m.ts, &json!({"text": "plain again"}))
        .await
        .expect(200);
    assert_eq!(mentions_in(&c, &g.id).await, 0);
    let (eb, ec) = (wb.settle().await, wc.settle().await);
    assert_eq!(changed(&eb), vec![(1, m.ts), (0, m.ts)]);
    assert_eq!(changed(&ec), vec![(1, m.ts), (0, m.ts)]);
}

#[tokio::test]
async fn deleting_a_message_takes_its_mentions_back() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let keep = a.post_inlines(&g.id, json!([user(&b.user_id)])).await;
    let gone = a.post_inlines(&g.id, json!([user(&b.user_id)])).await;
    assert_eq!(mentions_in(&b, &g.id).await, 2);
    let mut wb = b.events(None, None).await;
    wb.hello().await;
    a.delete_message(&g.id, gone.ts).await.expect(204);
    assert_eq!(mentions_in(&b, &g.id).await, 1);
    // a mention already read does not count again after deleting another
    b.mark_read(&g.id, keep.ts).await.expect(204);
    assert_eq!(mentions_in(&b, &g.id).await, 0);
    let evs = wb.settle().await;
    assert_eq!(changed(&evs), vec![(1, gone.ts)]);
}

#[tokio::test]
async fn broadcast_mentions_resolve_by_scope() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    assert!(g.is_general);
    let l = a.conversation("leads").await;
    assert!(!l.is_general);
    // @channel: everyone in the conversation but the author
    a.post_inlines(&g.id, json!([bcast("channel"), t(" standup")]))
        .await;
    assert_eq!(
        (
            mentions_in(&a, &g.id).await,
            mentions_in(&b, &g.id).await,
            mentions_in(&c, &g.id).await
        ),
        (0, 1, 1)
    );
    // @everyone in the general channel
    b.post_inlines(&g.id, json!([bcast("everyone")])).await;
    assert_eq!(
        (
            mentions_in(&a, &g.id).await,
            mentions_in(&b, &g.id).await,
            mentions_in(&c, &g.id).await
        ),
        (1, 1, 2)
    );
    // @channel in a private conversation reaches its members only
    a.post_inlines(&l.id, json!([bcast("channel")])).await;
    assert_eq!(mentions_in(&b, &l.id).await, 1);
    assert!(c.counts().await.iter().all(|e| e.conversation != l.id));
    // @everyone outside the general channel is refused
    a.post_resp(&l.id, &rich(json!([bcast("everyone")])))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let rnd = a.conversation("random").await;
    assert!(!rnd.is_general);
    a.post_resp(&rnd.id, &rich(json!([bcast("everyone")])))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn here_counts_only_users_with_a_live_socket() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let mut wb = b.events(None, None).await;
    wb.hello().await;
    let m = a
        .post_inlines(&g.id, json!([bcast("here"), t(" quick one")]))
        .await;
    assert_eq!(mentions_in(&b, &g.id).await, 1);
    assert_eq!(mentions_in(&c, &g.id).await, 0, "carol has no socket");
    assert_eq!(mentions_in(&a, &g.id).await, 0);
    assert_eq!(changed(&wb.settle().await), vec![(1, m.ts)]);
    // carol connects later: the earlier mention is not hers.
    let mut wc = c.events(None, None).await;
    wc.hello().await;
    assert_eq!(mentions_in(&c, &g.id).await, 0);
    // An unrelated edit does not drop or add anyone.
    a.edit_resp(&g.id, m.ts, &rich(json!([bcast("here"), t(" quick two")])))
        .await
        .expect(200);
    assert_eq!(
        (mentions_in(&b, &g.id).await, mentions_in(&c, &g.id).await),
        (1, 0)
    );
    // bob leaves: a new @here does not reach him.
    drop(wb);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    a.post_inlines(&g.id, json!([bcast("here")])).await;
    assert_eq!(
        (mentions_in(&b, &g.id).await, mentions_in(&c, &g.id).await),
        (1, 1)
    );
}

#[tokio::test]
async fn user_groups_resolve_to_their_members_in_the_conversation() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let l = a.conversation("leads").await;
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute_batch("PRAGMA busy_timeout = 5000;").unwrap();
    db.execute(
        "INSERT INTO user_groups (id, workspace, handle, name) VALUES ('ug_1', ?1, 'oncall', 'On call')",
        [&a.ws],
    )
    .unwrap();
    for u in [&b.user_id, &c.user_id] {
        db.execute(
            "INSERT INTO user_group_members (\"group\", user) VALUES ('ug_1', ?1)",
            [u],
        )
        .unwrap();
    }
    a.post_inlines(&g.id, json!([{"type": "user_group", "id": "ug_1"}]))
        .await;
    assert_eq!(
        (mentions_in(&b, &g.id).await, mentions_in(&c, &g.id).await),
        (1, 1)
    );
    // carol is in the group but not in `leads`, and a mention does not add her.
    a.post_inlines(&l.id, json!([{"type": "user_group", "id": "ug_1"}]))
        .await;
    assert_eq!(mentions_in(&b, &l.id).await, 1);
    assert!(c.counts().await.iter().all(|e| e.conversation != l.id));
    // an unknown group is ignored
    a.post_inlines(&g.id, json!([{"type": "user_group", "id": "ug_nope"}]))
        .await;
    assert_eq!(mentions_in(&b, &g.id).await, 1);
}

#[tokio::test]
async fn mentioning_a_non_member_never_adds_them() {
    let srv = TestServer::start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let rnd = a.conversation("random").await;
    let l = a.conversation("leads").await;
    let mut wc = c.events(None, None).await;
    wc.hello().await;
    a.post_inlines(&rnd.id, json!([user(&c.user_id)])).await;
    a.post_inlines(&l.id, json!([user(&c.user_id)])).await;
    assert!(
        c.counts()
            .await
            .iter()
            .all(|e| e.conversation != rnd.id && e.conversation != l.id)
    );
    assert!(!a.members_of(&rnd.id).await.contains(&c.user_id));
    assert!(!a.members_of(&l.id).await.contains(&c.user_id));
    assert!(c.joinable().await.iter().any(|x| x.id == rnd.id));
    assert!(
        wc.settle().await.is_empty(),
        "no event reaches a non-member"
    );
    // after joining, the old mention is not counted
    c.post_json(
        &c.wpath(&format!("/conversations/{}/join", rnd.id)),
        &json!({}),
    )
    .await
    .expect(200);
    assert_eq!(mentions_in(&c, &rnd.id).await, 0);
}

#[tokio::test]
async fn use_broadcast_policy_is_enforced() {
    let srv = TestServer::start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    srv.storage()
        .add_workspace_member(&a.ws, &c.user_id, "guest")
        .unwrap();
    let g = a.conversation("general").await;
    assert!(!c.bootstrap().await.policies.can("use_broadcast"));
    for scope in ["here", "channel", "everyone"] {
        let e = c
            .post_resp(&g.id, &rich(json!([bcast(scope)])))
            .await
            .expect_error(403, ErrorCode::Forbidden);
        assert_eq!(e.error.detail["policy"], "use_broadcast", "{scope}");
    }
    // a plain message and a user mention are fine, and so is an edit that
    // stays plain; an edit that adds a broadcast is not.
    let m = c.post_inlines(&g.id, json!([user(&a.user_id)])).await;
    assert_eq!(mentions_in(&a, &g.id).await, 1);
    let e = c
        .edit_resp(&g.id, m.ts, &rich(json!([bcast("channel")])))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "use_broadcast");
    // alice may
    a.post_inlines(&g.id, json!([bcast("channel")])).await;
}

#[tokio::test]
async fn a_mention_in_a_thread_reply_notifies_and_makes_a_follower() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    c.mark_read(&g.id, root.ts).await.expect(204);
    assert!(c.inbox("").await.items.is_empty());
    let (mut wc, mut wa) = (c.events(None, None).await, a.events(None, None).await);
    wc.hello().await;
    wa.hello().await;
    let r = b
        .post_resp(&g.id, &{
            let mut body = rich(json!([t("ping "), user(&c.user_id)]));
            body["thread_root"] = json!(root.ts);
            body
        })
        .await
        .expect(201)
        .typed::<parla_protocol::Message>();
    assert_eq!(mentions_in(&c, &g.id).await, 1);
    let inbox = c.inbox("").await;
    assert_eq!(
        inbox.items.len(),
        1,
        "the mentioned user follows the thread"
    );
    assert_eq!(inbox.items[0].unread_count, 1);
    let evs = wc.settle().await;
    assert_eq!(changed(&evs), vec![(1, r.ts)]);
    assert_eq!(of_type(&evs, "thread_inbox_changed").len(), 1);
    assert!(changed(&wa.settle().await).is_empty());
    // the reply is not the conversation's latest
    assert_eq!(c.conversation_by_id(&g.id).await.latest, Some(root.ts));
    // reading the conversation up to the reply clears the mention
    c.mark_read(&g.id, r.ts).await.expect(204);
    assert_eq!(mentions_in(&c, &g.id).await, 0);
    // an edit adding a mention to an existing reply also follows
    let r2 = b.reply(&g.id, root.ts, "later").await;
    let a_before = a.inbox("").await.items[0].unread_count;
    b.edit_resp(&g.id, r2.ts, &rich(json!([user(&a.user_id)])))
        .await
        .expect(200);
    assert_eq!(mentions_in(&a, &g.id).await, 1);
    assert_eq!(a.inbox("").await.items[0].unread_count, a_before);
}

#[tokio::test]
async fn muted_conversations_still_track_mentions() {
    let srv = TestServer::start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let g = a.conversation("general").await;
    c.put_prefs(&g.id, &json!({"is_muted": true, "notify_level": "none"}))
        .await
        .expect(200);
    let m = a.post_inlines(&g.id, json!([user(&c.user_id)])).await;
    let cv = c.conversation_by_id(&g.id).await;
    assert!(cv.is_muted && cv.notify_level == NotifyLevel::None);
    assert_eq!(cv.mentions, 1);
    assert!(cv.unread);
    assert_eq!(cv.latest, Some(m.ts));
}

#[test]
fn mention_counts_stay_exact_under_concurrent_posts_and_read_markers() {
    let f = fx();
    let c = f.channel("general", &[&f.bob, &f.carol]);
    let (s, ws, conv) = (f.s.clone(), f.ws.clone(), c.id.clone());
    let bob = f.bob.clone();
    let mut handles = vec![];
    for poster in [f.alice.clone(), f.carol.clone()] {
        for _ in 0..2 {
            let (s, ws, conv, bob, poster) = (
                s.clone(),
                ws.clone(),
                conv.clone(),
                bob.clone(),
                poster.clone(),
            );
            handles.push(std::thread::spawn(move || {
                for n in 0..30 {
                    let content = parla_protocol::Content {
                        blocks: vec![parla_protocol::Block::Paragraph {
                            inlines: vec![parla_protocol::Inline::User { id: bob.clone() }],
                        }],
                    };
                    let m = s
                        .post_message(
                            &ws,
                            &poster,
                            &conv,
                            PostMessage {
                                content: Some(content),
                                ..Default::default()
                            },
                        )
                        .unwrap();
                    if n % 7 == 3 {
                        // the poster reading must not disturb bob's count
                        let _ = s.set_read_marker(&ws, &poster, &conv, m.value.ts);
                    }
                }
            }));
        }
    }
    {
        let (s, ws, conv, bob) = (s.clone(), ws.clone(), conv.clone(), bob.clone());
        handles.push(std::thread::spawn(move || {
            for _ in 0..40 {
                let latest = s
                    .get_conversation(&ws, &bob, &conv)
                    .unwrap()
                    .latest
                    .unwrap_or(0);
                // alternate forward and backward markers
                s.set_read_marker(&ws, &bob, &conv, latest).unwrap();
                s.set_read_marker(&ws, &bob, &conv, latest.saturating_sub(1_000_000))
                    .unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    let rs = f.s.get_read_marker(&f.ws, &f.bob, &c.id).unwrap();
    let all =
        f.s.history(
            &f.ws,
            &f.bob,
            &c.id,
            &parla_protocol::HistoryQuery {
                limit: Some(200),
                ..Default::default()
            },
        )
        .unwrap();
    let want = all.messages.iter().filter(|m| m.ts > rs.ts).count() as u32;
    assert_eq!(
        rs.mentions, want,
        "the stored count equals the unread mentions"
    );
}
