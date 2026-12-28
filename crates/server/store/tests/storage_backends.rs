//! The shared storage suite: one scenario of the areas the PostgreSQL back
//! end covers, run against SQLite (always) and PostgreSQL (when
//! `PARLA_TEST_POSTGRES_URL` names a server a throwaway database can be
//! created on), and the two transcripts must be equal after ids are
//! replaced by the order they first appear in. Behaviour cannot drift.

use pg::TempDb;
use protocol::*;
use server_store::*;
use std::collections::HashMap;
use std::fmt::Debug;
use std::sync::Arc;

use test_support::pg;

fn id_len(s: &str) -> Option<usize> {
    let p = s.find('_')?;
    if p == 0 || p > 3 || !s[..p].bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let hex = s.get(p + 1..p + 33)?;
    hex.bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        .then_some(p + 33)
}

/// Replaces every id by `<n>` in order of first appearance.
fn norm(s: &str, map: &mut HashMap<String, usize>) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let boundary = i == 0 || !s.as_bytes()[i - 1].is_ascii_alphanumeric();
        if boundary && let Some(n) = id_len(&s[i..]) {
            let next = map.len();
            let k = *map.entry(s[i..i + n].to_owned()).or_insert(next);
            out.push_str(&format!("<{k}>"));
            i += n;
        } else {
            let c = s[i..].chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

struct Log {
    lines: Vec<String>,
    ids: HashMap<String, usize>,
}

impl Log {
    fn add(&mut self, label: &str, text: String) {
        let t = norm(&text, &mut self.ids);
        self.lines.push(format!("{label}: {t}"));
    }

    fn val<T: Debug>(&mut self, label: &str, r: Result<T>) {
        let text = match r {
            Ok(v) => format!("{v:?}"),
            Err(e) => format!("ERR {} {e}", e.code().as_str()),
        };
        self.add(label, text);
    }

    fn commit<T: Debug>(&mut self, label: &str, r: Result<Committed<T>>) {
        let text = match r {
            Ok(c) => {
                let ev: Vec<String> = c
                    .events
                    .iter()
                    .map(|e| {
                        format!(
                            "{}@{}:{:?}:{}:{}:{}",
                            e.kind,
                            e.seq,
                            e.audience,
                            e.conversation.clone().unwrap_or_default(),
                            e.payload,
                            e.created
                        )
                    })
                    .collect();
                format!(
                    "{:?} replayed={} events=[{}]",
                    c.value,
                    c.replayed,
                    ev.join(" ")
                )
            }
            Err(e) => format!("ERR {} {e}", e.code().as_str()),
        };
        self.add(label, text);
    }
}

fn user(h: &str) -> NewUser {
    NewUser {
        handle: h.into(),
        email: Some(format!("{h}@example.org")),
        display_name: h.into(),
        ..NewUser::default()
    }
}

fn scenario(s: &dyn Storage, clock: &ManualClock) -> Vec<String> {
    let mut l = Log {
        lines: vec![],
        ids: HashMap::new(),
    };
    let perms = Perms::default();
    l.val("create_org", s.create_org("Acme"));
    l.val("create_org again", s.create_org("Acme"));
    let e1 = s.epoch().unwrap();
    let e2 = s.rotate_epoch().unwrap();
    l.add(
        "epoch rotated",
        format!("{}", e1 != e2 && s.epoch().unwrap() == e2),
    );
    let ws = s.create_workspace("Main").unwrap().id;
    l.val("bad workspace", s.create_workspace(" "));
    l.val("workspaces", s.list_workspaces());
    let mut ids = vec![];
    for h in ["alice", "bob", "carol", "dave"] {
        let u = s.create_user(user(h)).unwrap();
        l.val("user", Ok(u.clone()));
        l.commit("member", s.add_workspace_member(&ws, &u.id, "member"));
        ids.push(u.id);
    }
    let (alice, bob, carol, dave) = (&ids[0], &ids[1], &ids[2], &ids[3]);
    l.val("duplicate handle", s.create_user(user("alice")));
    l.val("bad handle", s.create_user(user("a b")));
    l.val("users", s.list_users());
    l.val("members", s.list_members(&ws));
    l.val("role", s.workspace_role(&ws, alice));
    l.val("no role", s.workspace_role(&ws, "u_nobody"));
    l.commit("group", s.create_group(&ws, "Teams", 1));
    l.val("groups", s.list_groups(&ws));

    clock.advance(1_000);
    let new_channel = |name: &str, members: Vec<String>| CreateConversation {
        kind: Some(ConversationKind::Channel),
        name: Some(name.into()),
        member_ids: members,
        ..Default::default()
    };
    l.commit(
        "channel",
        s.create_conversation(&ws, alice, new_channel("general", vec![bob.clone()])),
    );
    l.commit(
        "duplicate channel",
        s.create_conversation(&ws, alice, new_channel("General", vec![])),
    );
    l.commit(
        "bad channel name",
        s.create_conversation(&ws, alice, new_channel("no spaces", vec![])),
    );
    l.commit(
        "private",
        s.create_conversation(
            &ws,
            alice,
            CreateConversation {
                kind: Some(ConversationKind::Private),
                name: Some("secret".into()),
                ..Default::default()
            },
        ),
    );
    let convs = s.list_conversations(&ws, alice).unwrap();
    let general = convs
        .iter()
        .find(|c| c.name.as_deref() == Some("general"))
        .unwrap()
        .id
        .clone();
    let secret = convs
        .iter()
        .find(|c| c.name.as_deref() == Some("secret"))
        .unwrap()
        .id
        .clone();
    l.val("alice conversations", Ok(convs));
    l.val("carol conversations", s.list_conversations(&ws, carol));
    l.val("carol joinable", s.list_joinable(&ws, carol));
    l.val(
        "carol reads private",
        s.get_conversation(&ws, carol, &secret),
    );
    l.val(
        "members of general",
        s.conversation_members(&ws, bob, &general),
    );

    clock.advance(1_000);
    l.commit("carol joins", s.join_conversation(&ws, carol, &general));
    l.commit(
        "carol joins again",
        s.join_conversation(&ws, carol, &general),
    );
    l.commit("dave joins", s.join_conversation(&ws, dave, &general));
    l.commit("dave leaves", s.leave_conversation(&ws, dave, &general));
    l.commit(
        "non member posts",
        s.post_message(&ws, dave, &general, PostMessage::text("x")),
    );

    // Several posts at one instant: ts must still increase.
    let mut tss = vec![];
    for n in 0..3 {
        let c = s.post_message(
            &ws,
            alice,
            &general,
            PostMessage::text(format!("hello {n}")),
        );
        if let Ok(m) = &c {
            tss.push(m.value.ts);
        }
        l.commit("post", c);
    }
    l.add(
        "monotonic",
        format!("{}", tss.windows(2).all(|w| w[0] < w[1])),
    );
    clock.advance(5_000);
    let mut idem = PostMessage::text("once");
    idem.client_msg_id = Some("k1".into());
    l.commit(
        "idempotent first",
        s.post_message(&ws, bob, &general, idem.clone()),
    );
    l.commit(
        "idempotent replay",
        s.post_message(&ws, bob, &general, idem),
    );
    let mut other = PostMessage::text("different");
    other.client_msg_id = Some("k1".into());
    l.commit(
        "idempotent mismatch",
        s.post_message(&ws, bob, &general, other),
    );
    l.commit(
        "empty text",
        s.post_message(&ws, bob, &general, PostMessage::text("")),
    );
    let root = tss[0];
    clock.advance(1_000);
    let mut reply = PostMessage::text("a reply");
    reply.thread_root = Some(root);
    l.commit("reply", s.post_message(&ws, carol, &general, reply.clone()));
    reply.broadcast = true;
    reply.text = Some("a broadcast reply".into());
    l.commit("broadcast reply", s.post_message(&ws, bob, &general, reply));
    let mut bad = PostMessage::text("orphan");
    bad.thread_root = Some(42);
    l.commit("reply to nothing", s.post_message(&ws, bob, &general, bad));
    l.val("get", s.get_message(&ws, bob, &general, root));
    l.val("get missing", s.get_message(&ws, bob, &general, 7));
    l.val(
        "history",
        s.history(&ws, bob, &general, &HistoryQuery::default()),
    );
    l.val(
        "history limit 2",
        s.history(
            &ws,
            bob,
            &general,
            &HistoryQuery {
                limit: Some(2),
                ..Default::default()
            },
        ),
    );
    l.val(
        "history before",
        s.history(
            &ws,
            bob,
            &general,
            &HistoryQuery {
                before: Some(tss[2]),
                ..Default::default()
            },
        ),
    );
    l.val(
        "around",
        s.history_around(&ws, bob, &general, tss[1], Some(3)),
    );
    l.val(
        "private history, outsider",
        s.history(&ws, bob, &secret, &HistoryQuery::default()),
    );
    clock.advance(1_000);
    l.commit(
        "edit",
        s.edit_message(
            &ws,
            alice,
            &general,
            tss[1],
            EditMessage {
                text: Some("hello edited".into()),
                ..Default::default()
            },
            &perms,
        ),
    );
    l.commit(
        "edit by other",
        s.edit_message(
            &ws,
            bob,
            &general,
            tss[1],
            EditMessage {
                text: Some("hijack".into()),
                ..Default::default()
            },
            &perms,
        ),
    );
    l.commit(
        "delete leaf",
        s.delete_message(&ws, alice, &general, tss[2], &perms),
    );
    l.commit(
        "delete root with replies",
        s.delete_message(&ws, alice, &general, root, &perms),
    );
    l.commit(
        "delete again",
        s.delete_message(&ws, alice, &general, root, &perms),
    );
    l.val("tombstone", s.get_message(&ws, bob, &general, root));
    l.val(
        "history after deletes",
        s.history(&ws, bob, &general, &HistoryQuery::default()),
    );

    // Read state.
    l.val("marker before", s.get_read_marker(&ws, bob, &general));
    l.commit(
        "marker far ahead",
        s.set_read_marker(&ws, bob, &general, u64::MAX),
    );
    l.val("marker after", s.get_read_marker(&ws, bob, &general));
    l.commit("marker back", s.set_read_marker(&ws, bob, &general, tss[0]));
    l.val("counts bob", s.counts(&ws, bob));
    l.val("counts carol", s.counts(&ws, carol));
    l.val("marker non-member", s.get_read_marker(&ws, dave, &general));

    // Direct and group conversations.
    clock.advance(1_000);
    l.commit(
        "direct",
        s.open_direct(&ws, alice, std::slice::from_ref(bob)),
    );
    l.commit(
        "direct again",
        s.open_direct(&ws, bob, std::slice::from_ref(alice)),
    );
    l.commit(
        "group",
        s.open_direct(&ws, alice, &[bob.clone(), carol.clone()]),
    );
    l.commit("notes to self", s.open_direct(&ws, alice, &[]));
    l.commit(
        "direct with outsider",
        s.open_direct(&ws, alice, &["u_nobody".into()]),
    );
    l.val("bob conversations", s.list_conversations(&ws, bob));
    let direct = s
        .list_conversations(&ws, alice)
        .unwrap()
        .into_iter()
        .find(|c| c.kind == ConversationKind::Direct && c.peer.as_ref() == Some(bob))
        .unwrap()
        .id;
    clock.advance(1_000);
    l.commit(
        "dm post",
        s.post_message(&ws, alice, &direct, PostMessage::text("hi bob")),
    );
    l.val("dm audience", s.conversation_audience(&direct));
    l.commit(
        "add to private",
        s.add_members(&ws, alice, &secret, std::slice::from_ref(bob)),
    );
    l.commit(
        "remove from private",
        s.remove_member(&ws, alice, &secret, bob),
    );
    l.commit(
        "remove by non-creator",
        s.remove_member(&ws, carol, &general, bob),
    );
    l.commit("cannot leave dm", s.leave_conversation(&ws, alice, &direct));
    l.val("bootstrap", s.bootstrap(&ws, carol));

    // The event log.
    let head = s.log_head(&ws).unwrap();
    l.add("head", format!("{head}"));
    let raw = s.events_raw(&ws, 0, 10_000).unwrap();
    l.add(
        "gapless",
        format!("{}", raw.iter().map(|e| e.seq).eq(1..=head)),
    );
    for e in &raw {
        l.add(
            "event",
            format!(
                "{}@{}:{:?}:{}:{}:{}",
                e.kind,
                e.seq,
                e.audience,
                e.conversation.clone().unwrap_or_default(),
                e.payload,
                e.created
            ),
        );
    }
    for (who, name) in [(alice, "alice"), (carol, "carol"), (dave, "dave")] {
        let page = s.events_after(&ws, who, 10, 7).unwrap();
        l.add(
            &format!("events_after {name}"),
            format!(
                "last={} more={} seqs={:?}",
                page.last_seq,
                page.has_more,
                page.events.iter().map(|e| e.seq).collect::<Vec<_>>()
            ),
        );
    }
    l.val(
        "events_after outsider",
        s.events_after(&ws, "u_nobody", 0, 5).map(|p| p.last_seq),
    );
    l.add(
        "resume ok",
        format!("{:?}", s.resume_decision(&ws, head, None).unwrap()),
    );
    l.add(
        "resume ahead",
        format!("{:?}", s.resume_decision(&ws, head + 9, None).unwrap()),
    );
    l.add(
        "resume epoch",
        format!("{:?}", s.resume_decision(&ws, 0, Some("e_other")).unwrap()),
    );
    l.add(
        "resume own epoch",
        format!(
            "{:?}",
            s.resume_decision(&ws, 0, Some(&s.epoch().unwrap()))
                .unwrap()
        ),
    );
    clock.advance(10_000);
    let stats = s
        .trim_events(
            &ws,
            &TrimPolicy {
                max_events: Some(20),
                max_age_us: None,
            },
        )
        .unwrap();
    l.add("trimmed", format!("{}", stats.removed));
    l.add("oldest", format!("{}", s.oldest_retained(&ws).unwrap()));
    l.add("head after trim", format!("{}", s.log_head(&ws).unwrap()));
    l.add(
        "resume trimmed",
        format!("{:?}", s.resume_decision(&ws, 3, None).unwrap()),
    );
    // The head never goes back, even when everything is trimmed.
    s.trim_events(
        &ws,
        &TrimPolicy {
            max_events: Some(0),
            max_age_us: None,
        },
    )
    .unwrap();
    l.add(
        "oldest when empty",
        format!("{}", s.oldest_retained(&ws).unwrap()),
    );
    l.add("head when empty", format!("{}", s.log_head(&ws).unwrap()));
    l.val("trim idempotency", s.trim_idempotency(u64::MAX));
    l.lines
}

fn sqlite_transcript() -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let s = SqliteStorage::open(
        dir.path().join("org.db"),
        OpenOptions::default().with_clock(clock.clone()),
    )
    .unwrap();
    scenario(&s, &clock)
}

#[test]
fn sqlite_scenario_is_stable() {
    // The reference itself must be deterministic, or the comparison means nothing.
    assert_eq!(sqlite_transcript(), sqlite_transcript());
}

#[test]
fn postgres_matches_sqlite() {
    let Some(db) = TempDb::create() else { return };
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let pg =
        SqlStorage::open_pg(&db.cfg, OpenOptions::default().with_clock(clock.clone())).unwrap();
    let got = scenario(&pg, &clock);
    let want = sqlite_transcript();
    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
        assert_eq!(g, w, "line {i} differs");
    }
    assert_eq!(got.len(), want.len());
    assert!(
        got.len() > 100,
        "the scenario is not trivial ({} lines)",
        got.len()
    );
}

#[test]
fn postgres_migrates_once_and_again() {
    let Some(db) = TempDb::create() else { return };
    let a = SqlStorage::open_pg(&db.cfg, OpenOptions::default()).unwrap();
    assert_eq!(a.schema_info().unwrap().version, latest_pg_version());
    // A second open finds the schema current; without migrating it still opens.
    let b = SqlStorage::open_pg(
        &db.cfg,
        OpenOptions {
            migrate: false,
            ..OpenOptions::default()
        },
    )
    .unwrap();
    assert_eq!(b.schema_info().unwrap().version, latest_pg_version());
    a.ping().unwrap();
    assert!(
        a.server_version()
            .unwrap()
            .chars()
            .next()
            .unwrap()
            .is_ascii_digit()
    );
}

#[test]
fn postgres_refuses_an_unmigrated_database_when_told_not_to_migrate() {
    let Some(db) = TempDb::create() else { return };
    let r = SqlStorage::open_pg(
        &db.cfg,
        OpenOptions {
            migrate: false,
            ..OpenOptions::default()
        },
    );
    assert!(matches!(r, Err(StoreError::NeedsMigration { .. })));
}

#[test]
fn migration_versions_match() {
    assert_eq!(latest_pg_version(), latest_version());
}

/// Workers with their own handles on one organisation (as in two processes)
/// race for due jobs: each job is claimed once, and nobody else gets it
/// before its lease lapses.
fn each_job_has_one_claimer(a: &SqliteStorage, b: &SqliteStorage, clock: &ManualClock) {
    const LEASE: u64 = 60_000_000;
    for round in 0..25 {
        let now = clock.now_us();
        let id = a
            .enqueue_job("export", now, &serde_json::json!({}), None)
            .unwrap();
        let start = std::sync::Barrier::new(8);
        let claims: Vec<Job> = std::thread::scope(|s| {
            let workers: Vec<_> = (0..8)
                .map(|n| {
                    let (store, start) = (if n % 2 == 0 { a } else { b }, &start);
                    s.spawn(move || {
                        start.wait();
                        store.lease_job(&format!("w{n}"), LEASE).unwrap()
                    })
                })
                .collect();
            workers
                .into_iter()
                .filter_map(|w| w.join().unwrap())
                .collect()
        });
        assert_eq!(claims.len(), 1, "round {round}: {claims:?}");
        assert_eq!(claims[0].id, id);
        // An extended lease holds past the end of the first one.
        clock.advance(LEASE - 1);
        assert!(a.extend_lease(&id, &claims[0].claim, LEASE).unwrap());
        clock.advance(LEASE - 1);
        assert_eq!(b.lease_job("late", LEASE).unwrap(), None);
        assert!(a.finish_job(&id, &claims[0].claim).unwrap());
    }
}

#[test]
fn a_due_job_is_claimed_once_on_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let open = || {
        let opts = OpenOptions::default().with_clock(clock.clone());
        SqliteStorage::open(dir.path().join("org.db"), opts).unwrap()
    };
    each_job_has_one_claimer(&open(), &open(), &clock);
}

#[test]
fn a_due_job_is_claimed_once_on_postgres() {
    let Some(db) = TempDb::create() else {
        return;
    };
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let open = || {
        let opts = OpenOptions::default().with_clock(clock.clone());
        SqliteStorage::open_pg(&db.cfg, opts).unwrap()
    };
    each_job_has_one_claimer(&open(), &open(), &clock);
}

/// A job armed again while it runs, or taken over after its lease lapsed, is
/// not moved by the run that lost the claim.
fn a_stale_claim_moves_nothing(s: &SqliteStorage, clock: &ManualClock) {
    const LEASE: u64 = 60_000_000;
    const HOUR: u64 = 3_600_000_000;
    const KEY: &str = "hk_file_text";
    s.create_org("Acme").unwrap();
    let ws = s.create_workspace("Main").unwrap().id;
    let admin = s.create_user(user("alice")).unwrap().id;
    s.add_workspace_member(&ws, &admin, "admin").unwrap();
    let payload = serde_json::json!({ "user": "u_held" });
    s.enqueue_job(KEY, clock.now_us(), &payload, Some(KEY))
        .unwrap();
    let lease = |w: &str| s.lease_job(w, LEASE).unwrap().expect("a due job");
    // Switching file content search on arms the job.
    let arm = || {
        clock.advance(1_000);
        let on = serde_json::json!({ "file_content_search": true });
        s.patch_workspace_settings_full(&ws, &admin, &on).unwrap();
        clock.now_us()
    };
    let due = || s.job_due_of(KEY).unwrap().expect("queued");
    let mut got = vec![];
    let mut want = vec![];

    let job = lease("a");
    let armed = arm();
    let moved = s.reschedule_job(&job.id, &job.claim, armed + HOUR).unwrap();
    got.push(("reschedule after arm", moved, due()));
    want.push(("reschedule after arm", false, armed));

    // Back to due now, whatever the step above did.
    arm();
    let job = lease("a");
    let armed = arm();
    let moved = s
        .hold_push(&job.id, &job.claim, armed + HOUR, armed)
        .unwrap();
    got.push(("hold after arm", moved, due()));
    want.push(("hold after arm", false, armed));

    let armed = arm();
    let old = lease("a");
    clock.advance(LEASE);
    let new = lease("b");
    let later = clock.now_us() + HOUR;
    let moved = s.reschedule_job(&old.id, &old.claim, later).unwrap();
    got.push(("reschedule after takeover", moved, due()));
    want.push(("reschedule after takeover", false, armed));
    let moved = s.hold_push(&old.id, &old.claim, later, armed).unwrap();
    got.push(("hold after takeover", moved, due()));
    want.push(("hold after takeover", false, armed));

    // The holder of the claim still moves its job.
    let moved = s.reschedule_job(&new.id, &new.claim, later).unwrap();
    got.push(("reschedule by holder", moved, due()));
    want.push(("reschedule by holder", true, later));
    let armed = arm();
    let job = lease("a");
    let moved = s
        .hold_push(&job.id, &job.claim, armed + HOUR, armed)
        .unwrap();
    got.push(("hold by holder", moved, due()));
    want.push(("hold by holder", true, armed + HOUR));

    assert_eq!(got, want);
    // A held push names its user in an indexed column.
    let held = s.held_user_of(&job.id).unwrap();
    assert_eq!(held.as_deref(), Some("u_held"));
}

#[test]
fn a_stale_claim_moves_no_job_on_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let opts = OpenOptions::default().with_clock(clock.clone());
    let s = SqliteStorage::open(dir.path().join("org.db"), opts).unwrap();
    a_stale_claim_moves_nothing(&s, &clock);
}

#[test]
fn a_stale_claim_moves_no_job_on_postgres() {
    let Some(db) = TempDb::create() else {
        return;
    };
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let opts = OpenOptions::default().with_clock(clock.clone());
    let s = SqliteStorage::open_pg(&db.cfg, opts).unwrap();
    a_stale_claim_moves_nothing(&s, &clock);
}
