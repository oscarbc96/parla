//! A retention run that a restart cuts leaves its count for the next run, on
//! SQLite and on PostgreSQL (when `PARLA_TEST_POSTGRES_URL` is set).

use protocol::{ConversationKind, CreateConversation};
use server_store::*;
use test_support::new_user;

use crate::actions::backends;

const DAY: u64 = 86_400_000_000;
const MESSAGES: usize = PURGE_BATCH + 200;

#[test]
fn a_run_cut_by_a_restart_is_counted_in_the_record_of_the_next_one() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let ws = s.create_workspace("Main").unwrap().id;
        let boss = s.create_user(new_user("boss")).unwrap().id;
        s.add_workspace_member(&ws, &boss, "member").unwrap();
        let plans = CreateConversation {
            kind: Some(ConversationKind::Channel),
            name: Some("plans".into()),
            ..Default::default()
        };
        let conv = s.create_conversation(&ws, &boss, plans).unwrap().value.id;
        s.write(|t| {
            for n in 1..=MESSAGES {
                t.conn.execute(
                    &format!(
                        "INSERT INTO messages (conversation, ts, uuid, author, text)
                         VALUES ('{conv}', {n}, 'm{n}', '{boss}', 'old')"
                    ),
                    [],
                )?;
            }
            Ok(())
        })
        .unwrap();
        let count = |s: &SqliteStorage| -> i64 {
            s.read(|c| {
                Ok(c.query_row(
                    &format!("SELECT COUNT(*) FROM messages WHERE conversation = '{conv}'"),
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap()
        };
        let applied = |s: &SqliteStorage| {
            let mut r = s.read_actions(None, 1000).unwrap().records;
            r.retain(|r| r.action.action == "retention.applied");
            r
        };
        let all = count(&s);
        s.set_conversation_retention(&conv, Some(30)).unwrap();
        db.clock.advance(35 * DAY);

        // The server stops after the first batch, before the end of the run.
        assert_eq!(s.purge_retention().unwrap().value, PURGE_BATCH);
        assert!(applied(&s).is_empty());
        assert_eq!(count(&s), all - PURGE_BATCH as i64);
        drop(s);

        let s = db.open(true);
        assert!(s.purge_retention().unwrap().value < PURGE_BATCH);
        assert!(!s.record_retention_run().unwrap().value);
        assert_eq!(count(&s), 0);
        let records = applied(&s);
        assert_eq!(records.len(), 1);
        let a = &records[0].action;
        assert_eq!(
            (a.target.kind.as_str(), &a.target.id),
            ("conversation", &conv)
        );
        assert_eq!(a.counts.get("messages"), Some(&(all as u64)));

        // It is counted once.
        s.record_retention_run().unwrap();
        assert_eq!(applied(&s).len(), 1);
    }
}
