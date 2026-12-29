//! The question the regular check of open sockets asks for many at once: a
//! session or a person "stands" only when everything that could end it says so.
//! On SQLite and on PostgreSQL (when `PARLA_TEST_POSTGRES_URL` is set).

use server_store::Standing::{Person, Session, Unclear};
use server_store::*;
use test_support::new_user;

use crate::actions::backends;

const NEVER: u64 = 1 << 60;

struct World {
    s: SqliteStorage,
    ws: String,
}

impl World {
    /// A member with one session, whose access token hash is the handle.
    fn person(&self, handle: &str, access_expires: u64) -> SocketSession {
        let user = self.s.create_user(new_user(handle)).unwrap().id;
        self.s
            .add_workspace_member(&self.ws, &user, "member")
            .unwrap();
        let device = self
            .s
            .issue_session(&NewSession {
                user: &user,
                device_name: "test",
                device_kind: "desktop",
                scope: "chat",
                access_hash: handle,
                access_expires,
                refresh_hash: &format!("{handle}-refresh"),
                refresh_expires: NEVER,
                code_hash: None,
                address: "",
                method: "password",
                source_ip: None,
            })
            .unwrap()
            .value
            .id;
        SocketSession {
            access_hash: handle.into(),
            device,
            user,
            workspace: self.ws.clone(),
        }
    }

    fn run(&self, statement: &str) {
        self.s
            .write(|t| {
                t.conn.execute(statement, [])?;
                Ok(())
            })
            .unwrap();
    }
}

fn worlds() -> Vec<(crate::actions::Db, World)> {
    backends()
        .into_iter()
        .map(|db| {
            let s = db.open(false);
            s.create_org("Acme").unwrap();
            let ws = s.create_workspace("Main").unwrap().id;
            (db, World { s, ws })
        })
        .collect()
}

#[test]
fn each_reason_to_end_a_session_is_seen_and_the_others_stay_open() {
    for (_db, w) in worlds() {
        let fine = w.person("fine", NEVER);
        let revoked = w.person("revoked", NEVER);
        w.s.revoke_device(&revoked.device).unwrap();
        // The token rows stay in this one: the device alone says it.
        let marked = w.person("marked", NEVER);
        w.run(&format!(
            "UPDATE devices SET revoked = 1 WHERE id = '{}'",
            marked.device
        ));
        let deactivated = w.person("deactivated", NEVER);
        w.run(&format!(
            "UPDATE users SET deactivated = 1 WHERE id = '{}'",
            deactivated.user
        ));
        let expired = w.person("expired", 1);
        let removed = w.person("removed", NEVER);
        w.run(&format!(
            "DELETE FROM memberships WHERE user = '{}'",
            removed.user
        ));
        let guest = w.person("guest", NEVER);
        w.run(&format!(
            "UPDATE memberships SET expires = 1 WHERE user = '{}'",
            guest.user
        ));
        let refresh = SocketSession {
            access_hash: "fine-refresh".into(),
            ..w.person("refresh", NEVER)
        };
        let unknown = SocketSession {
            access_hash: "unknown".into(),
            ..w.person("other", NEVER)
        };
        // A token that stands, but for someone else than the socket is for.
        let swapped = SocketSession {
            access_hash: "fine".into(),
            ..w.person("swapped", NEVER)
        };
        let last = w.person("last", NEVER);
        let asked = [
            fine,
            revoked,
            marked,
            deactivated,
            expired,
            removed,
            guest,
            refresh,
            unknown,
            swapped,
            last,
        ];
        let want = [
            Session, // fine
            Person,  // revoked
            Person,  // marked
            Unclear, // deactivated
            Person,  // expired
            Unclear, // removed
            Unclear, // guest
            Person,  // refresh
            Person,  // unknown
            Person,  // swapped
            Session, // last
        ];
        assert_eq!(w.s.sessions_open(&asked).unwrap(), want);
        assert!(w.s.sessions_open(&[]).unwrap().is_empty());
    }
}

#[test]
fn a_required_second_factor_holds_people_without_one_but_not_bots() {
    for (_db, w) in worlds() {
        let without = w.person("without", NEVER);
        let with = w.person("with", NEVER);
        w.s.set_credential(&with.user, "totp", r#"{"confirmed":true}"#)
            .unwrap();
        let bot = w.person("bot", NEVER);
        w.run(&format!(
            "UPDATE users SET is_bot = 1 WHERE id = '{}'",
            bot.user
        ));
        let token = SocketSession {
            access_hash: "a personal token".into(),
            ..w.person("token", NEVER)
        };
        let asked = [without, with, bot, token];
        let open = w.s.sessions_open(&asked).unwrap();
        assert_eq!(open, [Session, Session, Session, Person]);
        w.run("UPDATE org SET settings_json = '{\"require_two_factor\":true}'");
        let open = w.s.sessions_open(&asked).unwrap();
        assert_eq!(open, [Unclear, Session, Session, Unclear]);
    }
}

/// What a connection that outlives its access token goes by.
#[test]
fn a_device_is_signed_in_while_it_can_get_a_new_token() {
    for (_db, w) in worlds() {
        let fine = w.person("fine", NEVER);
        let expired = w.person("expired", 1);
        let over = w.person("over", 1);
        w.run("UPDATE tokens SET expires = 1 WHERE hash = 'over-refresh'");
        let spent = w.person("spent", 1);
        w.run("UPDATE tokens SET used = 1 WHERE hash = 'spent-refresh'");
        let revoked = w.person("revoked", NEVER);
        w.s.revoke_device(&revoked.device).unwrap();
        let marked = w.person("marked", NEVER);
        w.run(&format!(
            "UPDATE devices SET revoked = 1 WHERE id = '{}'",
            marked.device
        ));
        let signed_in = |a: &SocketSession| w.s.device_signed_in(&a.device, &a.user).unwrap();
        assert!(signed_in(&fine));
        assert!(signed_in(&expired), "it has a refresh token");
        for (who, a) in [
            ("over", &over),
            ("spent", &spent),
            ("revoked", &revoked),
            ("marked", &marked),
        ] {
            assert!(!signed_in(a), "{who}");
        }
        assert!(!w.s.device_signed_in(&fine.device, &expired.user).unwrap());
        assert!(!w.s.device_signed_in("unknown", &fine.user).unwrap());
    }
}
