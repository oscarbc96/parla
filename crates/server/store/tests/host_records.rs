//! The records of changes made on the host with the command line, on SQLite
//! and on PostgreSQL (when `PARLA_TEST_POSTGRES_URL` is set): one for each
//! change, by the operator, in the transaction of the change.

use parla_server_ext::{ActionRecord, Actor, Outcome};
use server_store::crypt::SecretKey;
use server_store::*;
use test_support::new_user;

use crate::actions::{Db, backends};

struct World {
    s: SqliteStorage,
    ws: String,
    labs: String,
    bob: String,
}

impl World {
    /// An owner of two workspaces, and bob, who is in the second one only and
    /// has a personal token.
    fn new(db: &Db) -> Self {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let boss = NewUser {
            org_role: "owner".into(),
            ..new_user("boss")
        };
        let (boss, ws) = s.setup_owner("Main", boss, "phc", None).unwrap().value;
        let labs = s.create_workspace_as(&boss.id, true, "Labs").unwrap();
        let labs = labs.value.0.id;
        let bob = s.create_user(new_user("bob")).unwrap().id;
        s.add_workspace_member(&labs, &bob, "member").unwrap();
        s.write(|t| {
            t.conn.execute(
                &format!(
                    "INSERT INTO pats (id, user, name, prefix, hash, scopes, expires, created)
                     VALUES ('pat_{:032x}', '{bob}', 'n', 'p', 'h', 'chat', {}, 1)",
                    1,
                    1_u64 << 60
                ),
                [],
            )?;
            Ok(())
        })
        .unwrap();
        Self { s, ws, labs, bob }
    }

    fn all(&self) -> Vec<ActionRecord> {
        self.s.read_actions(None, 1000).unwrap().records
    }

    /// `action kind:target @workspace` of what `change` recorded, all of it
    /// done by the operator.
    fn recorded(&self, change: impl FnOnce(&SqliteStorage)) -> Vec<String> {
        let before = self.all().len();
        change(&self.s);
        let show = |id: &str| match id {
            _ if id == self.ws => "main".to_owned(),
            _ if id == self.labs => "labs".to_owned(),
            _ if id == self.bob => "bob".to_owned(),
            _ => id.split('_').next().unwrap().to_owned(),
        };
        self.all()[before..]
            .iter()
            .map(|r| {
                let a = &r.action;
                assert_eq!((&a.actor, a.outcome), (&Actor::Operator, Outcome::Ok));
                assert!(a.source_ip.is_none() && a.device.is_none());
                let mut line = format!("{} {}:{}", a.action, a.target.kind, show(&a.target.id));
                if let Some(ws) = &a.workspace {
                    line += &format!(" @{}", show(ws));
                }
                for (k, v) in &a.ids {
                    line += &format!(" {k}={}", show(v));
                }
                for (k, v) in &a.counts {
                    line += &format!(" {k}={v}");
                }
                line
            })
            .collect()
    }

    /// Runs `change` where no record can be stored, which must fail.
    fn unrecorded<T>(&self, change: impl FnOnce(&SqliteStorage) -> Result<T>) {
        let run = |q: &str| {
            let done = self.s.write(|t| Ok(t.conn.execute(q, [])?));
            done.unwrap();
        };
        run("ALTER TABLE actions RENAME TO actions_away");
        let done = change(&self.s).is_ok();
        run("ALTER TABLE actions_away RENAME TO actions");
        assert!(!done, "a change went through without its record");
    }
}

#[test]
fn closing_and_opening_an_account_on_the_host_is_recorded_once() {
    for db in backends() {
        let w = World::new(&db);
        w.unrecorded(|s| s.operator_set_deactivated(&w.bob, true));
        assert!(!w.s.is_deactivated(&w.bob).unwrap());
        let set = |on: bool| w.recorded(|s| s.operator_set_deactivated(&w.bob, on).unwrap());
        assert_eq!(
            set(true),
            [
                "member.deactivated member:bob",
                "token.revoked token:pat account=bob"
            ]
        );
        assert_eq!(set(true), Vec::<String>::new());
        assert_eq!(set(false), ["member.reactivated member:bob"]);
        assert_eq!(set(false), Vec::<String>::new());
    }
}

#[test]
fn deleting_and_restoring_a_workspace_on_the_host_is_recorded() {
    for db in backends() {
        let w = World::new(&db);
        w.unrecorded(|s| s.delete_workspace(&w.labs, None));
        // The operator ends the tokens of who is left in no workspace too.
        assert_eq!(
            w.recorded(|s| drop(s.delete_workspace(&w.labs, None).unwrap())),
            [
                "workspace.deleted workspace:labs @labs",
                "token.revoked token:pat account=bob"
            ]
        );
        let refused = |s: &SqliteStorage| {
            assert!(s.delete_workspace(&w.labs, None).is_err());
            assert!(s.delete_workspace(&w.ws, None).is_err());
            assert!(s.restore_workspace(&w.ws, None).is_err());
        };
        assert_eq!(w.recorded(refused), Vec::<String>::new());
        w.unrecorded(|s| s.restore_workspace(&w.labs, None));
        assert_eq!(
            w.recorded(|s| drop(s.restore_workspace(&w.labs, None).unwrap())),
            ["workspace.restored workspace:labs @labs"]
        );
    }
}

#[test]
fn an_invite_made_on_the_host_is_recorded_without_its_address_or_token() {
    for db in backends() {
        let w = World::new(&db);
        let boss = w.s.find_user_by_login("boss").unwrap().unwrap().id;
        let token_hash = "f".repeat(64);
        let new = NewInvite {
            workspace: &w.ws,
            email: Some("guest@example.org"),
            role: "guest",
            token_hash: &token_hash,
            expires: 1 << 60,
            max_uses: 1,
            created_by: &boss,
            ..NewInvite::default()
        };
        w.unrecorded(|s| s.operator_create_invite(&new));
        assert!(w.s.list_invites(&w.ws).unwrap().is_empty());
        assert_eq!(
            w.recorded(|s| drop(s.operator_create_invite(&new).unwrap())),
            ["invite.created invite:inv @main role=guest"]
        );
        let all = format!("{:?}", w.all());
        assert!(!all.contains("example.org") && !all.contains(&token_hash));
    }
}

#[test]
fn a_key_rotation_is_one_record_with_its_change() {
    for db in backends() {
        let w = World::new(&db);
        let key = || SecretKey::parse(&SecretKey::generate()).unwrap();
        let (old, new) = (key(), key());
        drop(db.keys(&old, &[]));
        let keys = db.keys(&new, &[old]);
        let state = || {
            let st = keys.status().unwrap();
            (st.generations, st.under_previous_master)
        };
        w.unrecorded(|s| s.operator_rotate_keys(&keys, true));
        assert_eq!(state(), (1, 1));
        let rotate = |new_data_key: bool, expected: (usize, Option<u32>)| {
            w.recorded(|s| {
                let done = s.operator_rotate_keys(&keys, new_data_key).unwrap();
                assert_eq!(done, expected);
            })
        };
        assert_eq!(
            rotate(true, (1, Some(2))),
            ["encryption.key_rotated org:o new_data_keys=1 rewrapped=1"]
        );
        assert_eq!(state(), (2, 0));
        assert_eq!(
            rotate(false, (0, None)),
            ["encryption.key_rotated org:o rewrapped=0"]
        );
        // Opened again with the new key alone, the records are still there.
        assert_eq!(db.keys(&new, &[]).status().unwrap().generations, 2);
        let last = db.open(true).read_actions(None, 1000).unwrap().records;
        assert_eq!(last.len(), w.all().len());
    }
}
