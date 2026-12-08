use crate::common;

use common::*;
use parla_protocol::{EditMessage, ErrorCode, HistoryQuery, MessageKind, PostMessage};
use parla_server::store::{ManualClock, Perms, SqliteStorage, Storage, StoreError};
use rusqlite::Connection;
use std::sync::Arc;

#[test]
fn migrations_apply_reopen_and_refuse_newer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("o.db");
    let clock = Arc::new(ManualClock::new(5));
    {
        let s = SqliteStorage::open(&path, open_opts(&clock)).unwrap();
        s.create_org("Acme").unwrap();
        let info = s.schema_info().unwrap();
        assert_eq!(info.version, 1);
        assert_eq!(info.min_binary, 1);
    }
    // Reopening is a no-op and keeps data.
    let v1 = {
        let s = SqliteStorage::open(&path, open_opts(&clock)).unwrap();
        assert_eq!(s.get_org().unwrap().name, "Acme");
        s.schema_info().unwrap().version
    };
    // Without migrating, an up-to-date database opens.
    let mut o = open_opts(&clock);
    o.migrate = false;
    assert_eq!(
        SqliteStorage::open(&path, o)
            .unwrap()
            .schema_info()
            .unwrap()
            .version,
        v1
    );
    // A database that needs a newer binary is refused.
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE schema_meta SET min_binary = 99", [])
        .unwrap();
    match SqliteStorage::open(&path, open_opts(&clock)) {
        Err(StoreError::SchemaTooNew { required, binary }) => {
            assert_eq!(required, 99);
            assert!(binary < 99);
        }
        Err(e) => panic!("wrong error {e:?}"),
        Ok(_) => panic!("opened"),
    }
}

#[test]
fn empty_file_without_migrate_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(5));
    let mut o = open_opts(&clock);
    o.migrate = false;
    let r = SqliteStorage::open(dir.path().join("o.db"), o);
    assert!(matches!(r, Err(StoreError::NeedsMigration { .. })));
}

#[test]
fn org_and_epoch() {
    let f = fx();
    let org = f.s.get_org().unwrap();
    assert!(org.epoch.starts_with("e_"));
    assert_eq!(f.s.epoch().unwrap(), org.epoch);
    assert!(matches!(
        f.s.create_org("again"),
        Err(StoreError::Conflict(_))
    ));
    let e2 = f.s.rotate_epoch().unwrap();
    assert_ne!(e2, org.epoch);
}

#[test]
fn ids_have_type_prefixes() {
    let f = fx();
    assert!(f.ws.starts_with("w_"));
    assert!(f.alice.starts_with("u_"));
    let c = f.channel("general", &[]);
    assert!(c.id.starts_with("c_"));
    let m = f.post(&f.alice, &c.id, "hi");
    assert!(m.uuid.starts_with("m_"));
}

#[test]
fn duplicate_handle_is_conflict() {
    let f = fx();
    assert!(matches!(
        f.s.create_user(new_user("alice")),
        Err(StoreError::Conflict(_))
    ));
}

#[test]
fn post_edit_delete() {
    let f = fx();
    let c = f.channel("general", &[&f.bob]);
    let m = f.post(&f.alice, &c.id, "hello");
    assert_eq!(m.text, "hello");
    assert_eq!(m.author.as_deref(), Some(f.alice.as_str()));
    // Post to a channel by a non-member.
    let r =
        f.s.post_message(&f.ws, &f.carol, &c.id, PostMessage::text("x"));
    assert_eq!(r.unwrap_err().code(), ErrorCode::NotMember);

    let p = Perms::default();
    let e =
        f.s.edit_message(
            &f.ws,
            &f.alice,
            &c.id,
            m.ts,
            EditMessage {
                text: Some("hello2".into()),
                ..Default::default()
            },
            &p,
        )
        .unwrap();
    assert_eq!(e.value.text, "hello2");
    assert!(e.value.edited.is_some());
    // Not the author.
    let r = f.s.edit_message(
        &f.ws,
        &f.bob,
        &c.id,
        m.ts,
        EditMessage {
            text: Some("x".into()),
            ..Default::default()
        },
        &p,
    );
    assert_eq!(r.unwrap_err().code(), ErrorCode::Forbidden);
    let allow = Perms {
        can_edit_any: true,
        ..Perms::default()
    };
    f.s.edit_message(
        &f.ws,
        &f.bob,
        &c.id,
        m.ts,
        EditMessage {
            text: Some("by bob".into()),
            ..Default::default()
        },
        &allow,
    )
    .unwrap();
    // Edit window.
    let win = Perms {
        edit_window_us: Some(10),
        ..Perms::default()
    };
    f.clock.advance(1000);
    let r = f.s.edit_message(
        &f.ws,
        &f.alice,
        &c.id,
        m.ts,
        EditMessage {
            text: Some("late".into()),
            ..Default::default()
        },
        &win,
    );
    assert_eq!(r.unwrap_err().code(), ErrorCode::Forbidden);

    // Delete by a non-author.
    let r = f.s.delete_message(&f.ws, &f.bob, &c.id, m.ts, &p);
    assert_eq!(r.unwrap_err().code(), ErrorCode::Forbidden);
    f.s.delete_message(&f.ws, &f.alice, &c.id, m.ts, &p)
        .unwrap();
    assert_eq!(
        f.s.get_message(&f.ws, &f.alice, &c.id, m.ts)
            .unwrap_err()
            .code(),
        ErrorCode::NotFound
    );
    let h =
        f.s.history(&f.ws, &f.alice, &c.id, &HistoryQuery::default())
            .unwrap();
    assert!(h.messages.is_empty());
}

#[test]
fn validation() {
    let f = fx();
    let c = f.channel("general", &[]);
    let r =
        f.s.post_message(&f.ws, &f.alice, &c.id, PostMessage::default());
    assert_eq!(r.unwrap_err().code(), ErrorCode::InvalidRequest);
    let big = "x".repeat(200_000);
    let r =
        f.s.post_message(&f.ws, &f.alice, &c.id, PostMessage::text(big));
    assert_eq!(r.unwrap_err().code(), ErrorCode::TooLarge);
    let r = f.s.get_message(&f.ws, &f.alice, &c.id, 42);
    assert_eq!(r.unwrap_err().code(), ErrorCode::NotFound);
}

#[test]
fn history_paging_both_directions_and_around() {
    let f = fx();
    let c = f.channel("general", &[]);
    let mut ts = vec![];
    for i in 0..10 {
        ts.push(f.post(&f.alice, &c.id, &format!("m{i}")).ts);
    }
    let q = |before, after, limit| HistoryQuery {
        before,
        after,
        around: None,
        limit,
    };
    let page =
        f.s.history(&f.ws, &f.alice, &c.id, &q(None, None, Some(4)))
            .unwrap();
    let got: Vec<u64> = page.messages.iter().map(|m| m.ts).collect();
    assert_eq!(got, vec![ts[9], ts[8], ts[7], ts[6]]);
    assert!(page.has_more);
    // Older page.
    let page =
        f.s.history(&f.ws, &f.alice, &c.id, &q(Some(ts[6]), None, Some(4)))
            .unwrap();
    let got: Vec<u64> = page.messages.iter().map(|m| m.ts).collect();
    assert_eq!(got, vec![ts[5], ts[4], ts[3], ts[2]]);
    assert!(page.has_more);
    let page =
        f.s.history(&f.ws, &f.alice, &c.id, &q(Some(ts[2]), None, Some(4)))
            .unwrap();
    assert_eq!(page.messages.len(), 2);
    assert!(!page.has_more);
    // Newer than a known message (strictly after), newest first.
    let page =
        f.s.history(&f.ws, &f.alice, &c.id, &q(None, Some(ts[7]), Some(50)))
            .unwrap();
    let got: Vec<u64> = page.messages.iter().map(|m| m.ts).collect();
    assert_eq!(got, vec![ts[9], ts[8]]);
    assert!(!page.has_more);
    // Between.
    let page =
        f.s.history(&f.ws, &f.alice, &c.id, &q(Some(ts[6]), Some(ts[3]), None))
            .unwrap();
    assert_eq!(page.messages.len(), 2);
    // Around.
    let a =
        f.s.history_around(&f.ws, &f.alice, &c.id, ts[5], Some(5))
            .unwrap();
    let got: Vec<u64> = a.messages.iter().map(|m| m.ts).collect();
    assert_eq!(got, vec![ts[7], ts[6], ts[5], ts[4], ts[3]]);
    assert!(a.has_more_before && a.has_more_after);
    let a =
        f.s.history_around(&f.ws, &f.alice, &c.id, ts[0], Some(5))
            .unwrap();
    assert_eq!(a.messages.len(), 5);
    assert!(!a.has_more_before && a.has_more_after);
    // Limit is capped.
    let page =
        f.s.history(&f.ws, &f.alice, &c.id, &q(None, None, Some(100_000)))
            .unwrap();
    assert_eq!(page.messages.len(), 10);
}

#[test]
fn thread_replies_hidden_unless_broadcast_and_tombstone_rule() {
    let f = fx();
    let c = f.channel("general", &[&f.bob]);
    let root = f.post(&f.alice, &c.id, "root");
    let reply =
        f.s.post_message(
            &f.ws,
            &f.bob,
            &c.id,
            PostMessage {
                text: Some("r1".into()),
                thread_root: Some(root.ts),
                ..Default::default()
            },
        )
        .unwrap()
        .value;
    let bcast =
        f.s.post_message(
            &f.ws,
            &f.bob,
            &c.id,
            PostMessage {
                text: Some("r2".into()),
                thread_root: Some(root.ts),
                broadcast: true,
                ..Default::default()
            },
        )
        .unwrap()
        .value;
    let h =
        f.s.history(&f.ws, &f.alice, &c.id, &HistoryQuery::default())
            .unwrap();
    let got: Vec<u64> = h.messages.iter().map(|m| m.ts).collect();
    assert_eq!(got, vec![bcast.ts, root.ts]);
    assert!(!got.contains(&reply.ts));
    let r = f.s.get_message(&f.ws, &f.alice, &c.id, root.ts).unwrap();
    assert_eq!(r.reply_count, 2);
    assert_eq!(r.latest_reply, Some(bcast.ts));
    assert_eq!(r.reply_users, vec![f.bob.clone()]);

    // Deleting a root with replies leaves a tombstone.
    let p = Perms::default();
    f.s.delete_message(&f.ws, &f.alice, &c.id, root.ts, &p)
        .unwrap();
    let t = f.s.get_message(&f.ws, &f.alice, &c.id, root.ts).unwrap();
    assert_eq!(t.kind, MessageKind::Deleted);
    assert!(t.content.is_none());
    assert_eq!(t.text, "");
    let h =
        f.s.history(&f.ws, &f.alice, &c.id, &HistoryQuery::default())
            .unwrap();
    assert_eq!(h.messages.len(), 2);
    assert_eq!(h.messages[1].kind, MessageKind::Deleted);
    // Editing a tombstone is not possible.
    let r = f.s.edit_message(
        &f.ws,
        &f.alice,
        &c.id,
        root.ts,
        EditMessage {
            text: Some("x".into()),
            ..Default::default()
        },
        &p,
    );
    assert_eq!(r.unwrap_err().code(), ErrorCode::NotFound);
    // Deleting the replies removes the tombstone too.
    f.s.delete_message(&f.ws, &f.bob, &c.id, reply.ts, &p)
        .unwrap();
    assert!(f.s.get_message(&f.ws, &f.alice, &c.id, root.ts).is_ok());
    f.s.delete_message(&f.ws, &f.bob, &c.id, bcast.ts, &p)
        .unwrap();
    assert_eq!(
        f.s.get_message(&f.ws, &f.alice, &c.id, root.ts)
            .unwrap_err()
            .code(),
        ErrorCode::NotFound
    );
    let h =
        f.s.history(&f.ws, &f.alice, &c.id, &HistoryQuery::default())
            .unwrap();
    assert!(h.messages.is_empty());
}

#[test]
fn idempotent_post() {
    let f = fx();
    let c = f.channel("general", &[&f.bob]);
    let post = |text: &str| PostMessage {
        text: Some(text.into()),
        client_msg_id: Some("k1".into()),
        ..Default::default()
    };
    let a =
        f.s.post_message(&f.ws, &f.alice, &c.id, post("one"))
            .unwrap();
    assert!(!a.replayed && !a.events.is_empty());
    let b =
        f.s.post_message(&f.ws, &f.alice, &c.id, post("one"))
            .unwrap();
    assert!(b.replayed && b.events.is_empty());
    assert_eq!(a.value, b.value);
    assert_eq!(a.value.client_msg_id.as_deref(), Some("k1"));
    let r = f.s.post_message(&f.ws, &f.alice, &c.id, post("two"));
    assert_eq!(r.unwrap_err().code(), ErrorCode::IdempotencyMismatch);
    // Same key, another user: a different key space.
    let o = f.s.post_message(&f.ws, &f.bob, &c.id, post("two")).unwrap();
    assert_ne!(o.value.ts, a.value.ts);
    let h =
        f.s.history(&f.ws, &f.alice, &c.id, &HistoryQuery::default())
            .unwrap();
    assert_eq!(h.messages.len(), 2);
    // Trimming old keys makes the key reusable.
    f.clock.advance(10_000);
    assert_eq!(f.s.trim_idempotency(f.clock.now_us() + 1).unwrap(), 2);
}

#[test]
fn conversations_membership() {
    let f = fx();
    let pubc = f.channel("general", &[]);
    let privc = f.private("secret", &[&f.bob]);
    assert_eq!(pubc.member_count, Some(1));
    assert!(privc.is_member);
    // Name clash.
    let r = f.s.create_conversation(
        &f.ws,
        &f.bob,
        parla_protocol::CreateConversation {
            name: Some("General".into()),
            kind: Some(parla_protocol::ConversationKind::Channel),
            ..Default::default()
        },
    );
    assert_eq!(r.unwrap_err().code(), ErrorCode::Conflict);
    // Carol cannot see the private one.
    assert_eq!(
        f.s.get_conversation(&f.ws, &f.carol, &privc.id)
            .unwrap_err()
            .code(),
        ErrorCode::NotFound
    );
    assert_eq!(
        f.s.join_conversation(&f.ws, &f.carol, &privc.id)
            .unwrap_err()
            .code(),
        ErrorCode::NotFound
    );
    assert_eq!(
        f.s.history(&f.ws, &f.carol, &privc.id, &HistoryQuery::default())
            .unwrap_err()
            .code(),
        ErrorCode::NotFound
    );
    // But the public one is joinable and listed as such.
    let j: Vec<_> =
        f.s.list_joinable(&f.ws, &f.carol)
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect();
    assert_eq!(j, vec![pubc.id.clone()]);
    assert!(f.s.list_conversations(&f.ws, &f.carol).unwrap().is_empty());
    let joined = f.s.join_conversation(&f.ws, &f.carol, &pubc.id).unwrap();
    assert!(joined.value.is_member);
    assert_eq!(joined.value.member_count, Some(2));
    // Joining twice is a no-op.
    assert!(
        f.s.join_conversation(&f.ws, &f.carol, &pubc.id)
            .unwrap()
            .events
            .is_empty()
    );
    let mut m = f.s.conversation_members(&f.ws, &f.alice, &pubc.id).unwrap();
    m.sort();
    let mut want = vec![f.alice.clone(), f.carol.clone()];
    want.sort();
    assert_eq!(m, want);
    f.s.leave_conversation(&f.ws, &f.carol, &pubc.id).unwrap();
    assert!(f.s.list_conversations(&f.ws, &f.carol).unwrap().is_empty());
    assert_eq!(
        f.s.leave_conversation(&f.ws, &f.carol, &pubc.id)
            .unwrap_err()
            .code(),
        ErrorCode::NotMember
    );
    // Direct conversations are found, not duplicated.
    let d1 =
        f.s.open_direct(&f.ws, &f.alice, std::slice::from_ref(&f.bob))
            .unwrap()
            .value;
    let d2 =
        f.s.open_direct(&f.ws, &f.bob, std::slice::from_ref(&f.alice))
            .unwrap();
    assert_eq!(d1.id, d2.value.id);
    assert!(d2.events.is_empty());
    assert_eq!(d1.peer.as_deref(), Some(f.bob.as_str()));
}

#[test]
fn read_markers_and_unread() {
    let f = fx();
    let c = f.channel("general", &[&f.bob]);
    let a = f.s.get_conversation(&f.ws, &f.bob, &c.id).unwrap();
    assert!(!a.unread);
    let m1 = f.post(&f.alice, &c.id, "one");
    let m2 = f.post(&f.alice, &c.id, "two");
    let b = f.s.get_conversation(&f.ws, &f.bob, &c.id).unwrap();
    assert!(b.unread);
    assert_eq!(b.latest, Some(m2.ts));
    // The author's own posts are not unread to them.
    assert!(!f.s.get_conversation(&f.ws, &f.alice, &c.id).unwrap().unread);
    let r = f.s.set_read_marker(&f.ws, &f.bob, &c.id, m2.ts).unwrap();
    assert!(!r.value.unread);
    assert_eq!(r.events.len(), 1);
    assert_eq!(f.s.get_read_marker(&f.ws, &f.bob, &c.id).unwrap().ts, m2.ts);
    // Mark unread: backwards.
    let r = f.s.set_read_marker(&f.ws, &f.bob, &c.id, m1.ts).unwrap();
    assert!(r.value.unread);
    // Not a member.
    assert_eq!(
        f.s.set_read_marker(&f.ws, &f.carol, &c.id, 1)
            .unwrap_err()
            .code(),
        ErrorCode::NotMember
    );
}

#[tokio::test]
async fn async_wrapper_runs_off_the_runtime() {
    let f = fx();
    let c = f.channel("general", &[]);
    let (s, ws, u, cid) = (f.s.clone(), f.ws.clone(), f.alice.clone(), c.id.clone());
    let m = parla_server::store::blocking(&s, move |s| {
        s.post_message(&ws, &u, &cid, PostMessage::text("hi"))
    })
    .await
    .unwrap();
    assert_eq!(m.value.text, "hi");
}
