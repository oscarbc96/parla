//! Reactions of the same time are ordered by byte on both back ends, whatever
//! the locale of a PostgreSQL database says: the entries by emoji and the
//! people by id, which also decides who is among the first 20. History, the
//! live `reaction_changed` frame and the list of reactors agree.

use std::sync::Arc;

use protocol::{ConversationKind, CreateConversation, Event, HistoryQuery, PostMessage, Reaction};
use server_store::{OpenOptions, SqlStorage, Storage};

use test_support as common;

/// In byte order. A locale compare puts `u_B` last and `u_a_1` before `u_a2`.
const USERS: [&str; 4] = ["u_B", "u_a", "u_a2", "u_a_1"];
/// In byte order. A locale compare puts `:a_1:` first.
const EMOJI: [&str; 2] = [":a2:", ":a_1:"];

/// Posts a message and reacts to it with `insert`, which writes rows with
/// ids of the test's choosing and one time for all of them.
fn check(s: &SqlStorage, insert: &mut dyn FnMut(&str, i64, &str, &str)) {
    s.create_org("Acme").unwrap();
    let ws = s.create_workspace("Main").unwrap().id;
    let alice = s.create_user(common::new_user("alice")).unwrap().id;
    s.add_workspace_member(&ws, &alice, "member").unwrap();
    let conv = s
        .create_conversation(
            &ws,
            &alice,
            CreateConversation {
                kind: Some(ConversationKind::Channel),
                name: Some("order".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .value
        .id;
    let post = |text: &str| {
        s.post_message(&ws, &alice, &conv, PostMessage::text(text))
            .unwrap()
            .value
            .ts
    };
    let (small, big) = (post("small"), post("big"));
    // One `reaction_changed` event per entry; frames are built from the rows
    // as they are when read, so they show the reactions inserted below.
    for (ts, emoji) in [(small, EMOJI[0]), (small, EMOJI[1]), (big, EMOJI[0])] {
        s.add_reaction(&ws, &alice, &conv, ts, emoji).unwrap();
        s.remove_reaction(&ws, &alice, &conv, ts, emoji).unwrap();
    }
    // Inserted backwards, so no order comes from the insertion.
    for emoji in EMOJI.iter().rev() {
        for user in USERS.iter().rev() {
            insert(&conv, small as i64, emoji, user);
        }
    }
    // 21 people: `u_B` is first by byte, and past the limit by locale.
    let many: Vec<String> = std::iter::once("u_B".to_owned())
        .chain((0..20).map(|i| format!("u_a{i:02}")))
        .collect();
    for user in many.iter().rev() {
        insert(&conv, big as i64, EMOJI[0], user);
    }

    let page = s
        .history(&ws, &alice, &conv, &HistoryQuery::default())
        .unwrap();
    let of = |ts| {
        &page
            .messages
            .iter()
            .find(|m| m.ts == ts)
            .expect("the message")
            .reactions
    };
    let got: Vec<(&str, Vec<&str>)> = of(small)
        .iter()
        .map(|r| (&*r.emoji, r.users.iter().map(String::as_str).collect()))
        .collect();
    let want: Vec<(&str, Vec<&str>)> = EMOJI.iter().map(|e| (*e, USERS.to_vec())).collect();
    assert_eq!(got, want);
    assert_eq!(of(big)[0].users, many[..20]);
    assert_eq!(of(big)[0].count, 21);

    let events = s.events_raw(&ws, 0, 1000).unwrap();
    let live: Vec<(u64, Reaction)> = s
        .frames(&ws, &alice, &events)
        .unwrap()
        .into_iter()
        .filter_map(|f| match f.event {
            Event::ReactionChanged { ts, reaction, .. } => Some((ts, reaction)),
            _ => None,
        })
        .collect();
    assert_eq!(live.len(), 6);
    for (ts, frame) in live {
        let history = of(ts)
            .iter()
            .find(|r| r.emoji == frame.emoji)
            .expect("the entry");
        assert_eq!(&frame, history);
    }

    // Pages small enough that the cursor falls between tied ids.
    let listed = |ts, emoji: &str, limit| {
        let mut users = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page = s
                .list_reactors(
                    &ws,
                    &alice,
                    &conv,
                    ts,
                    emoji,
                    cursor.as_deref(),
                    Some(limit),
                )
                .unwrap();
            users.extend(page.items.into_iter().map(|r| r.user));
            // A cursor that does not advance must fail, not loop.
            assert!(users.len() <= many.len(), "{users:?}");
            cursor = page.next_cursor;
            if cursor.is_none() {
                return users;
            }
        }
    };
    for emoji in EMOJI {
        assert_eq!(listed(small, emoji, 1), USERS);
    }
    for limit in [1, 20, 50] {
        assert_eq!(listed(big, EMOJI[0], limit), many);
    }
}

#[test]
fn sqlite_orders_reactions_by_byte() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    let clock = Arc::new(server_store::ManualClock::new(1_000_000_000));
    let s = SqlStorage::open(&path, common::open_opts(&clock)).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    check(&s, &mut |conv, ts, emoji, user| {
        db.execute(
            "INSERT INTO reactions (conversation, ts, emoji, user, created)
             VALUES (?1, ?2, ?3, ?4, 1)",
            rusqlite::params![conv, ts, emoji, user],
        )
        .unwrap();
    });
}

#[test]
fn postgres_orders_reactions_by_byte() {
    let Some(db) = common::pg::TempDb::create() else {
        return;
    };
    let s = SqlStorage::open_pg(&db.cfg, OpenOptions::default()).unwrap();
    let mut c = db.cfg.connect().unwrap();
    // Without a locale that differs from byte order this test proves nothing.
    let bytewise: bool = c.query_one("SELECT 'u_B' < 'u_a'", &[]).unwrap().get(0);
    assert!(!bytewise, "the test database compares by byte");
    check(&s, &mut |conv, ts, emoji, user| {
        c.execute(
            "INSERT INTO reactions (conversation, ts, emoji, \"user\", created)
             VALUES ($1, $2, $3, $4, 1)",
            &[&conv, &ts, &emoji, &user],
        )
        .unwrap();
    });
}
