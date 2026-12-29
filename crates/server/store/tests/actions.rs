//! Action records: atomic with their change, read in commit order by cursor,
//! trimmed with an explicit error, on SQLite and on PostgreSQL (when
//! `PARLA_TEST_POSTGRES_URL` is set).

use std::sync::Arc;

use parla_server_ext::{ActionCursor, ActionError, Actor, NewAction};
use pg::TempDb;
use server_store::crypt::{MasterKeyProvider, SecretKey};
use server_store::*;
use test_support::pg;

/// One back end: opens (again) the same database.
pub(crate) struct Db {
    _dir: tempfile::TempDir,
    pg: Option<TempDb>,
    pub(crate) clock: Arc<ManualClock>,
}

impl Db {
    pub(crate) fn open(&self, source_address: bool) -> SqliteStorage {
        let opts = OpenOptions {
            clock: self.clock.clone(),
            limits: StoreLimits {
                record_source_address: source_address,
                ..StoreLimits::default()
            },
            ..OpenOptions::default()
        };
        match &self.pg {
            Some(db) => SqliteStorage::open_pg(&db.cfg, opts).expect("open pg"),
            None => SqliteStorage::open(self._dir.path().join("org.db"), opts).expect("open"),
        }
    }

    /// The data keys of this database.
    pub(crate) fn keys(&self, master: &SecretKey, previous: &[SecretKey]) -> MasterKeyProvider {
        let (master, previous) = (master.clone(), previous.to_vec());
        match &self.pg {
            Some(db) => MasterKeyProvider::open_pg(db.cfg.clone(), master, previous),
            None => MasterKeyProvider::open(self._dir.path().join("org.db"), master, previous),
        }
        .expect("open the data keys")
    }
}

pub(crate) fn backends() -> Vec<Db> {
    let new = |pg| Db {
        _dir: tempfile::tempdir().unwrap(),
        pg,
        clock: Arc::new(ManualClock::new(1_000_000_000)),
    };
    let mut all = vec![new(None)];
    if let Some(db) = TempDb::create() {
        all.push(new(Some(db)));
    }
    all
}

/// An id in the server's own form.
fn tid(n: u32) -> String {
    format!("th_{n:032x}")
}

fn action(n: u32) -> NewAction {
    NewAction::new("ext.demo.done", Actor::Operator, "thing", tid(n))
}

fn targets(page: &parla_server_ext::ActionPage) -> Vec<&str> {
    page.records
        .iter()
        .map(|r| r.action.target.id.as_str())
        .collect()
}

#[test]
fn an_export_record_with_odd_ids_is_kept_as_unknown() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        s.write(|t| {
            let actor = Actor::User("U-1".into());
            let a = export_action("export.requested", actor, "x-1", "workspace:acme-1", None);
            t.record_export(a)
        })
        .unwrap();
        let r = s.read_actions(None, 10).unwrap().records.remove(0).action;
        assert_eq!(r.target.id, "unknown");
        assert_eq!(r.workspace.as_deref(), Some("unknown"));
        assert_eq!(r.actor, Actor::User("unknown".into()));
    }
}

#[test]
fn a_write_that_rolls_back_leaves_no_record() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let r = s.write(|t| {
            t.conn.execute("UPDATE org SET name = 'Changed'", [])?;
            t.record(action(1))?;
            Err::<(), _>(StoreError::Conflict("no".into()))
        });
        assert!(r.is_err());
        assert_eq!(s.get_org().unwrap().name, "Acme");
        assert!(s.read_actions(None, 10).unwrap().records.is_empty());

        // Committed together, and the next record takes no hole.
        let c = s
            .write(|t| {
                t.conn.execute("UPDATE org SET name = 'Changed'", [])?;
                t.record(action(2))
            })
            .unwrap();
        assert_eq!(s.get_org().unwrap().name, "Changed");
        assert_eq!(c.actions, std::slice::from_ref(&c.value));
        assert_eq!(c.value.cursor.seq, 1);
        assert_eq!(s.read_actions(None, 10).unwrap().records, c.actions);
    }
}

#[test]
fn records_are_read_in_commit_order_after_a_cursor_and_after_reopening() {
    for db in backends() {
        let s = db.open(true);
        let org = s.create_org("Acme").unwrap().id;
        for n in 1..=5 {
            s.record_action(action(n)).unwrap();
        }
        let first = s.read_actions(None, 2).unwrap();
        assert_eq!(targets(&first), [tid(1), tid(2)]);
        assert!(first.has_more);
        assert!(first.records.iter().all(|r| r.org == org));
        // The process stops; the observer kept only its cursor, as text.
        let saved = first.cursor.to_string();
        drop(s);
        let s = db.open(true);
        let cursor: ActionCursor = saved.parse().unwrap();
        let rest = s.read_actions(Some(&cursor), 10).unwrap();
        assert_eq!(targets(&rest), [tid(3), tid(4), tid(5)]);
        assert!(!rest.has_more);
        // A repeated delivery carries the same ids.
        let again = s.read_actions(Some(&cursor), 10).unwrap();
        assert_eq!(again.records, rest.records);
        // At the head there is nothing and the cursor stays.
        let end = s.read_actions(Some(&rest.cursor), 10).unwrap();
        assert!(end.records.is_empty());
        assert_eq!(end.cursor, rest.cursor);
    }
}

#[test]
fn a_trimmed_or_foreign_cursor_is_an_error() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        for n in 1..=3 {
            s.record_action(action(n)).unwrap();
            db.clock.advance(10);
        }
        let start = s.read_actions(None, 1).unwrap().cursor;
        let at = s.read_actions(None, 2).unwrap().cursor;
        // Removes records 1 and 2.
        assert_eq!(s.trim_actions(1_000_000_020).unwrap(), 2);
        let err = s.read_actions(Some(&start), 10).unwrap_err();
        assert!(
            matches!(err, StoreError::CursorTrimmed { oldest: 3 }),
            "{err}"
        );
        assert_eq!(targets(&s.read_actions(None, 10).unwrap()), [tid(3)]);
        // A cursor at the last removed record misses nothing.
        assert_eq!(targets(&s.read_actions(Some(&at), 10).unwrap()), [tid(3)]);
        // Trimming everything still remembers where the log was.
        assert_eq!(s.trim_actions(u64::MAX).unwrap(), 1);
        assert!(s.read_actions(Some(&at), 10).is_err());
        assert_eq!(s.record_action(action(4)).unwrap().value.cursor.seq, 4);

        let ahead = ActionCursor {
            seq: 99,
            ..start.clone()
        };
        assert!(matches!(
            s.read_actions(Some(&ahead), 10),
            Err(StoreError::CursorUnknown)
        ));
        s.rotate_epoch().unwrap();
        assert!(matches!(
            s.read_actions(Some(&start), 10),
            Err(StoreError::CursorUnknown)
        ));
    }
}

#[test]
fn records_keep_ids_only_and_the_source_address_can_be_off() {
    for db in backends() {
        let mut full = action(1);
        full.source_ip = Some("192.0.2.7".parse().unwrap());
        full.device = Some(format!("dev_{:032x}", 1));
        full.ids.insert("role".into(), "admin".into());
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let kept = s.record_action(full.clone()).unwrap().value;
        assert_eq!(kept.action, full);
        assert_eq!(s.read_actions(None, 1).unwrap().records, [kept]);
        drop(s);

        let s = db.open(false);
        let r = s.record_action(full.clone()).unwrap().value;
        assert_eq!(r.action.source_ip, None);
        assert_eq!(r.action.device, full.device);

        for bad in REFUSED {
            for field in 0..5 {
                let mut a = action(2);
                match field {
                    0 => _ = a.ids.insert("name".into(), bad.into()),
                    1 => a.target.id = bad.into(),
                    2 => a.actor = Actor::User(bad.into()),
                    3 => a.device = Some(bad.into()),
                    _ => a.workspace = Some(bad.into()),
                }
                let err = s.record_action(a).unwrap_err();
                assert!(matches!(err, StoreError::InvalidRequest(_)), "{bad}: {err}");
                assert!(bad.is_empty() || !err.to_string().contains(bad));
            }
        }
        // A short lower-case word cannot be told from an enum value, and ids
        // in the server's form pass.
        for good in [
            "hello",
            "read_only",
            &format!("u_{:032x}", 7),
            &format!("dev_u_{:032x}", 7),
        ] {
            let mut a = action(2);
            a.ids.insert("name".into(), good.into());
            s.record_action(a).expect(good);
        }
        // Kinds and keys take no dot, so no file name or address fits them.
        for bad in [
            "192.0.2.7",
            "a b",
            "payroll_2026.xlsx",
            "x.192.0.2.7",
            "a.b",
        ] {
            let mut a = action(2);
            a.ids.insert(bad.into(), "admin".into());
            assert!(s.record_action(a).is_err(), "key {bad}");
            let mut a = action(2);
            a.target.kind = bad.into();
            assert!(s.record_action(a).is_err(), "kind {bad}");
        }
        assert!(matches!(
            "nonsense".parse::<ActionCursor>(),
            Err(ActionError::UnknownCursor)
        ));
    }
}

#[test]
fn a_record_keeps_its_counts() {
    for db in backends() {
        let mut full = action(1);
        full.counts.insert("messages".into(), 42);
        full.counts.insert("files".into(), 0);
        full.counts.insert("revisions".into(), u64::MAX);
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let kept = s.record_action(full.clone()).unwrap().value;
        assert_eq!(kept.action, full);
        let plain = s.record_action(action(2)).unwrap().value;
        assert!(plain.action.counts.is_empty());
        drop(s);
        let s = db.open(true);
        assert_eq!(s.read_actions(None, 10).unwrap().records, [kept, plain]);
    }
}

#[test]
fn counts_take_at_most_eight_names_under_the_key_rule() {
    let with = |names: &[&str]| {
        let mut a = action(1);
        a.counts = names.iter().map(|n| ((*n).to_owned(), 1)).collect();
        a.validate()
    };
    let eight = ["a", "b", "c", "d", "e", "f", "g", "h"];
    assert!(with(&eight).is_ok());
    assert!(with(&[&"k".repeat(128)]).is_ok());
    assert!(with(&[&eight[..], &["i"]].concat()).is_err());
    let long = "k".repeat(129);
    for bad in ["", "a b", "A", "a.b", "x.192.0.2.7", "a@b", long.as_str()] {
        assert!(with(&[bad]).is_err(), "{bad}");
    }
}

/// Content an extension must not be able to put in an id.
const REFUSED: [&str; 14] = [
    "report.pdf",
    "payroll-2026.xlsx",
    "Salary.cut.on.Monday",
    "xoxb-1234-abcdEFGH",
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln",
    "192.0.2.7",
    "2001:db8::7",
    "dir/report.pdf",
    "a b",
    "a@b.c",
    "a message text",
    "someone@example.com",
    "th_1",
    "",
];

#[test]
fn a_hyphen_is_allowed_only_in_the_extension_name_of_an_action() {
    let named = |name: &str| NewAction::new(name, Actor::System, "thing", tid(1)).validate();
    for good in ["ext.link-tools.done", "ext.tick_tock.a.b", "member.removed"] {
        assert!(named(good).is_ok(), "{good}");
    }
    for bad in ["ext.demo.done-x", "member-x.removed", "ext-x.demo.done"] {
        assert!(named(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_dotted_extension_name_may_hold_a_hyphen() {
    let named = |name: &str| NewAction::new(name, Actor::System, "thing", tid(1)).validate();
    assert!(named("ext.com.my-org.audit.done").is_ok());
    assert!(named("ext.com.my-org.audit.done-x").is_err());
}

#[test]
fn an_address_at_the_end_of_an_action_is_refused() {
    let named = |name: &str| NewAction::new(name, Actor::System, "thing", tid(1)).validate();
    for bad in [
        "ext.demo.10.0.0.1",
        "ext.tick.192.168.1.20",
        "ext.com.example.audit.10.0.0.1",
    ] {
        assert!(named(bad).is_err(), "{bad}");
    }
}

#[test]
fn a_cursor_from_before_a_restore_is_refused() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        for n in 1..=100 {
            s.record_action(action(n)).unwrap();
        }
        let early = s.read_actions(None, 40).unwrap().cursor;
        let late = s.read_actions(None, 1000).unwrap().cursor;
        // What restoring a backup taken at record 50 leaves, same epoch.
        s.write(|t| {
            t.conn.execute("DELETE FROM actions WHERE seq > 50", [])?;
            t.conn.execute("UPDATE action_state SET head = 50", [])?;
            Ok(())
        })
        .unwrap();
        assert!(matches!(
            s.read_actions(Some(&late), 10),
            Err(StoreError::CursorUnknown)
        ));
        for n in 201..=260 {
            s.record_action(action(n)).unwrap();
        }
        // Position 100 now holds another record: no silent gap.
        let r = s.read_actions(Some(&late), 10);
        assert!(matches!(r, Err(StoreError::CursorUnknown)), "{r:?}");
        // A cursor from before the backup still reads on.
        let kept: ActionCursor = early.to_string().parse().unwrap();
        let page = s.read_actions(Some(&kept), 1).unwrap();
        assert_eq!(targets(&page), [tid(41)]);
    }
}

#[test]
fn a_savepoint_that_rolls_back_drops_its_records_and_events() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let c = s
            .write(|t| {
                t.record(action(1))?;
                let inner = t.savepoint("inner_write", |t| {
                    t.record(action(2))?;
                    Err::<(), _>(StoreError::Conflict("no".into()))
                })?;
                assert!(inner.is_err());
                Ok(())
            })
            .unwrap();
        let ids: Vec<_> = c.actions.iter().map(|r| &r.action.target.id).collect();
        assert_eq!(ids, [&tid(1)]);
        assert_eq!(s.read_actions(None, 10).unwrap().records, c.actions);
    }
}

#[test]
fn a_mapped_or_joined_commit_keeps_its_records() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let a = s.record_action(action(1)).unwrap();
        let b = s.record_action(action(2)).unwrap();
        let both = a.map(|_| ()).and(b.map(|_| ()));
        assert_eq!(both.actions.len(), 2);
    }
}

/// `cargo nextest run -p server_store --run-ignored only -E 'test(cost)' --no-capture`.
#[test]
#[ignore = "a measurement, not a check"]
fn cost_of_one_record() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let back_end = if db.pg.is_some() {
            "postgres"
        } else {
            "sqlite"
        };
        let run = |record: bool| {
            let mut us = vec![];
            for n in 0..2000 {
                let t0 = std::time::Instant::now();
                s.write(|t| {
                    t.conn.execute("UPDATE org SET name = 'Acme'", [])?;
                    if record {
                        t.record(action(n))?;
                    }
                    Ok(())
                })
                .unwrap();
                us.push(t0.elapsed().as_secs_f64() * 1e6);
            }
            us.sort_by(f64::total_cmp);
            us[us.len() / 2]
        };
        let (mut without, mut with) = (vec![], vec![]);
        for _ in 0..3 {
            without.push(run(false));
            with.push(run(true));
        }
        println!("{back_end}: median us without {without:.0?}, with {with:.0?}");
    }
}

#[test]
fn an_id_in_another_form_never_stops_an_administrative_change() {
    for db in backends() {
        let s = db.open(true);
        let seed = seed_demo(&s).unwrap();
        let (ws, alice, bob) = (&seed.workspace, &seed.users[0].id, &seed.users[1].id);
        // As an import that kept the ids of its source leaves it.
        s.write(|t| {
            t.conn.execute(
                "INSERT INTO users (id, handle, created) VALUES ('u_1', 'dave', 1)",
                [],
            )?;
            t.conn.execute(
                "INSERT INTO memberships (workspace, user, role, joined)
                 VALUES (?1, 'u_1', 'member', 1)",
                [ws],
            )?;
            Ok(())
        })
        .unwrap();
        let role = |actor: &str, target: &str, role: &str| {
            let change = MemberChange {
                role: Some(role.into()),
                ..MemberChange::default()
            };
            let done = s.change_member(ws, actor, target, change).unwrap();
            assert_eq!(done.value.role, role);
            let [r] = done.actions.as_slice() else {
                panic!("{:?}", done.actions);
            };
            assert_eq!(r.action.action, "member.role_changed");
            assert_eq!(r.action.ids["new_role"], role);
            (r.action.actor.clone(), r.action.target.id.clone())
        };
        let user = |id: &str| Actor::User(id.to_owned());
        assert_eq!(role(alice, "u_1", "admin"), (user(alice), "unknown".into()));
        assert_eq!(role("u_1", bob, "guest"), (user("unknown"), bob.clone()));
    }
}
