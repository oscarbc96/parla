//! The records of sign-ins and personal access tokens: written with what they
//! describe, counted instead of repeated, and one per expired token, on SQLite
//! and on PostgreSQL (when `PARLA_TEST_POSTGRES_URL` is set).

use std::collections::BTreeMap;

use parla_server_ext::{ActionRecord, Actor, NewAction};
use server_store::*;
use test_support::new_user;

use crate::actions::backends;

const SEC: u64 = 1_000_000;
const LIMITS: ThrottleLimits = ThrottleLimits {
    base_s: 10,
    max_s: 900,
    cap: 10,
};

fn all(s: &SqliteStorage) -> Vec<ActionRecord> {
    s.read_actions(None, 100).unwrap().records
}

fn session(id_hash: &str) -> NewWebSession<'_> {
    NewWebSession {
        id_hash,
        csrf: "csrf",
        user: None,
        stage: "full",
        authz: None,
        extra: Some("password"),
        expires: 1 << 60,
    }
}

/// Stores tokens (id, person, expiry) without the store's own call, as an
/// older version did.
fn insert_tokens(s: &SqliteStorage, tokens: &[(String, &str, u64)]) {
    s.write(|t| {
        for (id, user, expires) in tokens {
            t.conn.execute(
                &format!(
                    "INSERT INTO pats (id, user, name, prefix, hash, scopes, expires, created)
                     VALUES ('{id}', '{user}', 'n', 'p', '{id}', 'chat', {expires}, 1)"
                ),
                [],
            )?;
        }
        Ok(())
    })
    .unwrap();
}

/// Runs the expiry check until it has nothing left; answers its records.
fn expired(s: &SqliteStorage) -> Vec<ActionRecord> {
    let mut out = vec![];
    loop {
        let c = s.record_expired_pats().unwrap();
        out.extend(c.actions);
        if !c.value {
            return out;
        }
    }
}

#[test]
fn a_session_and_its_record_commit_together_or_not_at_all() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let user = s.create_user(new_user("alice")).unwrap().id;
        s.web_session_new("old", "csrf", None, 1 << 60, None)
            .unwrap();

        let refused = NewAction::new("sign_in.completed", Actor::System, "account", "Not an id");
        assert!(
            s.web_session_replace("old", &session("new"), Some(refused))
                .is_err()
        );
        assert!(s.web_session("old", 1).unwrap().is_some());
        assert!(s.web_session("new", 1).unwrap().is_none());
        assert!(all(&s).is_empty());

        let ip = "203.0.113.7".parse().ok();
        let c = s
            .web_session_replace(
                "old",
                &NewWebSession {
                    user: Some(&user),
                    ..session("new")
                },
                Some(sign_in_completed(&user, "password", ip)),
            )
            .unwrap();
        assert!(s.web_session("old", 1).unwrap().is_none());
        let new = s.web_session("new", 1).unwrap().unwrap();
        assert_eq!((new.user.as_deref(), &*new.stage), (Some(&*user), "full"));
        assert_eq!(new.extra.as_deref(), Some("password"));
        assert_eq!(all(&s), c.actions);
        assert_eq!(c.actions.len(), 1);
        assert_eq!(c.actions[0].action.source_ip, ip);
    }
}

/// Fails from `key` until the throttle refuses it.
fn lock(s: &SqliteStorage, key: &str, now: u64) {
    for _ in 0..3 {
        s.throttle_fail(&LIMITS, key, now, 1).unwrap();
    }
}

#[test]
fn refused_attempts_become_one_record_with_a_count() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let now = 1_000 * SEC;
        let keys = [
            ("addr:203.0.113.7".to_owned(), 1),
            ("acct:someone".to_owned(), 1),
        ];
        lock(&s, &keys[0].0, now);
        for _ in 0..4 {
            let c = s.throttle_reserve(&LIMITS, &keys, now).unwrap();
            assert!(c.value.is_err());
            assert!(c.actions.is_empty());
        }
        assert!(all(&s).is_empty());

        // The next attempt let through writes what came before it, once.
        let later = now + 901 * SEC;
        let c = s.throttle_reserve(&LIMITS, &keys, later).unwrap();
        assert!(c.value.is_ok());
        assert_eq!(c.actions.len(), 1, "{:?}", c.actions);
        let a = &c.actions[0].action;
        assert_eq!(a.action, "sign_in.throttled");
        assert_eq!(a.counts["attempts"], 4);
        assert_eq!(a.source_ip, "203.0.113.7".parse().ok());
        assert_eq!(a.target.id, "unknown");
        assert!(!format!("{a:?}").contains("someone"));
        assert!(!s.record_throttled().unwrap().value);
        assert_eq!(all(&s).len(), 1);
    }
}

const ADDR: &str = "addr:203.0.113.7";

/// Reserves an attempt from [`ADDR`] with two free failures.
fn attempt(s: &SqliteStorage, now: u64) -> Vec<ThrottleHold> {
    let c = s.throttle_reserve(&LIMITS, &[(ADDR.to_owned(), 2)], now);
    c.unwrap().value.unwrap()
}

#[test]
fn a_success_takes_back_its_own_charge_and_no_failure() {
    for db in backends() {
        let s = db.open(true);
        let now = 1_000 * SEC;
        for _ in 0..2 {
            s.throttle_fail(&LIMITS, ADDR, now, 2).unwrap();
        }
        // The third attempt is past the free ones: locked until it is over.
        let held = attempt(&s, now);
        assert!(s.throttle_check(ADDR, now).unwrap().is_some());
        s.throttle_settle(&held, &[], now).unwrap();
        assert_eq!(s.throttle_check(ADDR, now).unwrap(), None);
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 2);

        // A cleared key is forgotten, and there is nothing to take back then.
        let held = attempt(&s, now);
        s.throttle_settle(&held, &[ADDR.to_owned()], now).unwrap();
        s.throttle_settle(&held, &[], now).unwrap();
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 0);
        assert_eq!(s.throttle_len().unwrap(), 0);
        // An address with no failure keeps no row.
        let held = attempt(&s, now);
        s.throttle_settle(&held, &[], now).unwrap();
        assert_eq!(s.throttle_len().unwrap(), 0);
    }
}

#[test]
fn a_success_leaves_the_lock_out_of_a_later_failure() {
    for db in backends() {
        let s = db.open(true);
        let now = 1_000 * SEC;
        let _first = attempt(&s, now);
        let _second = attempt(&s, now);
        let third = attempt(&s, now);
        // The first one fails while the others are still being checked.
        s.throttle_fail(&LIMITS, ADDR, now + SEC, 2).unwrap();
        s.throttle_settle(&third, &[], now + SEC).unwrap();
        assert!(s.throttle_check(ADDR, now + SEC).unwrap().is_some());
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 2);
    }
}

#[test]
fn a_success_does_not_keep_old_failures_alive() {
    for db in backends() {
        let s = db.open(true);
        let now = 1_000 * SEC;
        s.throttle_fail(&LIMITS, ADDR, now, 2).unwrap();
        let forget = 2 * LIMITS.max_s * SEC;
        let held = attempt(&s, now + forget / 2);
        s.throttle_settle(&held, &[], now + forget / 2).unwrap();
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 1);
        // Two at once: the second one still counts the first.
        let _first = attempt(&s, now + forget);
        let _second = attempt(&s, now + forget);
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 2);
    }
}

/// An address other than [`ADDR`].
const OTHER: &str = "addr:203.0.113.8";
/// Late enough for every secret of these tests.
const LATE: u64 = 1 << 60;

/// A request from `key` that failed and sent out the secret `id`.
fn sent(s: &SqliteStorage, id: &str, key: &str, now: u64) {
    sent_until(s, id, key, now, LATE);
}

fn sent_until(s: &SqliteStorage, id: &str, key: &str, now: u64, expires: u64) {
    let c = s.throttle_reserve(&LIMITS, &[(key.to_owned(), 2)], now);
    let held = c.unwrap().value.unwrap();
    s.throttle_fail(&LIMITS, key, now, 2).unwrap();
    s.throttle_keep_failure(id, &held[0], now, expires).unwrap();
}

#[test]
fn a_used_secret_takes_back_one_failure_of_its_own_address_once() {
    for db in backends() {
        let s = db.open(true);
        let now = 1_000 * SEC;
        sent(&s, "one", ADDR, now);
        sent(&s, "two", ADDR, now);
        sent(&s, "three", OTHER, now);
        s.throttle_take_back("unknown", now).unwrap();
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 2);
        for _ in 0..3 {
            s.throttle_take_back("one", now).unwrap();
            assert_eq!(s.throttle_fails(ADDR).unwrap(), 1);
        }
        assert_eq!(s.throttle_fails(OTHER).unwrap(), 1);
        s.throttle_take_back("two", now).unwrap();
        s.throttle_take_back("two", now).unwrap();
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 0);
        assert_eq!(s.throttle_len().unwrap(), 1);
        // An expired one takes nothing back.
        sent_until(&s, "late", OTHER, now, now + SEC);
        s.throttle_take_back("late", now + SEC).unwrap();
        assert_eq!(s.throttle_fails(OTHER).unwrap(), 2);
    }
}

#[test]
fn a_used_secret_lifts_no_lock_out_and_no_attempt() {
    for db in backends() {
        let s = db.open(true);
        let now = 1_000 * SEC;
        for id in ["one", "two", "three"] {
            sent(&s, id, ADDR, now);
        }
        assert!(s.throttle_check(ADDR, now).unwrap().is_some());
        s.throttle_take_back("one", now).unwrap();
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 2);
        assert!(s.throttle_check(ADDR, now).unwrap().is_some());

        // The failure of `id` is forgotten; what counts now is an attempt.
        s.throttle_succeed(ADDR).unwrap();
        let checked = attempt(&s, now);
        s.throttle_keep_failure("four", &checked[0], now, LATE)
            .unwrap();
        for id in ["two", "three", "four"] {
            s.throttle_take_back(id, now).unwrap();
        }
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 1);
    }
}

/// However a failure left the count, its secret is worth nothing then: the
/// failures after it are of other people.
#[test]
fn a_secret_whose_failure_is_gone_takes_back_no_later_one() {
    let forgotten = 2 * LIMITS.max_s * SEC;
    let start = 1_000 * SEC;
    for db in backends() {
        let s = db.open(true);
        let left = |now: u64, how: &str| {
            s.throttle_fail(&LIMITS, ADDR, now, 2).unwrap();
            s.throttle_take_back("one", now).unwrap();
            assert_eq!(s.throttle_fails(ADDR).unwrap(), 1, "{how}");
            s.throttle_succeed(ADDR).unwrap();
        };
        sent(&s, "one", ADDR, start);
        left(start + forgotten, "half an hour without a failure");

        sent(&s, "one", ADDR, start);
        s.auth_state_purge(start + forgotten, LIMITS.max_s).unwrap();
        assert_eq!(s.throttle_len().unwrap(), 0);
        left(start + forgotten, "housekeeping");

        sent(&s, "one", ADDR, start);
        let one = ThrottleLimits { cap: 1, ..LIMITS };
        s.throttle_fail(&one, OTHER, start + SEC, 2).unwrap();
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 0);
        left(start + SEC, "dropped to make room");
    }
}

#[test]
fn an_attempt_kept_for_later_is_taken_back_only_while_it_counts() {
    for db in backends() {
        let s = db.open(true);
        let now = 1_000 * SEC;
        let keep = |id: &str, now: u64| {
            for h in attempt(&s, now) {
                s.throttle_keep_attempt(id, &h, now, LATE).unwrap();
            }
        };
        s.throttle_fail(&LIMITS, ADDR, now, 2).unwrap();
        keep("one", now);
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 2);
        for _ in 0..2 {
            s.throttle_take_back("one", now + SEC).unwrap();
            assert_eq!(s.throttle_fails(ADDR).unwrap(), 1);
        }
        // Two minutes later it no longer counts, and the next one is not its.
        keep("two", now);
        keep("three", now + 200 * SEC);
        s.throttle_take_back("two", now + 200 * SEC).unwrap();
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 2);
        s.throttle_take_back("three", now + 200 * SEC).unwrap();
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 1);
    }
}

#[test]
fn old_failures_go_and_attempts_being_checked_stay() {
    for db in backends() {
        let s = db.open(true);
        let now = 1_000 * SEC;
        let forget = 2 * LIMITS.max_s * SEC;
        s.throttle_fail(&LIMITS, ADDR, now, 2).unwrap();
        let _first = attempt(&s, now + forget - SEC);
        s.auth_state_purge(now + forget, LIMITS.max_s).unwrap();
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 2);
        let _second = attempt(&s, now + forget);
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 2);
    }
}

#[test]
fn past_the_row_limit_refused_attempts_share_one_row_without_an_address() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let now = 1_000 * SEC;
        let small = ThrottleLimits { cap: 2, ..LIMITS };
        for n in 1..=5 {
            let key = format!("addr:203.0.113.{n}");
            lock(&s, &key, now);
            for _ in 0..2 {
                let c = s.throttle_reserve(&small, &[(key.clone(), 1)], now);
                assert!(c.unwrap().value.is_err());
            }
        }
        let c = s.record_throttled().unwrap();
        assert!(!c.value);
        let mut seen: Vec<_> = c
            .actions
            .iter()
            .map(|r| {
                let ip = r.action.source_ip.map(|a| a.to_string());
                (ip.unwrap_or_default(), r.action.counts["attempts"])
            })
            .collect();
        seen.sort();
        assert_eq!(
            seen,
            [
                (String::new(), 6),
                ("203.0.113.1".to_owned(), 2),
                ("203.0.113.2".to_owned(), 2),
            ]
        );
        assert!(s.record_throttled().unwrap().actions.is_empty());
    }
}

#[test]
fn a_token_is_recorded_when_made_and_once_when_it_expires_with_two_nodes() {
    for db in backends() {
        let (one, two) = (db.open(true), db.open(true));
        one.create_org("Acme").unwrap();
        let user = one.create_user(new_user("alice")).unwrap().id;
        let made = one
            .create_pat(&NewPat {
                user: &user,
                name: "typed name",
                prefix: "shown",
                hash: "secret_hash",
                scopes: &["chat".to_owned()],
                expires: Some(db.clock.now_us() + 60 * SEC),
                source_ip: None,
            })
            .unwrap();
        assert_eq!(made.actions.len(), 1);
        assert_eq!(made.actions[0].action.action, "token.created");
        assert_eq!(made.actions[0].action.target.id, made.value.id);

        assert!(expired(&one).is_empty());
        db.clock.advance(61 * SEC);
        let (a, b) = std::thread::scope(|t| {
            let a = t.spawn(|| expired(&one));
            let b = t.spawn(|| expired(&two));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_eq!(a.len() + b.len(), 1, "{a:?} {b:?}");
        let r = a.iter().chain(&b).next().unwrap();
        assert_eq!(r.action.action, "token.expired");
        assert_eq!(r.action.actor, Actor::System);
        assert_eq!(r.action.target.id, made.value.id);
        assert_eq!(r.action.ids["account"], user);

        // A restart keeps the place.
        drop((one, two));
        let s = db.open(true);
        db.clock.advance(3_600 * SEC);
        assert!(expired(&s).is_empty());
        let text = format!("{:?}", all(&s));
        for secret in ["typed name", "shown", "secret_hash"] {
            assert!(!text.contains(secret), "{text}");
        }
    }
}

#[test]
fn tokens_expired_before_the_first_check_revoked_or_of_a_bot_are_not_reported() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let user = s.create_user(new_user("alice")).unwrap().id;
        let bot = s.create_user(new_user("robot")).unwrap().id;
        s.write(|t| {
            t.conn.execute(
                &format!(
                    "INSERT INTO bots (id, workspace, owner, created)
                     VALUES ('{bot}', 'ws', '{user}', 1)"
                ),
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let now = db.clock.now_us();
        let id = |n: u32| format!("pat_{n:032x}");
        insert_tokens(&s, &[(id(1), &user, now - SEC)]);
        assert!(expired(&s).is_empty());

        let soon = now + SEC;
        insert_tokens(
            &s,
            &[
                (id(2), &user, soon),
                (id(3), &user, soon),
                (id(4), &bot, soon),
            ],
        );
        s.revoke_pat(&user, &id(3), None).unwrap();
        db.clock.advance(2 * SEC);
        let got = expired(&s);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].action.target.id, id(2));
    }
}

#[test]
fn tokens_that_expire_together_are_each_reported_once_across_batches() {
    for db in backends() {
        let s = db.open(true);
        s.create_org("Acme").unwrap();
        let user = s.create_user(new_user("alice")).unwrap().id;
        assert!(expired(&s).is_empty());
        let now = db.clock.now_us();
        // 1 to 400 one by one, 401 to 1000 at the same moment, then ten more.
        let tokens: Vec<_> = (1..=1_010_u64)
            .map(|n| {
                let at = now + n.min(401) + n.saturating_sub(1_000);
                (format!("pat_{n:032x}"), &*user, at)
            })
            .collect();
        insert_tokens(&s, &tokens);
        db.clock.advance(SEC);
        let mut seen = BTreeMap::new();
        for r in expired(&s) {
            *seen.entry(r.action.target.id.clone()).or_insert(0) += 1;
        }
        assert_eq!(seen.len(), 1_010);
        assert!(seen.values().all(|n| *n == 1));
    }
}

/// An attempt far from any lock-out.
fn one_of_many(s: &SqliteStorage, now: u64) -> Vec<ThrottleHold> {
    let c = s.throttle_reserve(&LIMITS, &[(ADDR.to_owned(), 30)], now);
    c.unwrap().value.unwrap()
}

/// Every order in which three attempts can end.
const ORDERS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

/// Nobody answered the first attempt. It counts for two minutes, whatever
/// succeeds in that time and however those attempts overlap.
#[test]
fn successes_do_not_make_an_unanswered_attempt_count_for_longer() {
    let start = 1_000 * SEC;
    for db in backends() {
        let s = db.open(true);
        for order in &ORDERS {
            s.throttle_succeed(ADDR).unwrap();
            let _unanswered = one_of_many(&s, start);
            // Two start at the same moment.
            let held = [100, 100, 101].map(|at| one_of_many(&s, start + at * SEC));
            for (i, h) in order.iter().enumerate() {
                let now = start + (102 + i as u64) * SEC;
                s.throttle_settle(&held[*h], &[], now).unwrap();
            }
            let early = one_of_many(&s, start + 119 * SEC);
            assert_eq!(s.throttle_fails(ADDR).unwrap(), 2, "{order:?}");
            s.throttle_settle(&early, &[], start + 119 * SEC).unwrap();
            let _late = one_of_many(&s, start + 120 * SEC);
            assert_eq!(s.throttle_fails(ADDR).unwrap(), 1, "{order:?}");
        }
    }
}

/// The same successes let nothing go early that is still being checked.
#[test]
fn a_guess_being_checked_counts_whatever_succeeds_around_it() {
    let start = 1_000 * SEC;
    for db in backends() {
        let s = db.open(true);
        for order in &ORDERS {
            s.throttle_succeed(ADDR).unwrap();
            let _unanswered = one_of_many(&s, start);
            let before = one_of_many(&s, start + 99 * SEC);
            let _guess = one_of_many(&s, start + 100 * SEC);
            let after = [101, 102].map(|at| one_of_many(&s, start + at * SEC));
            let held = [&before, &after[0], &after[1]];
            for h in order {
                s.throttle_settle(held[*h], &[], start + 103 * SEC).unwrap();
            }
            // The unanswered one is two minutes old, the guess is not.
            let now = start + 219 * SEC;
            let next = one_of_many(&s, now);
            assert_eq!(s.throttle_fails(ADDR).unwrap(), 3, "{order:?}");
            s.throttle_settle(&next, &[], now).unwrap();
            // It was wrong: that is a failure, and those do not lapse.
            s.throttle_fail(&LIMITS, ADDR, now, 30).unwrap();
            let next = one_of_many(&s, start + 400 * SEC);
            s.throttle_settle(&next, &[], start + 400 * SEC).unwrap();
            assert_eq!(s.throttle_fails(ADDR).unwrap(), 1, "{order:?}");
        }
    }
}

#[test]
fn an_attempt_taken_back_makes_no_other_count_for_longer() {
    for db in backends() {
        let s = db.open(true);
        let start = 1_000 * SEC;
        let _unanswered = one_of_many(&s, start);
        for h in one_of_many(&s, start + 100 * SEC) {
            s.throttle_keep_attempt("one", &h, start + 100 * SEC, LATE)
                .unwrap();
        }
        s.throttle_take_back("one", start + 110 * SEC).unwrap();
        let _late = one_of_many(&s, start + 120 * SEC);
        assert_eq!(s.throttle_fails(ADDR).unwrap(), 1);
    }
}
