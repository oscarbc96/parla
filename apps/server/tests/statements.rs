//! Bootstrap and history run a bounded number of SQL statements,
//! whatever the amount of data behind the newer features (pins, saved items,
//! files, link cards, forwarded messages, drafts, stars, sections, bookmarks).
//! The statement counter is per thread, so everything runs on one thread.

use crate::common;

use std::sync::Arc;

use common::{new_user, open_opts};
use parla_protocol::{
    ConversationKind, CreateBookmark, CreateConversation, CreateSection, ForwardRef, HistoryQuery,
    PostExtras, PostMessage, PutDraft, PutSaved,
};
use parla_server::store::{ManualClock, Perms, SqliteStorage, Storage, statements_on_this_thread};

struct World {
    s: SqliteStorage,
    db: rusqlite::Connection,
    ws: String,
    alice: String,
    bob: String,
    conv: String,
    other: String,
    n_files: u64,
    n_extra: usize,
}

fn world(dir: &std::path::Path) -> World {
    let clock = Arc::new(ManualClock::new(1_800_000_000_000_000));
    let path = dir.join("org.db");
    let s = SqliteStorage::open(&path, open_opts(&clock).with_statement_count()).unwrap();
    s.create_org("Acme").unwrap();
    let ws = s.create_workspace("Main").unwrap().id;
    let mut ids = vec![];
    for h in ["alice", "bob"] {
        let u = s.create_user(new_user(h)).unwrap();
        s.add_workspace_member(&ws, &u.id, "member").unwrap();
        ids.push(u.id);
    }
    let mk = |name: &str| CreateConversation {
        kind: Some(ConversationKind::Channel),
        name: Some(name.into()),
        member_ids: vec![ids[1].clone()],
        ..Default::default()
    };
    let conv = s
        .create_conversation(&ws, &ids[0], mk("big"))
        .unwrap()
        .value
        .id;
    let other = s
        .create_conversation(&ws, &ids[0], mk("src"))
        .unwrap()
        .value
        .id;
    let db = rusqlite::Connection::open(&path).unwrap();
    World {
        s,
        db,
        ws,
        alice: ids[0].clone(),
        bob: ids[1].clone(),
        conv,
        other,
        n_files: 0,
        n_extra: 0,
    }
}

impl World {
    /// Adds `n` messages that each use every newer feature.
    /// `deep` also adds the features that resolve other rows per message: a
    /// reply, a forward and a card for a message of this organisation.
    fn add(&mut self, n: usize, tag: &str, deep: bool) {
        let perms = Perms::default();
        for i in 0..n {
            let m = self
                .s
                .post_message(
                    &self.ws,
                    &self.alice,
                    &self.conv,
                    PostMessage::text(format!("hello {tag}{i} https://example.org/{i}")),
                )
                .unwrap()
                .value;
            let ts = m.ts as i64;
            // A file and an outside link card.
            self.n_files += 1;
            let fid = format!("f_stmt_{}", self.n_files);
            self.db
                .execute(
                    "INSERT INTO files (id, workspace, uploader, name, mime, size, kind, state, created)
                     VALUES (?1, ?2, ?3, 'a.txt', 'text/plain', 1, 'snippet', 'attached', 1)",
                    rusqlite::params![fid, self.ws, self.alice],
                )
                .unwrap();
            self.db
                .execute(
                    "INSERT INTO message_files (conversation, ts, file, position) VALUES (?1, ?2, ?3, 0)",
                    rusqlite::params![self.conv, ts, fid],
                )
                .unwrap();
            self.card(
                ts,
                0,
                "https://example.org/p",
                r#"{"title":"T","site":"example.org"}"#.to_owned(),
            );
            // Pins, saved items and reactions.
            if self.n_files <= 90 {
                self.s
                    .pin_message(&self.ws, &self.alice, &self.conv, m.ts)
                    .unwrap();
            }
            self.s
                .put_saved(&self.ws, &self.bob, &self.conv, m.ts, PutSaved::default())
                .unwrap();
            self.s
                .add_reaction(&self.ws, &self.alice, &self.conv, m.ts, ":+1:")
                .unwrap();
            if !deep {
                continue;
            }
            let src = self
                .s
                .post_message(
                    &self.ws,
                    &self.alice,
                    &self.other,
                    PostMessage::text(format!("src {tag}{i}")),
                )
                .unwrap()
                .value;
            self.s
                .post_message_ext(
                    &self.ws,
                    &self.alice,
                    &self.conv,
                    PostMessage::text(format!("fwd {tag}{i}")),
                    &perms,
                    &PostExtras {
                        forwarded: Some(ForwardRef {
                            conversation: self.other.clone(),
                            ts: src.ts,
                        }),
                        ..PostExtras::default()
                    },
                )
                .unwrap();
            self.card(
                ts,
                1,
                "https://chat.example/m/internal",
                format!(r#"{{"internal":"{}"}}"#, src.uuid),
            );
            self.s
                .post_message(
                    &self.ws,
                    &self.alice,
                    &self.conv,
                    PostMessage {
                        text: Some("reply".into()),
                        thread_root: Some(m.ts),
                        ..PostMessage::default()
                    },
                )
                .unwrap();
        }
    }

    fn card(&self, ts: i64, pos: i64, url: &str, json: String) {
        self.db
            .execute(
                "INSERT INTO link_cards (conversation, ts, url, pos, card_json, hidden, fetched)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 1)",
                rusqlite::params![self.conv, ts, url, pos, json],
            )
            .unwrap();
    }

    fn more_around(&mut self, n: usize) {
        self.n_extra += 1;
        // Per-user lists and conversations: sections, stars, drafts, bookmarks.
        for i in 0..n {
            let c = self
                .s
                .create_conversation(
                    &self.ws,
                    &self.alice,
                    CreateConversation {
                        kind: Some(ConversationKind::Channel),
                        name: Some(format!("extra-{}-{i}", self.n_extra)),
                        member_ids: vec![self.bob.clone()],
                        ..Default::default()
                    },
                )
                .unwrap()
                .value
                .id;
            self.s.star_conversation(&self.ws, &self.bob, &c).unwrap();
            if self.n_extra * 1000 + i < 1040 {
                self.s
                    .create_section(
                        &self.ws,
                        &self.bob,
                        CreateSection {
                            name: format!("s{i}"),
                            emoji: None,
                            conversations: vec![c.clone()],
                        },
                    )
                    .unwrap();
            }
            self.s
                .put_draft(
                    &self.ws,
                    &self.bob,
                    &c,
                    PutDraft {
                        text: Some(format!("draft {i}")),
                        ..PutDraft::default()
                    },
                )
                .unwrap();
            self.s
                .create_bookmark(
                    &self.ws,
                    &self.bob,
                    &c,
                    CreateBookmark {
                        title: format!("b{i}"),
                        url: "https://example.org".into(),
                        emoji: None,
                        position: None,
                        idempotency_key: None,
                    },
                )
                .unwrap();
        }
    }

    fn history_statements(&self, limit: u32) -> (u64, usize) {
        let before = statements_on_this_thread();
        let page = self
            .s
            .history(
                &self.ws,
                &self.bob,
                &self.conv,
                &HistoryQuery {
                    limit: Some(limit),
                    ..HistoryQuery::default()
                },
            )
            .unwrap();
        (statements_on_this_thread() - before, page.messages.len())
    }

    fn bootstrap_statements(&self) -> (u64, usize) {
        let before = statements_on_this_thread();
        let b = self.s.bootstrap(&self.ws, &self.bob).unwrap();
        (statements_on_this_thread() - before, b.conversations.len())
    }
}

#[test]
fn history_and_bootstrap_statements_do_not_grow_with_the_data_behind_the_newer_features() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = world(dir.path());
    w.add(6, "a", true);
    w.more_around(3);
    let (small_hist, n) = w.history_statements(10);
    assert!(n >= 10, "page of {n}");
    let (small_boot, small_convs) = w.bootstrap_statements();

    w.add(60, "b", true);
    w.more_around(120);
    let (big_hist, n) = w.history_statements(10);
    assert_eq!(n, 10);
    let (big_boot, big_convs) = w.bootstrap_statements();
    assert!(big_convs > small_convs + 100);
    // The same page of messages with 10 times the pins, saved items, files, cards, forwards and replies around it.
    assert_eq!(
        small_hist, big_hist,
        "history statements grew with the amount of data behind the page"
    );
    assert_eq!(
        small_boot, big_boot,
        "bootstrap statements grew with the number of stars, sections, drafts and bookmarks"
    );
    assert!(big_boot <= 20, "bootstrap runs {big_boot} statements");
}

#[test]
fn a_history_page_costs_the_same_statements_whatever_its_size_for_the_batched_features() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = world(dir.path());
    w.add(120, "p", false);
    let (small, n_small) = w.history_statements(5);
    let (large, n_large) = w.history_statements(100);
    assert_eq!(n_small, 5);
    assert_eq!(n_large, 100);
    assert_eq!(
        small, large,
        "a page of {n_large} messages ran {large} statements, a page of {n_small} ran {small}: pins, saved, files, cards or reactions query once per message"
    );
}

#[test]
fn a_page_of_replies_forwards_and_message_cards_runs_a_constant_number_of_statements() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = world(dir.path());
    w.add(60, "d", true);
    let (small, n_small) = w.history_statements(6);
    let (large, n_large) = w.history_statements(50);
    assert_eq!((n_small, n_large), (6, 50));
    // Reply users, forwarded sources and message cards are read in batches:
    // the cost does not depend on the page size.
    println!("deep page: {small} statements for {n_small} messages, {large} for {n_large}");
    assert_eq!(
        small, large,
        "a deep page of {n_large} ran {large} statements, of {n_small} ran {small}"
    );
    assert!(large <= 40, "{large} statements for a deep page");
}
