//! Reactions (P 8.3): validation, idempotence, limits, per-viewer `me`,
//! events, and who reacted.

use crate::common;

use common::convs_people::clock;
use common::http::{Client, TestServer, of_type};
use common::{fx, new_user};
use parla_protocol::{Discovery, ErrorCode, Event, MessageKind};
use parla_server::store::Storage;
use serde_json::json;

#[tokio::test]
async fn add_remove_and_per_viewer_me() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "nice").await;
    assert!(m.reactions.is_empty());

    b.react(&g.id, m.ts, ":+1:").await.expect(204);
    b.react(&g.id, m.ts, ":+1:").await.expect(204); // idempotent
    a.react(&g.id, m.ts, ":+1:").await.expect(204);
    a.react(&g.id, m.ts, "🎉").await.expect(204);

    let seen_by_b = b.message(&g.id, m.ts).await;
    assert_eq!(seen_by_b.reactions.len(), 2);
    let plus = &seen_by_b.reactions[0];
    assert_eq!(plus.emoji, ":+1:");
    assert_eq!(plus.count, 2);
    assert_eq!(plus.users, vec![b.user_id.clone(), a.user_id.clone()]);
    assert!(plus.me);
    assert_eq!(seen_by_b.reactions[1].emoji, "🎉");
    assert!(
        !seen_by_b.reactions[1].me,
        "bob did not use the party popper"
    );
    let seen_by_a = a.message(&g.id, m.ts).await;
    assert!(seen_by_a.reactions.iter().all(|r| r.me));

    // The same in history and the thread view.
    let h = b.history(&g.id, "").await;
    let top = h.messages.iter().find(|x| x.ts == m.ts).unwrap();
    assert_eq!(top.reactions, seen_by_b.reactions);

    a.unreact(&g.id, m.ts, ":+1:").await.expect(204);
    a.unreact(&g.id, m.ts, ":+1:").await.expect(204); // idempotent
    let now = b.message(&g.id, m.ts).await;
    assert_eq!(now.reactions[0].count, 1);
    assert_eq!(now.reactions[0].users, vec![b.user_id.clone()]);
    b.unreact(&g.id, m.ts, ":+1:").await.expect(204);
    let now = b.message(&g.id, m.ts).await;
    assert_eq!(now.reactions.len(), 1, "an entry with no users is gone");
}

#[tokio::test]
async fn reaction_changed_carries_the_whole_entry_and_goes_to_members_only() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let l = a.conversation("leads").await; // alice, bob
    let m = a.post(&l.id, "plan").await;
    let (mut wa, mut wb, mut wc) = (
        a.events(None, None).await,
        b.events(None, None).await,
        c.events(None, None).await,
    );
    wa.hello().await;
    wb.hello().await;
    wc.hello().await;

    b.react(&l.id, m.ts, ":eyes:").await.expect(204);
    b.react(&l.id, m.ts, ":eyes:").await.expect(204); // no second event
    a.react(&l.id, m.ts, ":eyes:").await.expect(204);
    a.unreact(&l.id, m.ts, ":eyes:").await.expect(204);
    a.unreact(&l.id, m.ts, ":eyes:").await.expect(204); // no event

    let ea = wa.settle().await;
    let evs = of_type(&ea, "reaction_changed");
    assert_eq!(evs.len(), 3);
    let Event::ReactionChanged {
        conversation,
        ts,
        reaction,
        user,
        added,
    } = evs[0]
    else {
        unreachable!()
    };
    assert_eq!(
        (conversation, *ts, user, *added),
        (&l.id, m.ts, &b.user_id, true)
    );
    assert_eq!(reaction.emoji, ":eyes:");
    assert_eq!(
        (reaction.count, reaction.users.clone()),
        (1, vec![b.user_id.clone()])
    );
    assert!(!reaction.me, "alice had not reacted at that point");
    // State at delivery time: by the time alice reads the first frame it is
    // still the entry as of the commit for live fan-out, and `me` is hers.
    let Event::ReactionChanged {
        reaction,
        added,
        user,
        ..
    } = evs[1]
    else {
        unreachable!()
    };
    assert!(*added && user == &a.user_id);
    assert_eq!(reaction.count, 2);
    let Event::ReactionChanged {
        reaction, added, ..
    } = evs[2]
    else {
        unreachable!()
    };
    assert!(!*added);
    assert_eq!(reaction.count, 1);
    assert!(!reaction.me);

    let eb = wb.settle().await;
    let evs = of_type(&eb, "reaction_changed");
    assert_eq!(evs.len(), 3);
    // For bob, `me` follows his own reaction in every frame.
    assert!(
        evs.iter()
            .all(|e| matches!(e, Event::ReactionChanged { reaction, .. } if reaction.me))
    );
    assert!(wc.settle().await.is_empty(), "carol is not in leads");
}

#[tokio::test]
async fn removing_the_last_user_sends_count_zero() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "x").await;
    let mut wb = b.events(None, None).await;
    wb.hello().await;
    a.react(&g.id, m.ts, ":tada:").await.expect(204);
    a.unreact(&g.id, m.ts, ":tada:").await.expect(204);
    let evs = wb.settle().await;
    let all = of_type(&evs, "reaction_changed");
    // Live frames are built from the rows as they are at delivery time.
    let Event::ReactionChanged {
        reaction, added, ..
    } = all.last().unwrap()
    else {
        unreachable!()
    };
    assert!(!*added);
    assert_eq!(
        (reaction.count, reaction.users.len(), reaction.me),
        (0, 0, false)
    );
}

#[tokio::test]
async fn message_frames_carry_reactions_with_me_per_socket() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "draft").await;
    a.react(&g.id, m.ts, ":+1:").await.expect(204);
    let (mut wa, mut wb) = (a.events(None, None).await, b.events(None, None).await);
    wa.hello().await;
    wb.hello().await;
    a.edit_resp(&g.id, m.ts, &json!({"text": "final"}))
        .await
        .expect(200);
    let (ea, eb) = (wa.settle().await, wb.settle().await);
    for (evs, me) in [(&ea, true), (&eb, false)] {
        let Event::MessageUpdated { message } = of_type(evs, "message_updated")[0] else {
            unreachable!()
        };
        assert_eq!(message.reactions.len(), 1);
        assert_eq!(message.reactions[0].me, me);
        assert_eq!(message.reactions[0].count, 1);
    }
}

#[tokio::test]
async fn emoji_names_are_validated() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "x").await;
    for bad in [
        "plain",
        "::",
        ":Bad:",
        ":a b:",
        ":x:y:",
        ":é:",
        "a",
        ":",
        &format!(":{}:", "a".repeat(65)),
        "12",
        "ab",
        "\u{200B}",
        "-",
    ] {
        let r = a.react(&g.id, m.ts, bad).await;
        let e = r.expect_error(400, ErrorCode::InvalidRequest);
        assert_eq!(e.error.detail["field"], "emoji", "{bad:?}");
    }
    for good in [
        ":+1:",
        ":white_check_mark:",
        ":a-b_c9:",
        "👍",
        "👍🏽",
        "👨‍👩‍👧",
        "🇪🇸",
        "1️⃣",
        "❤️",
        "✅",
    ] {
        a.react(&g.id, m.ts, good).await.expect(204);
    }
    assert_eq!(a.message(&g.id, m.ts).await.reactions.len(), 10);
    // A raw percent-encoded colon and plus decode to the same name.
    a.send(
        reqwest::Method::PUT,
        &a.wpath(&format!(
            "/conversations/{}/messages/{}/reactions/%3Apercent%3A",
            g.id, m.ts
        )),
        None,
    )
    .await
    .expect(204);
    assert!(
        a.message(&g.id, m.ts)
            .await
            .reactions
            .iter()
            .any(|r| r.emoji == ":percent:")
    );
}

#[tokio::test]
async fn distinct_reactions_per_message_are_limited() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let d: Discovery = a
        .without_token()
        .get("/.well-known/parla")
        .await
        .expect(200)
        .typed();
    assert_eq!(d.limits.reactions_per_message, 50);
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "popular").await;
    for n in 0..50 {
        a.react(&g.id, m.ts, &format!(":r{n}:")).await.expect(204);
    }
    a.react(&g.id, m.ts, ":one-too-many:")
        .await
        .expect_error(413, ErrorCode::TooLarge);
    // Joining an existing reaction is not a new one, and neither is repeating.
    b.react(&g.id, m.ts, ":r7:").await.expect(204);
    a.react(&g.id, m.ts, ":r0:").await.expect(204);
    // Freeing a slot makes room.
    a.unreact(&g.id, m.ts, ":r1:").await.expect(204);
    a.react(&g.id, m.ts, ":one-too-many:").await.expect(204);
    let now = a.message(&g.id, m.ts).await;
    assert_eq!(now.reactions.len(), 50);
    assert_eq!(
        now.reactions
            .iter()
            .find(|r| r.emoji == ":r7:")
            .unwrap()
            .count,
        2
    );
}

#[tokio::test]
async fn reacting_needs_membership_and_a_live_message() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let l = a.conversation("leads").await;
    let rnd = a.conversation("random").await;
    let pm = a.post(&l.id, "private").await;
    let rm = a.post(&rnd.id, "public, not joined").await;
    c.react(&l.id, pm.ts, ":+1:")
        .await
        .expect_error(404, ErrorCode::NotFound);
    b.react(&rnd.id, rm.ts, ":+1:")
        .await
        .expect_error(403, ErrorCode::NotMember);
    b.unreact(&rnd.id, rm.ts, ":+1:")
        .await
        .expect_error(403, ErrorCode::NotMember);
    a.react(&l.id, 123, ":+1:")
        .await
        .expect_error(404, ErrorCode::NotFound);
    assert!(a.message(&rnd.id, rm.ts).await.reactions.is_empty());
}

#[tokio::test]
async fn reactions_go_with_the_message() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let root = a.post(&g.id, "root").await;
    b.reply(&g.id, root.ts, "reply").await;
    let plain = a.post(&g.id, "plain").await;
    for m in [&root, &plain] {
        b.react(&g.id, m.ts, ":+1:").await.expect(204);
    }
    a.delete_message(&g.id, root.ts).await.expect(204);
    a.delete_message(&g.id, plain.ts).await.expect(204);
    let tomb = a.message(&g.id, root.ts).await;
    assert_eq!(tomb.kind, MessageKind::Deleted);
    assert!(tomb.reactions.is_empty());
    a.react(&g.id, root.ts, ":+1:")
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.react(&g.id, plain.ts, ":+1:")
        .await
        .expect_error(404, ErrorCode::NotFound);

    // A reaction event for a message deleted before delivery sends nothing.
    let rows = srv
        .storage()
        .events_raw(&a.ws, 0, 1000)
        .unwrap()
        .into_iter()
        .filter(|r| r.kind == "reaction_changed")
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 2);
    let frames = srv.storage().frames(&a.ws, &b.user_id, &rows).unwrap();
    assert!(frames.is_empty());
}

#[test]
fn users_are_truncated_to_twenty_but_count_and_me_are_exact() {
    let f = fx();
    let c = f.channel("general", &[]);
    let m = f.post(&f.alice, &c.id, "hot");
    let mut users = vec![];
    for n in 0..24 {
        let u = f.s.create_user(new_user(&format!("r{n}"))).unwrap();
        f.s.add_workspace_member(&f.ws, &u.id, "member").unwrap();
        f.s.join_conversation(&f.ws, &u.id, &c.id).unwrap();
        f.clock.advance(10);
        f.s.add_reaction(&f.ws, &u.id, &c.id, m.ts, ":fire:")
            .unwrap();
        users.push(u.id);
    }
    let last = users.last().unwrap();
    let seen = f.s.get_message(&f.ws, last, &c.id, m.ts).unwrap();
    let r = &seen.reactions[0];
    assert_eq!(r.count, 24);
    assert_eq!(r.users.len(), 20);
    assert_eq!(r.users, users[..20].to_vec(), "oldest first");
    assert!(
        r.me,
        "me is exact although the viewer is past the truncation"
    );
    let other = f.s.get_message(&f.ws, &f.alice, &c.id, m.ts).unwrap();
    assert!(!other.reactions[0].me);
    // The event entry is truncated the same way.
    let rem =
        f.s.remove_reaction(&f.ws, last, &c.id, m.ts, ":fire:")
            .unwrap();
    let frames = f.s.frames(&f.ws, &f.alice, &rem.events).unwrap();
    let Event::ReactionChanged { reaction, .. } = &frames[0].event else {
        panic!()
    };
    assert_eq!((reaction.count, reaction.users.len()), (23, 20));
}

async fn reactors(c: &Client, conv: &str, ts: u64, emoji: &str, q: &str) -> common::http::Resp {
    c.get(&c.wpath(&format!(
        "/conversations/{conv}/messages/{ts}/reactions/{}{q}",
        parla_protocol::encode_emoji(emoji)
    )))
    .await
}

#[tokio::test]
async fn reactors_are_listed_paged_in_order() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "vote").await;
    for who in [&b, &c, &a] {
        who.react(&g.id, m.ts, ":+1:").await.expect(204);
    }
    b.react(&g.id, m.ts, "\u{1F389}").await.expect(204);
    let first = reactors(&c, &g.id, m.ts, ":+1:", "?limit=2")
        .await
        .expect(200)
        .json();
    assert_eq!(first["items"].as_array().unwrap().len(), 2);
    assert!(first["items"][0]["user"].is_string());
    assert!(first["items"][0]["at"].is_u64());
    let cur = first["next_cursor"].as_str().expect("more").to_owned();
    let rest = reactors(&c, &g.id, m.ts, ":+1:", &format!("?limit=2&cursor={cur}"))
        .await
        .expect(200)
        .json();
    assert_eq!(rest["items"].as_array().unwrap().len(), 1);
    assert!(rest["next_cursor"].is_null());
    let mut all: Vec<String> = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .chain(rest["items"].as_array().unwrap())
        .map(|x| x["user"].as_str().unwrap().to_owned())
        .collect();
    all.sort();
    let mut want = vec![a.user_id.clone(), b.user_id.clone(), c.user_id.clone()];
    want.sort();
    assert_eq!(all, want);
    // The other emoji has one reactor; an unused one has none.
    let one = reactors(&a, &g.id, m.ts, "\u{1F389}", "")
        .await
        .expect(200)
        .json();
    assert_eq!(one["items"].as_array().unwrap().len(), 1);
    let none = reactors(&a, &g.id, m.ts, "\u{1F680}", "")
        .await
        .expect(200)
        .json();
    assert!(none["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn reactors_need_read_access_and_a_live_message() {
    let srv = TestServer::start_clocked(clock()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let sec = a.create_channel("hush", "private", &[]).await;
    let m = a.post(&sec.id, "secret").await;
    a.react(&sec.id, m.ts, ":+1:").await.expect(204);
    reactors(&b, &sec.id, m.ts, ":+1:", "")
        .await
        .expect_error(404, ErrorCode::NotFound);
    reactors(&a, &sec.id, m.ts, ":nope", "")
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    reactors(&a, &sec.id, m.ts, ":+1:", "?limit=0")
        .await
        .expect(200);
    a.delete_message(&sec.id, m.ts).await.expect(204);
    reactors(&a, &sec.id, m.ts, ":+1:", "")
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Public channel: any workspace member reads the list.
    let g = a.conversation("general").await;
    let p = a.post(&g.id, "hello").await;
    a.react(&g.id, p.ts, ":+1:").await.expect(204);
    reactors(&b, &g.id, p.ts, ":+1:", "").await.expect(200);
}
