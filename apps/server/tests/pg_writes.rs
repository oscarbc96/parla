//! Concurrent writers on one PostgreSQL database (`PARLA_TEST_POSTGRES_URL`):
//! the write lock keeps `seq` gapless and `ts` increasing however many pool
//! connections write at once. One server process per database.

#[path = "common/pg.rs"]
mod pg;

use std::sync::{Arc, Mutex};

use parla_protocol::*;
use parla_server::store::*;
use pg::TempDb;

fn node(db: &TempDb, clock: &Arc<ManualClock>, migrate: bool) -> Arc<SqlStorage> {
    Arc::new(
        SqlStorage::open_pg(
            &db.cfg,
            OpenOptions {
                migrate,
                ..OpenOptions::default().with_clock(clock.clone())
            },
        )
        .unwrap(),
    )
}

fn user(h: &str) -> NewUser {
    NewUser {
        handle: h.into(),
        display_name: h.into(),
        ..NewUser::default()
    }
}

struct Fixture {
    ws: String,
    alice: String,
    bob: String,
    general: String,
}

fn setup(s: &SqlStorage) -> Fixture {
    s.create_org("Acme").unwrap();
    let ws = s.create_workspace("Main").unwrap().id;
    let mut ids = vec![];
    for h in ["alice", "bob"] {
        let u = s.create_user(user(h)).unwrap();
        s.add_workspace_member(&ws, &u.id, "member").unwrap();
        ids.push(u.id);
    }
    let general = s
        .create_conversation(
            &ws,
            &ids[0],
            CreateConversation {
                kind: Some(ConversationKind::Channel),
                name: Some("general".into()),
                member_ids: vec![ids[1].clone()],
                ..Default::default()
            },
        )
        .unwrap()
        .value
        .id;
    Fixture {
        ws,
        alice: ids[0].clone(),
        bob: ids[1].clone(),
        general,
    }
}

#[test]
fn concurrent_writers_allocate_gapless_seq_and_increasing_ts_through_the_write_lock() {
    let Some(db) = TempDb::create() else { return };
    // The clock never moves, the worst case for `ts = max(now, last_ts + 1)`.
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let n1 = node(&db, &clock, true);
    let f = setup(&n1);
    let tss = Mutex::new(vec![]);
    std::thread::scope(|sc| {
        for (i, (n, who)) in [
            (&n1, &f.alice),
            (&n1, &f.bob),
            (&n1, &f.bob),
            (&n1, &f.alice),
        ]
        .into_iter()
        .enumerate()
        {
            let (f, tss) = (&f, &tss);
            sc.spawn(move || {
                for k in 0..25 {
                    let m = n
                        .post_message(
                            &f.ws,
                            who,
                            &f.general,
                            PostMessage::text(format!("{i}-{k}")),
                        )
                        .unwrap();
                    tss.lock().unwrap().push(m.value.ts);
                }
            });
        }
    });
    let mut tss = tss.into_inner().unwrap();
    let n = tss.len();
    tss.sort();
    tss.dedup();
    assert_eq!(tss.len(), n, "a ts was allocated twice");
    assert!(
        tss.windows(2).all(|w| w[1] == w[0] + 1),
        "ts is not contiguous"
    );
    let head = n1.log_head(&f.ws).unwrap();
    let rows = n1.events_raw(&f.ws, 0, 10_000).unwrap();
    assert!(rows.iter().map(|e| e.seq).eq(1..=head), "seq has a gap");
    // Commit order is seq order: the posts appear with increasing ts.
    let posted: Vec<u64> = rows
        .iter()
        .filter(|e| e.kind == "message_posted")
        .map(|e| e.payload["ts"].as_u64().unwrap())
        .collect();
    assert_eq!(posted.len(), 100);
    assert!(posted.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn a_failed_write_leaves_no_hole_in_seq() {
    let Some(db) = TempDb::create() else { return };
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let s = node(&db, &clock, true);
    let f = setup(&s);
    let before = s.log_head(&f.ws).unwrap();
    // Two events are emitted, then the third statement fails: nothing may stay.
    let r = s.add_members(
        &f.ws,
        &f.alice,
        &f.general,
        &[f.bob.clone(), "u_nobody".into()],
    );
    assert!(r.is_err());
    assert_eq!(s.log_head(&f.ws).unwrap(), before);
    s.post_message(&f.ws, &f.alice, &f.general, PostMessage::text("x"))
        .unwrap();
    let rows = s.events_raw(&f.ws, 0, 10_000).unwrap();
    assert!(
        rows.iter()
            .map(|e| e.seq)
            .eq(1..=s.log_head(&f.ws).unwrap())
    );
}
