//! An app's code exchange whose approver lost access after the code was
//! redeemed and before the app is let in, on SQLite and on PostgreSQL (when
//! `PARLA_TEST_POSTGRES_URL` is set). The write itself has to refuse it.

use server_store::app_grants::Granted;
use server_store::*;
use test_support::new_user;

use crate::actions::backends;

const NEVER: u64 = 1 << 60;
const CB: &str = "https://app.example.org/callback";

struct World {
    s: SqliteStorage,
    ws: String,
    boss: String,
    bob: String,
    /// The app that is installed as a bot and the one that acts for a member.
    bot_app: String,
    user_app: String,
}

impl World {
    fn new(s: SqliteStorage) -> Self {
        s.create_org("Acme").unwrap();
        let boss = NewUser {
            org_role: "owner".into(),
            ..new_user("boss")
        };
        let (boss, ws) = s.setup_owner("Main", boss, "phc", None).unwrap().value;
        let bob = s.create_user(new_user("bob")).unwrap().value.id;
        s.add_workspace_member(&ws, &bob, "member").unwrap();
        let app = |name: &str, scopes: &[String], user_scopes: &[String]| {
            let to = [CB.to_owned()];
            s.create_client(&ws, &boss.id, name, "", &to, scopes, user_scopes, false)
                .unwrap()
                .value
                .0
                .id
        };
        let bot_app = app("Ticketer", &["channels_read".to_owned()], &[]);
        let user_app = app("Planner", &[], &["status_write".to_owned()]);
        Self {
            ws,
            boss: boss.id,
            bob,
            bot_app,
            user_app,
            s,
        }
    }

    /// Bob approves both apps and both codes are redeemed.
    fn redeemed(&self, n: usize) -> (String, String) {
        let code = |client: &str, scope: &str, user_scopes: &str| {
            let hash = format!("code-{client}-{n}");
            self.s
                .put_code(&NewCode {
                    hash: &hash,
                    user: &self.bob,
                    challenge: "c",
                    redirect: CB,
                    client,
                    scope,
                    expires: NEVER,
                    method: "password",
                    user_scopes,
                    source_ip: None,
                })
                .unwrap();
            let taken = self.s.take_code(&hash, None).unwrap().value;
            assert!(matches!(taken, TakeCode::Ok(_)), "{taken:?}");
            hash
        };
        (
            code(&self.bot_app, "channels_read", ""),
            code(&self.user_app, "", "status_write"),
        )
    }

    fn install(&self, code: &str) -> Result<Installed> {
        self.s
            .install_integration(&self.bot_app, &self.bob, "channels_read", code)
            .map(|c| c.value)
    }

    fn grant(&self, code: &str) -> Result<Granted> {
        self.s
            .create_app_grant(
                &self.user_app,
                &self.bob,
                &["status_write".to_owned()],
                code,
            )
            .map(|c| c.value)
    }

    fn end_access(&self, removed: bool, restored: bool) {
        let (ws, boss, bob) = (&self.ws, &self.boss, &self.bob);
        if removed {
            self.s.remove_from_workspace(ws, boss, bob).unwrap();
            if restored {
                self.s.add_workspace_member(ws, bob, "member").unwrap();
            }
        } else {
            self.s.set_deactivated(ws, boss, bob, true).unwrap();
            if restored {
                self.s.set_deactivated(ws, boss, bob, false).unwrap();
            }
        }
    }

    /// Installs, active bots, bot tokens, user tokens.
    fn live(&self) -> Vec<i64> {
        self.s
            .write(|t| {
                [
                    "integrations",
                    "users WHERE is_bot = 1 AND deactivated = 0",
                    "pats WHERE revoked = 0",
                    "app_grants WHERE revoked = 0",
                ]
                .iter()
                .map(|q| {
                    let q = format!("SELECT COUNT(*) FROM {q}");
                    Ok(t.conn.query_row(&q, [], |r| r.get(0))?)
                })
                .collect::<Result<Vec<i64>>>()
            })
            .unwrap()
            .value
    }
}

#[test]
fn access_that_ends_after_the_code_was_redeemed_refuses_the_app() {
    // Collected, so that one run shows every database and case that fails.
    let mut let_in = vec![];
    for installed_before in [false, true] {
        for (removed, restored) in [(false, false), (true, false), (false, true), (true, true)] {
            for (n, db) in backends().iter().enumerate() {
                let case = format!(
                    "{}, installed before: {installed_before}, removed: {removed}, restored: {restored}",
                    ["SQLite", "PostgreSQL"][n]
                );
                let w = World::new(db.open(true));
                if installed_before {
                    let (bot, user) = w.redeemed(0);
                    w.install(&bot).unwrap();
                    w.grant(&user).unwrap();
                    assert_eq!(w.live(), [1, 1, 1, 1], "{case}");
                }
                let (bot, user) = w.redeemed(1);
                w.end_access(removed, restored);
                let before = w.live();
                if w.install(&bot).is_ok() {
                    let_in.push(format!("bot: {case}"));
                }
                if w.grant(&user).is_ok() {
                    let_in.push(format!("user token: {case}"));
                }
                if w.live() != before {
                    let_in.push(format!("left behind: {case}"));
                }
            }
        }
    }
    assert!(let_in.is_empty(), "{let_in:#?}");
}

#[test]
fn a_new_code_lets_the_app_in_after_the_access_came_back() {
    for db in backends() {
        let w = World::new(db.open(true));
        w.end_access(false, true);
        w.end_access(true, true);
        let (bot, user) = w.redeemed(1);
        w.install(&bot).unwrap();
        w.grant(&user).unwrap();
        assert_eq!(w.live(), [1, 1, 1, 1]);
    }
}
