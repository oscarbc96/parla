//! The workspace purge (O-2) runs in bounded batches: one run removes at most
//! `PURGE_WORKSPACE_BATCH` rows, commits, and queues itself again, so a huge
//! workspace is purged over several short transactions. A run interrupted
//! between batches leaves the workspace marked deleted and the next run
//! resumes where it stopped. Both back ends.

#[path = "common/pg.rs"]
mod pg;

use std::path::Path;
use std::sync::Arc;

use parla_protocol::{ConversationKind, CreateConversation, PostMessage};
use parla_server::store::{
    GRACE_US, KIND_PURGE, ManualClock, NewUser, OpenOptions, PURGE_WORKSPACE_BATCH, SqlStorage,
    Storage, sql,
};
use serde_json::{Value, json};

/// More rows than one batch, so the first run cannot finish the purge.
const MANY: usize = PURGE_WORKSPACE_BATCH * 2 + 7;

fn user(handle: &str, role: &str) -> NewUser {
    NewUser {
        handle: handle.into(),
        email: Some(format!("{handle}@example.org")),
        display_name: handle.into(),
        org_role: role.into(),
        ..NewUser::default()
    }
}

struct Fixture {
    ws: String,
    other: String,
    alice: String,
    group: String,
    conv: String,
}

/// A workspace with a group, a channel in that group (`conversations.group_id`
/// is a foreign key to `groups`, so the purge has an order to respect) and a
/// message.
fn build(s: &SqlStorage) -> Fixture {
    s.create_org("Acme").unwrap();
    let other = s.create_workspace("Main").unwrap().id;
    let ws = s.create_workspace("Labs").unwrap().id;
    let alice = s.create_user(user("alice", "owner")).unwrap().id;
    s.add_workspace_member(&other, &alice, "owner").unwrap();
    s.add_workspace_member(&ws, &alice, "owner").unwrap();
    let group = s.create_group(&ws, "Team", 0).unwrap().value.id;
    let conv = s
        .create_conversation(
            &ws,
            &alice,
            CreateConversation {
                kind: Some(ConversationKind::Channel),
                name: Some("general".into()),
                group_id: Some(group.clone()),
                ..Default::default()
            },
        )
        .unwrap()
        .value
        .id;
    s.post_message(&ws, &alice, &conv, PostMessage::text("first"))
        .unwrap();
    // A document and a list with a row: their own full-text and child rows
    // have an order of their own in the purge.
    s.create_document(&ws, &alice, "Notes", None, Some(&conv))
        .unwrap();
    let list = s.create_list(&ws, &alice, "Tasks", None, None).unwrap();
    let list_id = list.value["id"].as_str().unwrap().to_owned();
    s.create_list_row(&ws, &alice, &list_id, &json!({}))
        .unwrap();
    Fixture {
        ws,
        other,
        alice,
        group,
        conv,
    }
}

/// Reading and seeding the database the way a big workspace reaches the
/// purge: many rows in one table that carries the workspace.
enum Probe {
    Lite(rusqlite::Connection),
    Pg(postgres::Client),
}

impl Probe {
    fn lite(path: &Path) -> Self {
        Self::Lite(rusqlite::Connection::open(path).unwrap())
    }

    fn pg(cfg: &parla_server::store::PostgresConfig) -> Self {
        Self::Pg(cfg.connect().unwrap())
    }

    /// `n` analytics rows: cheap rows, all carrying the workspace.
    fn seed_many(&mut self, ws: &str, n: usize) {
        match self {
            Self::Lite(c) => {
                let tx = c.transaction().unwrap();
                for day in 0..n {
                    tx.execute(
                        "INSERT INTO analytics_daily (workspace, day) VALUES (?1, ?2)",
                        rusqlite::params![ws, 1_000_000 + day as i64],
                    )
                    .unwrap();
                }
                tx.commit().unwrap();
            }
            Self::Pg(c) => {
                let mut tx = c.transaction().unwrap();
                for day in 0..n {
                    tx.execute(
                        "INSERT INTO analytics_daily (workspace, day) VALUES ($1, $2)",
                        &[&ws, &(1_000_000 + day as i64)],
                    )
                    .unwrap();
                }
                tx.commit().unwrap();
            }
        }
    }

    fn count(&mut self, table: &str, ws: &str) -> i64 {
        match self {
            Self::Lite(c) => c
                .query_row(
                    &format!("SELECT COUNT(*) FROM \"{table}\" WHERE workspace = ?1"),
                    [ws],
                    |r| r.get(0),
                )
                .unwrap(),
            Self::Pg(c) => c
                .query_one(
                    &format!("SELECT COUNT(*) FROM \"{table}\" WHERE workspace = $1"),
                    &[&ws],
                )
                .unwrap()
                .get(0),
        }
    }

    fn workspace_exists(&mut self, ws: &str) -> bool {
        match self {
            Self::Lite(c) => {
                c.query_row("SELECT COUNT(*) FROM workspaces WHERE id = ?1", [ws], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
                    > 0
            }
            Self::Pg(c) => {
                c.query_one("SELECT COUNT(*) FROM workspaces WHERE id = $1", &[&ws])
                    .unwrap()
                    .get::<_, i64>(0)
                    > 0
            }
        }
    }
}

fn scenario(s: &SqlStorage, clock: &ManualClock, raw: &mut Probe) -> Fixture {
    let f = build(s);
    raw.seed_many(&f.ws, MANY);
    // A job of the workspace: it must wait while the workspace is deleted,
    // including while the purge has not finished.
    let push: Value = json!({ "ws": f.ws });
    s.enqueue_job(
        "push",
        clock.now_us() + 2 * GRACE_US,
        &push,
        Some("test:push"),
    )
    .unwrap();

    let deleted = sql(s).delete_workspace(&f.ws, None).unwrap().value;
    clock.advance(GRACE_US + 1);
    assert!(
        sql(s).job_in_deleted_workspace("push", &push).unwrap(),
        "a job of a deleted workspace must wait"
    );
    let key = format!("{KIND_PURGE}:{}", f.ws);
    assert_eq!(
        s.job_due_of(&key).unwrap(),
        Some(deleted.purge_at),
        "the purge is armed at the end of the grace period"
    );

    // The first run is bounded: it leaves most of the workspace for later.
    let first = sql(s).purge_workspace_due(&f.ws).unwrap().value;
    assert!(
        first.removed <= PURGE_WORKSPACE_BATCH,
        "a run removed {} rows, over the batch of {PURGE_WORKSPACE_BATCH}",
        first.removed
    );
    assert!(!first.done, "the first run finished a multi-batch purge");
    assert_eq!(
        s.jobs_of_kind(KIND_PURGE).unwrap(),
        1,
        "the purge job left the queue after a partial run"
    );
    let redue = s.job_due_of(&key).unwrap().expect("the purge job");
    assert!(
        redue <= clock.now_us(),
        "the purge job was not queued to run again"
    );
    assert!(
        raw.workspace_exists(&f.ws),
        "the workspace row left before the purge finished"
    );
    assert!(
        raw.count("analytics_daily", &f.ws) > 0,
        "the first run removed every row"
    );

    // Interrupted here (the job was not run again): the next run resumes.
    let mut runs = 1;
    let mut total = first.removed;
    let mut last = first;
    while !last.done {
        assert!(runs < 50, "the purge did not finish after {runs} runs");
        last = sql(s).purge_workspace_due(&f.ws).unwrap().value;
        assert!(
            last.removed <= PURGE_WORKSPACE_BATCH,
            "a run removed {} rows, over the batch of {PURGE_WORKSPACE_BATCH}",
            last.removed
        );
        total += last.removed;
        runs += 1;
    }
    assert!(runs > 2, "a workspace of {MANY} rows took only {runs} runs");
    assert!(
        total >= MANY,
        "only {total} rows were removed, fewer than the {MANY} seeded"
    );
    assert!(!raw.workspace_exists(&f.ws), "the workspace row stayed");
    assert_eq!(
        raw.count("analytics_daily", &f.ws),
        0,
        "analytics rows stayed"
    );
    assert_eq!(raw.count("conversations", &f.ws), 0, "conversations stayed");
    assert_eq!(raw.count("groups", &f.ws), 0, "groups stayed");

    // Idempotent: a repeated run after the end changes nothing.
    let again = sql(s).purge_workspace_due(&f.ws).unwrap().value;
    assert!(again.done, "a purged workspace is not reported done");
    assert_eq!(again.removed, 0);
    assert_eq!(
        s.job_due_of(&key).unwrap(),
        None,
        "the purge job stayed after the end"
    );

    // The other workspace is untouched.
    let all = sql(s).list_org_workspaces(&f.alice).unwrap();
    assert!(all.iter().any(|w| w["id"] == f.other.as_str()));
    assert!(!all.iter().any(|w| w["id"] == f.ws.as_str()));
    f
}

#[test]
fn the_purge_of_a_big_workspace_runs_in_bounded_batches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org.db");
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let s = SqlStorage::open(&path, OpenOptions::default().with_clock(clock.clone())).unwrap();
    let mut raw = Probe::lite(&path);
    let f = scenario(&s, &clock, &mut raw);
    // The fixture had the shape the test means to exercise.
    assert!(!f.group.is_empty() && !f.conv.is_empty());
}

#[test]
fn the_purge_of_a_big_workspace_runs_in_bounded_batches_on_postgres() {
    let Some(db) = pg::TempDb::create() else {
        return;
    };
    let clock = Arc::new(ManualClock::new(1_000_000_000));
    let s = SqlStorage::open_pg(&db.cfg, OpenOptions::default().with_clock(clock.clone())).unwrap();
    let mut raw = Probe::pg(&db.cfg);
    scenario(&s, &clock, &mut raw);
}
