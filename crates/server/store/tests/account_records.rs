//! The records of account security changes at the storage layer, on SQLite and
//! on PostgreSQL (when `PARLA_TEST_POSTGRES_URL` is set): one for each event,
//! in the transaction of the change, also for an account with an imported id.

use std::net::IpAddr;

use parla_server_ext::{ActionRecord, Actor, NewAction, Outcome};
use server_store::*;
use test_support::new_user;

use crate::actions::backends;

const NEVER: u64 = 1 << 60;

fn ip() -> Option<IpAddr> {
    "203.0.113.7".parse().ok()
}

fn run(s: &SqliteStorage, statements: &[String]) {
    s.write(|t| {
        for q in statements {
            t.conn.execute(q, [])?;
        }
        Ok(())
    })
    .unwrap();
}

/// The records from the `skip`th on, but those of joining a workspace.
fn since(s: &SqliteStorage, skip: usize) -> Vec<ActionRecord> {
    let mut all = s.read_actions(None, 1000).unwrap().records;
    all.drain(..skip);
    all.retain(|r| r.action.action != "member.joined");
    all
}

fn recorded(s: &SqliteStorage) -> usize {
    s.read_actions(None, 1000).unwrap().records.len()
}

/// Runs `change` where no record can be stored, which must fail.
fn unrecorded(s: &SqliteStorage, change: impl FnOnce() -> bool) {
    run(s, &["ALTER TABLE actions RENAME TO actions_away".into()]);
    let done = change();
    run(s, &["ALTER TABLE actions_away RENAME TO actions".into()]);
    assert!(!done, "a change went through without its record");
}

struct World {
    s: SqliteStorage,
    ws: String,
    admin: AccountCaller,
}

impl World {
    fn new(s: SqliteStorage) -> Self {
        s.create_org("Acme").unwrap();
        let boss = NewUser {
            org_role: "owner".into(),
            ..new_user("boss")
        };
        let (boss, ws) = s.setup_owner("Main", boss, "phc", ip()).unwrap().value;
        let admin = AccountCaller {
            user: boss.id,
            device: Some(format!("d_{:032x}", 0xad)),
            source_ip: ip(),
        };
        Self { s, ws, admin }
    }

    /// A member with a password, a passkey, a second factor to confirm, a
    /// device with a token and a browser session.
    fn person(&self, n: usize, imported: bool) -> AccountCaller {
        let (user, device) = if imported {
            (format!("u_{n}"), format!("d_{n}"))
        } else {
            (format!("u_{n:032x}"), format!("d_{n:032x}"))
        };
        let ws = &self.ws;
        run(
            &self.s,
            &[
                format!("INSERT INTO users (id, handle, created) VALUES ('{user}', 'p{n}', 1)"),
                format!(
                    "INSERT INTO memberships (workspace, user, role, joined)
                     VALUES ('{ws}', '{user}', 'member', 1)"
                ),
                format!("INSERT INTO devices (id, user, created) VALUES ('{device}', '{user}', 1)"),
                format!(
                    "INSERT INTO tokens (hash, device, kind, scope, expires, created)
                     VALUES ('token-{user}', '{device}', 'access', 'chat', {NEVER}, 1)"
                ),
                format!(
                    "INSERT INTO web_sessions (id_hash, csrf, user, stage, created, expires)
                     VALUES ('web-{user}', 'c', '{user}', 'full', 1, {NEVER})"
                ),
            ],
        );
        let by = AccountCaller {
            user,
            device: Some(device),
            source_ip: ip(),
        };
        self.s.set_credential(&by.user, "password", "old").unwrap();
        self.s
            .set_credential(&by.user, "totp", r#"{"secret":"s","confirmed":false}"#)
            .unwrap();
        let key = passkey(&by.user, "first");
        self.s.passkey_add(&by, &key).unwrap().value.unwrap();
        by
    }

    /// What a security change may touch.
    fn state(&self, user: &str) -> (Vec<i64>, Vec<Option<String>>, bool) {
        let counts = self
            .s
            .write(|t| {
                [
                    "credentials WHERE user = ?1",
                    "passkeys WHERE user = ?1",
                    "auth_tokens WHERE user = ?1",
                    "web_sessions WHERE user = ?1",
                    "devices WHERE revoked = 0 AND user = ?1",
                ]
                .iter()
                .map(|q| {
                    let q = format!("SELECT COUNT(*) FROM {q}");
                    Ok(t.conn.query_row(&q, [user], |r| r.get(0))?)
                })
                .collect::<Result<Vec<i64>>>()
            })
            .unwrap()
            .value;
        let kept = ["password", "totp"].map(|k| self.s.credential(user, k).unwrap());
        let marked = self.s.must_reset_password(user).unwrap();
        (counts, kept.to_vec(), marked)
    }
}

fn passkey(user: &str, name: &str) -> PasskeyRow {
    PasskeyRow {
        id: format!("Key-{name}-{user}"),
        user: user.to_owned(),
        name: format!("Laptop {name}"),
        alg: -7,
        public_key: vec![1, 2, 3],
        sign_count: 0,
        user_verified: true,
        created: 1,
        last_used: None,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum By {
    /// The person, on their device.
    Device,
    /// The person, in a browser.
    Browser,
    /// The administrator, for a workspace or for the organisation.
    Workspace,
    Organisation,
    Operator,
    /// Nobody proved who they are, or has a session.
    Nobody,
}

type Change = fn(&World, &AccountCaller) -> Result<()>;

const EVENTS: &[(&str, By, Change)] = &[
    ("password.changed", By::Device, |w, p| {
        w.s.change_password(p, "new").map(drop)
    }),
    ("password.reset", By::Browser, |w, p| {
        w.s.reset_password(&p.user, "new", p.source_ip).map(drop)
    }),
    ("password.reset", By::Operator, |w, p| {
        w.s.operator_set_password(&p.user, "new").map(drop)
    }),
    ("password.reset_required", By::Workspace, |w, p| {
        w.s.force_password_reset(&w.admin, &w.ws, &p.user).map(drop)
    }),
    ("sign_in.failed", By::Nobody, |w, p| {
        w.s.demand_password_reset(
            &p.user,
            &format!("link-{}", p.user),
            NEVER,
            "email_code",
            p.source_ip,
        )
        .map(drop)
    }),
    ("second_factor.enabled", By::Device, |w, p| {
        let done = w.s.enable_totp(p, 5, &["hash".into()])?;
        assert!(done.value);
        Ok(())
    }),
    ("second_factor.disabled", By::Device, |w, p| {
        w.s.disable_totp(p).map(drop)
    }),
    ("second_factor.reset", By::Workspace, |w, p| {
        w.s.reset_second_factor(&w.admin, Some(&w.ws), &p.user)
            .map(drop)
    }),
    ("second_factor.reset", By::Organisation, |w, p| {
        w.s.reset_second_factor(&w.admin, None, &p.user).map(drop)
    }),
    ("second_factor.reset", By::Operator, |w, p| {
        w.s.operator_reset_second_factor(&p.user)
    }),
    ("passkey.added", By::Device, |w, p| {
        let added = w.s.passkey_add(p, &passkey(&p.user, "second"))?.value;
        assert_eq!(added, Ok(true));
        Ok(())
    }),
    ("passkey.removed", By::Device, |w, p| {
        let gone = w.s.passkey_delete(p, &passkey(&p.user, "first").id)?.value;
        assert_eq!(gone, Some(true));
        Ok(())
    }),
    ("device.signed_out", By::Device, |w, p| {
        let device = p.device.as_deref().unwrap();
        assert!(w.s.sign_out_device(p, device)?.value);
        Ok(())
    }),
    ("device.signed_out", By::Device, |w, p| {
        let hash = format!("token-{}", p.user);
        assert!(w.s.revoke_by_token(&hash, p.source_ip)?.value.is_some());
        Ok(())
    }),
    ("account.signed_out", By::Device, |w, p| {
        w.s.sign_out_everywhere(p, None).map(drop)
    }),
    ("account.signed_out", By::Workspace, |w, p| {
        w.s.sign_out_account(&w.admin, Some(&w.ws), &p.user)
            .map(drop)
    }),
    ("account.signed_out", By::Organisation, |w, p| {
        w.s.sign_out_account(&w.admin, None, &p.user).map(drop)
    }),
];

/// An id as a record may hold it.
fn shown(id: &str) -> String {
    let imported = id.len() < 10;
    (if imported { "unknown" } else { id }).to_owned()
}

fn check(w: &World, p: &AccountCaller, by: By, r: &NewAction) {
    let (user, admin) = (shown(&p.user), &w.admin);
    let own = if user == "unknown" {
        Actor::System
    } else {
        Actor::User(user.clone())
    };
    let own_device = p.device.as_deref().map(shown);
    let (actor, device) = match by {
        By::Device => (own, own_device.clone()),
        By::Browser => (own, None),
        By::Workspace | By::Organisation => (Actor::User(admin.user.clone()), admin.device.clone()),
        By::Operator => (Actor::Operator, None),
        By::Nobody => (Actor::System, None),
    };
    assert_eq!((&r.actor, &r.device), (&actor, &device), "{r:?}");
    let address = if by == By::Operator { None } else { ip() };
    assert_eq!(r.source_ip, address, "{r:?}");
    let target = if r.action == "device.signed_out" {
        ("device", own_device.unwrap())
    } else {
        ("account", user)
    };
    assert_eq!((&*r.target.kind, r.target.id.clone()), target, "{r:?}");
    let ws = (by == By::Workspace).then(|| w.ws.clone());
    assert_eq!(r.workspace, ws, "{r:?}");
    if by == By::Nobody {
        assert_eq!(r.outcome, Outcome::Denied);
        assert_eq!(r.ids["reason"], "password_reset_required");
        assert_eq!(r.ids["method"], "email_code");
    } else {
        assert_eq!(r.outcome, Outcome::Ok);
        assert!(r.ids.is_empty(), "{r:?}");
    }
    let devices = (r.action == "account.signed_out").then_some(1);
    assert_eq!(r.counts.get("devices").copied(), devices, "{r:?}");
}

#[test]
fn an_account_change_and_its_one_record_commit_together_or_not_at_all() {
    for db in backends() {
        let w = World::new(db.open(true));
        for (n, (action, by, change)) in EVENTS.iter().enumerate() {
            for imported in [false, true] {
                let p = w.person(100 + 2 * n + usize::from(imported), imported);
                let before = w.state(&p.user);
                unrecorded(&w.s, || change(&w, &p).is_ok());
                assert_eq!(w.state(&p.user), before, "{action}");

                let skip = recorded(&w.s);
                change(&w, &p).unwrap();
                assert_ne!(w.state(&p.user), before, "{action}");
                let new = since(&w.s, skip);
                let [r] = new.as_slice() else {
                    panic!("{action}: {new:?}");
                };
                assert_eq!(r.action.action, *action);
                check(&w, &p, *by, &r.action);
            }
        }
    }
}

#[test]
fn a_change_that_did_nothing_leaves_no_record() {
    for db in backends() {
        let w = World::new(db.open(true));
        let p = w.person(100, false);
        let key = passkey(&p.user, "first");
        let device = p.device.as_deref().unwrap();
        w.s.disable_totp(&p).unwrap();
        w.s.sign_out_device(&p, device).unwrap();
        w.s.passkey_delete(&p, &key.id).unwrap();

        let skip = recorded(&w.s);
        w.s.disable_totp(&p).unwrap();
        assert!(!w.s.enable_totp(&p, 5, &[]).unwrap().value);
        assert!(!w.s.sign_out_device(&p, device).unwrap().value);
        assert!(!w.s.sign_out_device(&w.admin, device).unwrap().value);
        let hash = format!("token-{}", p.user);
        w.s.revoke_by_token(&hash, ip()).unwrap();
        let gone = w.s.passkey_delete(&p, &key.id).unwrap().value;
        assert_eq!(gone, Some(false));
        assert!(since(&w.s, skip).is_empty());
    }
}

#[test]
fn a_new_account_and_its_record_commit_together_or_not_at_all() {
    type Make = fn(&SqliteStorage, &str) -> Result<User>;
    let makes: [(Make, bool, &str, bool); 3] = [
        (
            |s, ws| {
                s.create_account(ws, new_user("ann"), "phc", ip())
                    .map(|c| c.value)
            },
            false,
            "password",
            true,
        ),
        (
            |s, ws| {
                s.create_account_without_password(ws, new_user("ben"), true, "door")
                    .map(|c| c.value)
            },
            false,
            "door",
            false,
        ),
        (
            |s, ws| {
                s.operator_create_owner(ws, new_user("cat"), "phc")
                    .map(|c| c.value)
            },
            true,
            "password",
            false,
        ),
    ];
    for db in backends() {
        let w = World::new(db.open(true));
        for (make, operator, method, address) in makes {
            let people = w.s.user_count().unwrap();
            unrecorded(&w.s, || make(&w.s, &w.ws).is_ok());
            assert_eq!(w.s.user_count().unwrap(), people);

            let skip = recorded(&w.s);
            let user = make(&w.s, &w.ws).unwrap().id;
            let new = since(&w.s, skip);
            let [r] = new.as_slice() else {
                panic!("{new:?}");
            };
            let r = &r.action;
            assert_eq!(r.action, "account.created");
            let actor = if operator {
                Actor::Operator
            } else {
                Actor::User(user.clone())
            };
            assert_eq!((&r.actor, &r.target.id), (&actor, &user));
            assert_eq!(r.workspace.as_ref(), Some(&w.ws));
            assert_eq!(r.ids["method"], method);
            assert_eq!(r.source_ip, address.then(ip).flatten());
        }
    }
}

#[test]
fn the_first_owner_and_their_record_commit_together_or_not_at_all() {
    for operator in [false, true] {
        for db in backends() {
            let s = db.open(true);
            s.create_org("Acme").unwrap();
            let set_up = || {
                if operator {
                    s.operator_setup_owner("Main", new_user("boss"), "phc")
                } else {
                    s.setup_owner("Main", new_user("boss"), "phc", ip())
                }
            };
            unrecorded(&s, || set_up().is_ok());
            assert_eq!(s.user_count().unwrap(), 0);

            let (owner, ws) = set_up().unwrap().value;
            let new = since(&s, 0);
            let [r] = new.as_slice() else {
                panic!("{new:?}");
            };
            let r = &r.action;
            assert_eq!(r.action, "setup.completed");
            let (actor, address) = if operator {
                (Actor::Operator, None)
            } else {
                (Actor::User(owner.id.clone()), ip())
            };
            assert_eq!((&r.actor, r.source_ip), (&actor, address));
            assert_eq!((&*r.target.kind, &r.target.id), ("account", &owner.id));
            assert_eq!(r.workspace, Some(ws));
        }
    }
}
