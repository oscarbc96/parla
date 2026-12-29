//! Somebody loses access while an app, or a device, is being let in for them:
//! before an exchange, an approved request, a consent or a sign-in is written,
//! on SQLite and on PostgreSQL (when `PARLA_TEST_POSTGRES_URL` is set). The
//! write itself has to refuse it.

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
        let bob = s.create_user(new_user("bob")).unwrap().id;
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
            self.put_code(&hash, client, scope, user_scopes).unwrap();
            let taken = self.s.take_code(&hash, None).unwrap().value;
            assert!(matches!(taken, TakeCode::Ok(_)), "{taken:?}");
            hash
        };
        (
            code(&self.bot_app, "channels_read", ""),
            code(&self.user_app, "", "status_write"),
        )
    }

    fn put_code(&self, hash: &str, client: &str, scope: &str, user_scopes: &str) -> Result<()> {
        self.s
            .put_code(&NewCode {
                hash,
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
            .map(|c| c.value)
    }

    /// Bob asks for the bot app; the id of his request.
    fn ask(&self) -> String {
        let r = self
            .s
            .create_integration_request(&self.ws, &self.bob, &self.bot_app, None, "please")
            .unwrap()
            .value;
        r["id"].as_str().unwrap().to_owned()
    }

    fn approve(&self, id: &str) -> Result<serde_json::Value> {
        self.s
            .decide_integration_request(&self.ws, &self.boss, id, true, None, None)
            .map(|c| c.value)
    }

    fn sign_in(&self, code: &str) -> Result<DeviceRow> {
        self.s
            .issue_session(&NewSession {
                user: &self.bob,
                device_name: "test",
                device_kind: "desktop",
                scope: "chat",
                access_hash: &format!("access-{code}"),
                access_expires: NEVER,
                refresh_hash: &format!("refresh-{code}"),
                refresh_expires: NEVER,
                code_hash: Some(code),
                address: "",
                method: "password",
                source_ip: None,
            })
            .map(|c| c.value)
    }

    fn count(&self, table: &str) -> i64 {
        self.s
            .write(|t| {
                let q = format!("SELECT COUNT(*) FROM {table}");
                Ok(t.conn.query_row(&q, [], |r| r.get(0))?)
            })
            .unwrap()
            .value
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
        [
            "integrations",
            "users WHERE is_bot = 1 AND deactivated = 0",
            "pats WHERE revoked = 0",
            "app_grants WHERE revoked = 0",
        ]
        .iter()
        .map(|t| self.count(t))
        .collect()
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

const ENDED: [(bool, &str); 2] = [(false, "deactivated"), (true, "no longer a member")];

#[test]
fn approving_a_request_of_somebody_without_access_installs_nothing_and_closes_it() {
    let mut wrong = vec![];
    for installed_before in [false, true] {
        for (removed, why) in ENDED {
            for (n, db) in backends().iter().enumerate() {
                let case = format!(
                    "{}, installed before: {installed_before}, {why}",
                    ["SQLite", "PostgreSQL"][n]
                );
                let w = World::new(db.open(true));
                if installed_before {
                    let (bot, _) = w.redeemed(0);
                    w.install(&bot).unwrap();
                }
                let id = w.ask();
                w.end_access(removed, false);
                let (before, tokens) = (w.live(), w.count("pats"));
                match w.approve(&id) {
                    Ok(r) => {
                        let note = r["note"].as_str().unwrap_or_default();
                        if r["state"] != "denied"
                            || !note.contains(why)
                            || !r["installation"].is_null()
                        {
                            wrong.push(format!("answer: {case}: {r}"));
                        }
                    }
                    Err(e) => wrong.push(format!("error: {case}: {e}")),
                }
                if w.live() != before || w.count("pats") != tokens {
                    wrong.push(format!("left behind: {case}: {:?}", w.live()));
                }
                let pending =
                    w.s.list_integration_requests(&w.ws, &w.boss, true, "pending")
                        .unwrap();
                if !pending.is_empty() {
                    wrong.push(format!("still pending: {case}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_request_of_a_member_who_has_access_is_approved_also_when_they_came_back() {
    for came_back in [None, Some(false), Some(true)] {
        for db in backends() {
            let w = World::new(db.open(true));
            let id = w.ask();
            if let Some(removed) = came_back {
                w.end_access(removed, true);
            }
            let r = w.approve(&id).unwrap();
            assert_eq!(r["state"], "approved", "{came_back:?}: {r}");
            // The bot is there; its token comes with the consent page.
            assert_eq!(w.live(), [1, 1, 0, 0], "{came_back:?}");
            let (bot, _) = w.redeemed(1);
            w.install(&bot).unwrap();
            assert_eq!(w.live(), [1, 1, 1, 0], "{came_back:?}");
        }
    }
}

#[test]
fn a_consent_written_after_the_access_ended_stores_no_code() {
    let mut stored = vec![];
    for (removed, why) in ENDED {
        for (n, db) in backends().iter().enumerate() {
            let case = format!("{}, {why}", ["SQLite", "PostgreSQL"][n]);
            let w = World::new(db.open(true));
            w.end_access(removed, false);
            let apps = [
                (&*w.bot_app, "channels_read", ""),
                (&*w.user_app, "", "status_write"),
            ];
            for (client, scope, user_scopes) in apps {
                if w.put_code("app", client, scope, user_scopes).is_ok() {
                    stored.push(format!("app {client}: {case}"));
                }
            }
            // A sign-in does not depend on this workspace, only on the account.
            let signs_in = w.put_code("own", "parla-desktop", "chat", "").is_ok();
            if signs_in != removed {
                stored.push(format!("sign-in {signs_in}: {case}"));
            }
            if w.count("oauth_codes") != i64::from(removed) {
                stored.push(format!("left behind: {case}"));
            }
        }
    }
    assert!(stored.is_empty(), "{stored:#?}");
}

#[test]
fn a_sign_in_written_after_the_deactivation_makes_no_device() {
    let mut made = vec![];
    for (n, db) in backends().iter().enumerate() {
        let case = ["SQLite", "PostgreSQL"][n];
        let w = World::new(db.open(true));
        w.put_code("own", "parla-desktop", "chat", "").unwrap();
        w.s.take_code("own", None).unwrap();
        w.end_access(false, false);
        if w.sign_in("own").is_ok() {
            made.push(case);
        }
        if w.count("devices") + w.count("tokens") != 0 {
            made.push(case);
        }
        w.s.set_deactivated(&w.ws, &w.boss, &w.bob, false).unwrap();
        w.put_code("later", "parla-desktop", "chat", "").unwrap();
        w.s.take_code("later", None).unwrap();
        assert!(w.sign_in("later").is_ok(), "{case}: signs in once back");
    }
    assert!(made.is_empty(), "{made:#?}");
}
