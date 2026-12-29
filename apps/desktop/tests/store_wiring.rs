//! `WorkspaceSession` over the encrypted `SqliteStore`: cold start from the
//! cache, restart-surviving outbox and drafts, unreadable-store banner and
//! rebuild, and sync on reconnect. `MemoryKeySource`, temp dirs, `FakeProvider`;
//! no keychain, no network.

use std::sync::Arc;

use crate::support::{settle, settle_until};
use domain::test_support::{Call, Op};
use domain::test_support::{FakeProvider, cid, conv, member, msg, ts, uid};
use domain::{ChatProvider, ConversationCounts, DraftKey, ProviderError, ProviderEvent};
use gpui::{AppContext as _, Entity, TestAppContext};
use parla::session::{StoreHealth, WorkspaceSession};
use settings::WorkspaceKey;
use store::Store as _;
use store_sqlite::{DbId, Key, KeySource, MemoryKeySource, SqliteConfig, SqliteStore};

struct Env {
    /// Every store started for this test, shut down when the test ends.
    stores: std::sync::Mutex<Vec<SqliteStore>>,
    dir: tempfile::TempDir,
    keys: Arc<MemoryKeySource>,
    provider: Arc<FakeProvider>,
}

fn env() -> Env {
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    provider.add_conversation(conv("C2", "random"));
    provider.add_member(member("u1", "Me"));
    provider.add_member(member("u2", "Other"));
    provider.add_message(msg("C1", "1.000000", "hi"));
    Env {
        stores: Default::default(),
        dir: tempfile::tempdir().unwrap(),
        keys: Arc::new(MemoryKeySource::default()),
        provider,
    }
}

impl Drop for Env {
    /// gpui does not drop a test's entities before the process exits, so the
    /// sessions keep their store clones alive. SQLCipher's `atexit` hook then
    /// frees its crypto state under the still-running store thread (SIGSEGV),
    /// so close the stores explicitly.
    fn drop(&mut self) {
        for s in self.stores.lock().unwrap().drain(..) {
            s.shutdown();
        }
    }
}

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

fn sqlite(e: &Env) -> SqliteStore {
    let s = SqliteStore::start(
        SqliteConfig {
            dir: e.dir.path().to_path_buf(),
            cache_mb: 8,
        },
        e.keys.clone(),
    );
    e.stores.lock().unwrap().push(s.clone());
    s
}

fn start(cx: &mut TestAppContext, e: &Env, db: &SqliteStore) -> Entity<WorkspaceSession> {
    cx.executor().allow_parking();
    let p: Arc<dyn ChatProvider> = e.provider.clone();
    let db = db.clone();
    let codec = domain::NoExtCodec;
    cx.new(|cx| WorkspaceSession::new_sqlite(p, db, Arc::new(codec), cx))
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    futures::executor::block_on(f)
}

/// A read answers `Closed` until the session has opened its store: the key
/// and the migrations run on the store's writer thread, so how long that takes
/// depends on machine load. Wait for the store instead of the clock.
fn store_read<T>(r: Result<T, store::StoreError>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(store::StoreError::Closed) => None,
        Err(e) => panic!("store read failed: {e}"),
    }
}

#[gpui::test]
async fn cold_start_paints_from_cache_before_bootstrap(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s1 = start(cx, &e, &db);
    // Bootstrap must have landed before the open, or the open races it.
    settle_until(cx, |cx| {
        s1.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    s1.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
    });
    drop(s1);
    db.shutdown(); // a real restart closes the first launch's store
    // Second launch: the network is down, bootstrap fails.
    e.provider
        .fail_next(Op::Bootstrap, ProviderError::Network("offline".into()));
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    // Conversations and the open window's messages load from the cache in
    // separate store jobs, so wait for both before asserting.
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| {
            s.state().conversations.len() == 2
                && s.state()
                    .windows
                    .get(&cid("C1"))
                    .is_some_and(|w| !w.messages().is_empty())
        })
    });
    s2.read_with(cx, |s, _| {
        assert_eq!(s.store_health(), StoreHealth::Ok);
        let w = s.state().windows.get(&cid("C1")).expect("cached window");
        assert_eq!(w.messages().len(), 1);
    });
}

#[gpui::test]
async fn a_channel_the_bootstrap_no_longer_lists_is_dropped_from_the_cache(
    cx: &mut TestAppContext,
) {
    // The second launch reopens C2, the conversation left open: its removal
    // then picks the next sidebar row, which needs the catalogs.
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            i18n::LocalePref::Code("en".parse().unwrap()),
        );
    });
    let mut e = env();
    let caps = domain::Capabilities {
        conversation_lookup: true,
        ..Default::default()
    };
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps.clone()));
    e.provider.add_conversation(conv("C1", "general"));
    e.provider.add_conversation(conv("C2", "random"));
    e.provider.add_member(member("u1", "Me"));
    e.provider.add_message(msg("C2", "1.000000", "gone soon"));
    let db = sqlite(&e);
    let s1 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s1.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    s1.update(cx, |s, cx| s.open(cid("C2"), cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
    });
    drop(s1);
    db.shutdown();
    // Second launch: the user was removed from C2 while Parla was closed.
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    e.provider.add_conversation(conv("C1", "general"));
    e.provider.add_member(member("u1", "Me"));
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| {
            s.state().conversations.len() == 1 && s.state().conversations.contains_key(&cid("C1"))
        })
    });
    settle_until(cx, |_| {
        block(db.latest_all(&ws()))
            .map(|m| m.is_empty())
            .unwrap_or(false)
    });
    let rows = block(db.search(&ws(), "gone", 10));
    assert!(rows.map(|r| r.is_empty()).unwrap_or(true));
}

/// The read of the conversation left open answers from the store's own thread,
/// so it can land after the bootstrap, while the provider is still being asked
/// about a channel the listing lacks. Reopening it then is the app's doing, not
/// the user's: the channel still goes once the provider confirms.
#[gpui::test]
async fn a_gone_channel_reopened_at_launch_during_the_check_is_still_dropped(
    cx: &mut TestAppContext,
) {
    // Removing the open conversation picks the next sidebar row, which needs
    // the catalogs.
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            i18n::LocalePref::Code("en".parse().unwrap()),
        );
    });
    let mut e = env();
    let caps = domain::Capabilities {
        conversation_lookup: true,
        ..Default::default()
    };
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps.clone()));
    e.provider.add_conversation(conv("C1", "general"));
    e.provider.add_conversation(conv("C2", "random"));
    e.provider.add_member(member("u1", "Me"));
    let db = sqlite(&e);
    let s1 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s1.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    settle_until(cx, |_| {
        store_read(block(db.conversations(&ws()))).is_some_and(|c| c.len() == 2)
    });
    drop(s1);
    db.shutdown();
    // Second launch: C2 is gone, and the provider's answer about it is held.
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    e.provider.add_conversation(conv("C1", "general"));
    e.provider.add_member(member("u1", "Me"));
    e.provider.hold(Op::Conversation);
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| s.sync_progress().directory.is_some())
    });
    // The late answer: nothing was remembered until now, so this read is the
    // one that reopens C2.
    block(db.last_open_put(&ws(), Some(cid("C2")))).unwrap();
    s2.update(cx, |s, cx| s.load_last_open(cx));
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| s.selected() == Some(&cid("C2")))
    });
    e.provider.release();
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| {
            !s.state().conversations.contains_key(&cid("C2")) && s.selected() == Some(&cid("C1"))
        })
    });
}

/// The second launch's bootstrap leaves C2 out although the provider still has
/// it (a channel joined or created in the meantime, or a partial listing).
#[gpui::test]
async fn a_channel_the_provider_still_has_is_kept_when_the_listing_lacks_it(
    cx: &mut TestAppContext,
) {
    let mut e = env();
    let caps = domain::Capabilities {
        conversation_lookup: true,
        ..Default::default()
    };
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    e.provider.add_conversation(conv("C1", "general"));
    e.provider.add_conversation(conv("C2", "random"));
    e.provider.add_member(member("u1", "Me"));
    let db = sqlite(&e);
    let s1 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s1.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    // The bootstrap's conversations reach the disk through the persist queue,
    // apart from the state: wait for the rows before the restart.
    settle_until(cx, |_| {
        store_read(block(db.conversations(&ws()))).is_some_and(|c| c.len() == 2)
    });
    drop(s1);
    db.shutdown();
    e.provider.hide_from_bootstrap(cid("C2"));
    let before = e.provider.request_count();
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    // The store and the provider answer from their own threads: wait for the
    // cache to paint and for the bootstrap and the gone check to be asked,
    // then let their answers land before looking.
    settle_until(cx, |cx| {
        e.provider.request_count() >= before + 2
            && s2.read_with(cx, |s, _| s.state().conversations.contains_key(&cid("C1")))
    });
    settle(cx);
    s2.read_with(cx, |s, _| {
        assert!(s.state().conversations.contains_key(&cid("C2")))
    });
    let kept = block(db.conversations(&ws())).map(|v| v.len());
    assert_eq!(kept.ok(), Some(2));
}

/// The outbox loads after the bootstrap, so the guard reads the store: a channel
/// with an unsent message survives its confirmed removal.
#[gpui::test]
async fn a_gone_channel_with_an_unsent_message_is_kept(cx: &mut TestAppContext) {
    let mut e = env();
    let caps = domain::Capabilities {
        conversation_lookup: true,
        ..Default::default()
    };
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps.clone()));
    e.provider.add_conversation(conv("C1", "general"));
    e.provider.add_conversation(conv("C2", "random"));
    e.provider.add_member(member("u1", "Me"));
    let db = sqlite(&e);
    let s1 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s1.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    e.provider
        .fail_next(Op::Send, ProviderError::Network("offline".into()));
    s1.update(cx, |s, cx| s.send(cid("C2"), "unsent".to_string(), cx));
    settle_until(cx, |_| {
        store_read(block(db.outbox(&ws()))).is_some_and(|o| o.len() == 1)
    });
    // The bootstrap's conversations reach the disk through the persist queue,
    // apart from the state: wait for the rows before the restart.
    settle_until(cx, |_| {
        store_read(block(db.conversations(&ws()))).is_some_and(|c| c.len() == 2)
    });
    drop(s1);
    db.shutdown();
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    e.provider.add_conversation(conv("C1", "general"));
    e.provider.add_member(member("u1", "Me"));
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    // The bootstrap (which leaves C2 out) must have landed, or the check
    // below passes before the removal could have happened.
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| s.sync_progress().directory.is_some())
    });
    settle(cx);
    s2.read_with(cx, |s, _| {
        assert!(s.state().conversations.contains_key(&cid("C2")))
    });
    assert_eq!(
        block(db.conversations(&ws())).map(|v| v.len()).ok(),
        Some(2)
    );
}

/// Two neighbouring channels are removed together and one is open: the next
/// conversation shown is one that survives, never the other removed one.
#[gpui::test]
async fn removing_two_adjacent_channels_never_opens_the_other_removed_one(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            i18n::LocalePref::Code("en".parse().unwrap()),
        );
    });
    let mut e = env();
    let caps = domain::Capabilities {
        conversation_lookup: true,
        ..Default::default()
    };
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps.clone()));
    for (i, n) in [("C1", "a"), ("C2", "b"), ("C3", "c"), ("C4", "d")] {
        e.provider.add_conversation(conv(i, n));
    }
    e.provider.add_member(member("u1", "Me"));
    let db = sqlite(&e);
    let s1 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s1.read_with(cx, |s, _| s.state().conversations.len() == 4)
    });
    // The bootstrap's conversations reach the disk through the persist queue,
    // apart from the state: wait for the rows before the restart.
    settle_until(cx, |_| {
        store_read(block(db.conversations(&ws()))).is_some_and(|c| c.len() == 4)
    });
    drop(s1);
    db.shutdown();
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    e.provider.add_conversation(conv("C1", "a"));
    e.provider.add_conversation(conv("C4", "d"));
    e.provider.add_member(member("u1", "Me"));
    e.provider.hold(Op::Bootstrap);
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| s.state().conversations.len() == 4)
    });
    s2.update(cx, |s, cx| s.open(cid("C2"), cx));
    e.provider.release();
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    settle(cx);
    s2.read_with(cx, |s, _| {
        let sel = s.selected().cloned();
        assert!(
            sel.as_ref()
                .is_some_and(|c| s.state().conversations.contains_key(c)),
            "selected {sel:?}"
        );
    });
}

/// A saved draft (the channel's or one of its threads') is typed work the
/// removal must not delete.
#[gpui::test]
async fn a_gone_channel_with_a_saved_draft_is_kept(cx: &mut TestAppContext) {
    let mut e = env();
    let caps = domain::Capabilities {
        conversation_lookup: true,
        ..Default::default()
    };
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps.clone()));
    e.provider.add_conversation(conv("C1", "general"));
    e.provider.add_conversation(conv("C2", "random"));
    e.provider.add_member(member("u1", "Me"));
    let db = sqlite(&e);
    let s1 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s1.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    let key = DraftKey {
        conversation: cid("C2"),
        thread: Some(domain::test_support::ts("5.000000")),
    };
    s1.update(cx, |s, cx| s.set_draft(key.clone(), "in a thread", cx));
    settle_until(cx, |_| {
        store_read(block(db.drafts(&ws()))).is_some_and(|d| d.len() == 1)
    });
    // The bootstrap's conversations reach the disk through the persist queue,
    // apart from the state: wait for the rows before the restart.
    settle_until(cx, |_| {
        store_read(block(db.conversations(&ws()))).is_some_and(|c| c.len() == 2)
    });
    drop(s1);
    db.shutdown();
    e.provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    e.provider.add_conversation(conv("C1", "general"));
    e.provider.add_member(member("u1", "Me"));
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    // The bootstrap (which leaves C2 out) must have landed, or the check
    // below passes before the removal could have happened.
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| s.sync_progress().directory.is_some())
    });
    settle(cx);
    s2.read_with(cx, |s, _| {
        assert!(s.state().conversations.contains_key(&cid("C2")))
    });
    assert_eq!(
        block(db.conversations(&ws())).map(|v| v.len()).ok(),
        Some(2)
    );
}

#[gpui::test]
async fn reconnect_catches_up_without_duplicates(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle(cx);
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
    });
    e.provider.add_message(msg("C1", "2.000000", "missed a"));
    e.provider.add_message(msg("C1", "3.000000", "missed b"));
    e.provider.set_counts(vec![
        ConversationCounts {
            conversation: cid("C1"),
            latest: Some(ts("3.000000")),
            last_read: None,
            unread: false,
            mentions: 0,
            thread_mentions: 0,
        },
        ConversationCounts {
            conversation: cid("C2"),
            latest: None,
            last_read: None,
            unread: false,
            mentions: 0,
            thread_mentions: 0,
        },
    ]);
    e.provider
        .push(ProviderEvent::Connected { reconnect: true });
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| {
            s.state().windows[&cid("C1")].messages().len() == 3
        })
    });
    settle(cx);
    s.read_with(cx, |s, _| {
        let t: Vec<_> = s.state().windows[&cid("C1")]
            .messages()
            .iter()
            .map(|m| m.id.ts.0.to_string())
            .collect();
        assert_eq!(t, ["1.000000", "2.000000", "3.000000"]);
    });
    // Bounded: one request for the one conversation that moved, none for C2.
    let between: Vec<_> = e
        .provider
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::HistoryBetween { conversation, .. } => Some(conversation),
            _ => None,
        })
        .collect();
    assert_eq!(between, vec![cid("C1")]);
}

#[gpui::test]
async fn reconnect_records_gap_when_far_behind(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    // The store opens on its thread and the first sync follows the bootstrap:
    // both must land before an open and a reconnect mean anything.
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
    });
    for i in 0..650 {
        e.provider
            .add_message(msg("C1", &format!("{}.000000", 10 + i), "m"));
    }
    e.provider.set_counts(vec![ConversationCounts {
        conversation: cid("C1"),
        latest: Some(ts("659.000000")),
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }]);
    e.provider
        .push(ProviderEvent::Connected { reconnect: true });
    settle_until(cx, |_| {
        store_read(block(db.gaps(&ws(), &cid("C1")))).is_some_and(|g| !g.is_empty())
    });
    let gaps = store_read(block(db.gaps(&ws(), &cid("C1")))).unwrap();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].after, ts("1.000000"));
}

#[gpui::test]
async fn outbox_survives_restart(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s1 = start(cx, &e, &db);
    settle(cx);
    s1.update(cx, |s, cx| {
        s.open(cid("C1"), cx);
        for t in ["one", "two", "three"] {
            s.send(cid("C1"), t.to_string(), cx);
        }
    });
    settle_until(cx, |_| {
        store_read(block(db.outbox(&ws()))).is_some_and(|o| o.len() == 3)
    });
    drop(s1);
    db.shutdown(); // a real restart closes the first launch's store
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    e.provider
        .push(ProviderEvent::Connected { reconnect: false });
    settle_until(cx, |_| {
        e.provider
            .calls()
            .iter()
            .filter(|c| matches!(c, Call::Send { .. }))
            .count()
            >= 3
    });
    settle(cx);
    let sent: Vec<String> = e
        .provider
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::Send { text, .. } => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(sent, ["one", "two", "three"]);
    drop(s2);
}

#[gpui::test]
async fn draft_survives_restart(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let key = DraftKey {
        conversation: cid("C1"),
        thread: None,
    };
    let s1 = start(cx, &e, &db);
    settle(cx);
    s1.update(cx, |s, cx| s.set_draft(key.clone(), "half a thought", cx));
    settle_until(cx, |_| {
        store_read(block(db.drafts(&ws()))).is_some_and(|d| d.len() == 1)
    });
    drop(s1);
    db.shutdown(); // a real restart closes the first launch's store
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    settle_until(cx, |cx| s2.read_with(cx, |s, _| s.draft(&key).is_some()));
    s2.read_with(cx, |s, _| {
        assert_eq!(
            s.draft(&key).map(|d| d.text.to_string()).as_deref(),
            Some("half a thought")
        );
    });
}

#[gpui::test]
async fn draft_keeps_picked_mentions_across_restart(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let key = DraftKey {
        conversation: cid("C1"),
        thread: None,
    };
    let body = domain::ComposedText::new(
        "ping @Ana and see docs",
        vec![
            domain::ComposedSpan {
                range: 5..9,
                inline: domain::Inline::User {
                    id: domain::UserId("U1".into()),
                    label: Some("Ana".into()),
                },
            },
            domain::ComposedSpan {
                range: 18..22,
                inline: domain::Inline::Link {
                    url: "https://example.com/d".into(),
                    label: Some("docs".into()),
                    style: Default::default(),
                },
            },
        ],
    );
    let s1 = start(cx, &e, &db);
    settle(cx);
    s1.update(cx, |s, cx| s.set_draft(key.clone(), body.clone(), cx));
    settle_until(cx, |_| {
        store_read(block(db.drafts(&ws()))).is_some_and(|d| d.len() == 1)
    });
    drop(s1);
    db.shutdown();
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    settle_until(cx, |cx| s2.read_with(cx, |s, _| s.draft(&key).is_some()));
    s2.read_with(cx, |s, _| assert_eq!(s.draft(&key), Some(body)));
}

async fn make_unreadable(cx: &mut TestAppContext, e: &Env) -> Vec<u8> {
    let db = sqlite(e);
    let s1 = start(cx, e, &db);
    settle(cx);
    s1.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
    });
    let path = db.path(&ws());
    drop(s1);
    cx.run_until_parked();
    block(db.close(&ws())).unwrap(); // checkpoints the WAL into the file
    db.shutdown(); // a real restart closes the first launch's store
    block(e.keys.replace(&store_sqlite::DbId::Workspace(ws()))).unwrap();
    std::fs::read(path).unwrap()
}

#[gpui::test]
async fn unreadable_store_shows_banner_and_keeps_running(cx: &mut TestAppContext) {
    let e = env();
    let before = make_unreadable(cx, &e).await;
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    s.read_with(cx, |s, _| {
        assert_eq!(s.store_health(), StoreHealth::Unreadable);
        let chain = i18n::chain(
            &i18n::LocalePref::Code("en".parse().unwrap()),
            &[],
            i18n::LocaleSet::embedded(),
        );
        let l = i18n::Localizer::new(chain, &[parla::catalog()]).unwrap();
        let text = parla::store_banner::text(&l, &s.state().name);
        assert!(text.contains("cannot be opened"), "{text}");
        assert!(text.contains("cannot be recovered"), "{text}");
    });
    // Messages still load from the provider and the file is untouched.
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| {
            s.state()
                .windows
                .get(&cid("C1"))
                .is_some_and(|w| w.messages().len() == 1)
        })
    });
    assert_eq!(std::fs::read(db.path(&ws())).unwrap(), before);
}

#[gpui::test]
async fn rebuild_resets_key_and_file(cx: &mut TestAppContext) {
    let e = env();
    let before = make_unreadable(cx, &e).await;
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unreadable)
    });
    s.update(cx, |s, cx| s.rebuild_cache(cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    assert_ne!(std::fs::read(db.path(&ws())).unwrap(), before);
    drop(s);
    db.shutdown(); // a real restart closes the first launch's store
    // The next launch opens the rebuilt file with the new key.
    let db = sqlite(&e);
    let s2 = start(cx, &e, &db);
    settle(cx);
    s2.read_with(cx, |s, _| assert_eq!(s.store_health(), StoreHealth::Ok));
}

/// Where [`GatedKeys`] holds the store thread: at the call after `skip` others,
/// until `open` is sent or dropped.
struct Gate {
    skip: usize,
    entered: Arc<std::sync::atomic::AtomicBool>,
    open: futures::channel::oneshot::Receiver<()>,
}

type Slot = std::sync::Mutex<Option<Gate>>;

/// Arms `slot`: the flag turns true once the store thread is held there.
fn arm(
    slot: &Slot,
    skip: usize,
) -> (
    Arc<std::sync::atomic::AtomicBool>,
    futures::channel::oneshot::Sender<()>,
) {
    let (release, open) = futures::channel::oneshot::channel();
    let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    *slot.lock().unwrap() = Some(Gate {
        skip,
        entered: entered.clone(),
        open,
    });
    (entered, release)
}

async fn pass(slot: &Slot) {
    let gate = {
        let mut slot = slot.lock().unwrap();
        match slot.as_mut() {
            Some(g) if g.skip > 0 => {
                g.skip -= 1;
                None
            }
            _ => slot.take(),
        }
    };
    if let Some(g) = gate {
        g.entered.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = g.open.await;
    }
}

/// The env's keys, with gates on the two calls the store thread makes.
struct GatedKeys {
    inner: Arc<MemoryKeySource>,
    /// A key replacement: inside a rebuild.
    replace: Slot,
    /// A key read: inside an open.
    open: Slot,
}

impl KeySource for GatedKeys {
    fn get_or_create(
        &self,
        ws: &DbId,
    ) -> futures::future::BoxFuture<'_, Result<Key, store::StoreError>> {
        let ws = ws.clone();
        Box::pin(async move {
            pass(&self.open).await;
            self.inner.get_or_create(&ws).await
        })
    }
    fn replace(&self, ws: &DbId) -> futures::future::BoxFuture<'_, Result<Key, store::StoreError>> {
        let ws = ws.clone();
        Box::pin(async move {
            pass(&self.replace).await;
            self.inner.replace(&ws).await
        })
    }
    fn delete(&self, ws: &DbId) -> futures::future::BoxFuture<'_, Result<(), store::StoreError>> {
        self.inner.delete(ws)
    }
}

fn gated_db(e: &Env) -> (SqliteStore, Arc<GatedKeys>) {
    let keys = Arc::new(GatedKeys {
        inner: e.keys.clone(),
        replace: Default::default(),
        open: Default::default(),
    });
    let db = SqliteStore::start(
        SqliteConfig {
            dir: e.dir.path().to_path_buf(),
            cache_mb: 8,
        },
        keys.clone(),
    );
    e.stores.lock().unwrap().push(db.clone());
    (db, keys)
}

/// A session over an unreadable cache with Rebuild cache in flight and held on
/// the store thread; send on the returned channel to let it finish.
async fn rebuild_in_flight(
    cx: &mut TestAppContext,
    e: &Env,
) -> (
    SqliteStore,
    Entity<WorkspaceSession>,
    futures::channel::oneshot::Sender<()>,
) {
    make_unreadable(cx, e).await;
    let (db, keys) = gated_db(e);
    let (entered, release) = arm(&keys.replace, 0);
    let s = start(cx, e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unreadable)
    });
    settle(cx);
    s.update(cx, |s, cx| s.rebuild_cache(cx));
    settle_until(cx, |_| entered.load(std::sync::atomic::Ordering::SeqCst));
    (db, s, release)
}

fn starred_on_disk(db: &SqliteStore, c: &str) -> bool {
    store_read(block(db.local_starred(&ws()))).is_some_and(|r| r.contains(&cid(c)))
}

#[gpui::test]
async fn writes_made_lean_during_a_rebuild_are_on_disk_after_waking(cx: &mut TestAppContext) {
    let e = env();
    let (db, s, release) = rebuild_in_flight(cx, &e).await;
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    release.send(()).unwrap();
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    // Lean means the store is closed.
    settle_until(cx, |_| {
        matches!(block(db.latest_all(&ws())), Err(store::StoreError::Closed))
    });
    s.update(cx, |s, cx| s.set_starred(cid("C2"), true, cx));
    settle(cx);
    s.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |cx| s.read_with(cx, |s, _| !s.store_busy()));
    // Writes land in order: once this one is on disk, so is all before it.
    s.update(cx, |s, cx| s.set_starred(cid("C1"), true, cx));
    settle_until(cx, |_| starred_on_disk(&db, "C1"));
    assert!(
        starred_on_disk(&db, "C2"),
        "the write made while lean is lost"
    );
}

#[gpui::test]
async fn waking_during_a_rebuild_leaves_the_store_open(cx: &mut TestAppContext) {
    let e = env();
    let (db, s, release) = rebuild_in_flight(cx, &e).await;
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    s.update(cx, |s, cx| s.set_starred(cid("C2"), true, cx));
    s.update(cx, |s, cx| s.set_lean(false, cx));
    release.send(()).unwrap();
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    settle(cx);
    assert!(
        block(db.latest_all(&ws())).is_ok(),
        "awake on a closed database"
    );
    settle_until(cx, |_| starred_on_disk(&db, "C2"));
}

/// Clear cache on a healthy store, then lean, a write and a wake, all before
/// the rebuild lands; its callback runs while the wake is still in flight.
#[gpui::test]
async fn clear_cache_landing_during_a_wake_leaves_the_store_open(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let e = env();
    let (db, keys) = gated_db(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    settle(cx);
    let (rebuilding, release_rebuild) = arm(&keys.replace, 0);
    s.update(cx, |s, cx| s.clear_cache(cx));
    settle_until(cx, |_| rebuilding.load(Ordering::SeqCst));
    // The rebuild's own open passes; the wake's is held.
    let (waking, release_wake) = arm(&keys.open, 1);
    s.update(cx, |s, cx| s.set_lean(true, cx));
    s.update(cx, |s, cx| s.set_starred(cid("C2"), true, cx));
    settle(cx);
    s.update(cx, |s, cx| s.set_lean(false, cx));
    release_rebuild.send(()).unwrap();
    settle_until(cx, |_| waking.load(Ordering::SeqCst));
    // The rebuild's task has its answer and queues what follows it.
    cx.run_until_parked();
    release_wake.send(()).unwrap();
    // Returns once the store thread has run everything queued before it. The
    // main thread does not run meanwhile.
    block(db.close(&WorkspaceKey::new("fake", "none"))).unwrap();
    // Occupy both readers, so the wake cannot finish reading the disk.
    let (entered, held) = std::sync::mpsc::channel();
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let (release, wait) = std::sync::mpsc::channel::<()>();
            let (db, entered) = (db.clone(), entered.clone());
            let thread = std::thread::spawn(move || {
                block(db.read(&ws(), move |_, _| {
                    entered.send(()).unwrap();
                    let _ = wait.recv();
                    Ok(())
                }))
            });
            (release, thread)
        })
        .collect();
    held.recv().unwrap();
    held.recv().unwrap();
    cx.run_until_parked();
    s.read_with(cx, |s, _| assert!(s.store_busy(), "the wake is in flight"));
    for (release, thread) in readers {
        drop(release);
        thread.join().unwrap().unwrap();
    }
    settle_until(cx, |cx| s.read_with(cx, |s, _| !s.store_busy()));
    settle(cx);
    assert!(
        block(db.latest_all(&ws())).is_ok(),
        "awake on a closed database"
    );
    settle_until(cx, |_| starred_on_disk(&db, "C2"));
}

/// Key reads fail while `fail` is set (a keychain error or a denied prompt).
#[derive(Default)]
struct FlakyKeys {
    inner: MemoryKeySource,
    fail: std::sync::atomic::AtomicBool,
    replaced: std::sync::atomic::AtomicBool,
}

impl KeySource for FlakyKeys {
    fn get_or_create(
        &self,
        ws: &DbId,
    ) -> futures::future::BoxFuture<'_, Result<Key, store::StoreError>> {
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Box::pin(async { Err(store::StoreError::Other("keychain: denied".into())) });
        }
        self.inner.get_or_create(ws)
    }
    fn replace(&self, ws: &DbId) -> futures::future::BoxFuture<'_, Result<Key, store::StoreError>> {
        self.replaced
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.inner.replace(ws)
    }
    fn delete(&self, ws: &DbId) -> futures::future::BoxFuture<'_, Result<(), store::StoreError>> {
        self.inner.delete(ws)
    }
}

#[gpui::test]
async fn an_open_error_that_is_not_unreadable_offers_retry_never_rebuild(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let e = env();
    // First launch writes real data under a working key.
    let keys = Arc::new(FlakyKeys::default());
    let db = SqliteStore::start(
        SqliteConfig {
            dir: e.dir.path().to_path_buf(),
            cache_mb: 8,
        },
        keys.clone(),
    );
    e.stores.lock().unwrap().push(db.clone());
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    drop(s);
    cx.run_until_parked();
    block(db.close(&ws())).unwrap();
    db.shutdown();
    let before = std::fs::read(db.path(&ws())).unwrap();
    assert!(!before.is_empty());

    // Second launch: the keychain refuses. The file is fine, only unavailable.
    keys.fail.store(true, Ordering::SeqCst);
    let db = SqliteStore::start(
        SqliteConfig {
            dir: e.dir.path().to_path_buf(),
            cache_mb: 8,
        },
        keys.clone(),
    );
    e.stores.lock().unwrap().push(db.clone());
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unavailable)
    });
    // Rebuild is refused: the file and the key stay.
    s.update(cx, |s, cx| s.rebuild_cache(cx));
    settle(cx);
    s.read_with(cx, |s, _| {
        assert_eq!(s.store_health(), StoreHealth::Unavailable)
    });
    assert_eq!(std::fs::read(db.path(&ws())).unwrap(), before);
    assert!(
        !keys.replaced.load(Ordering::SeqCst),
        "the key was replaced"
    );

    // Try again with the keychain back: same file, same key, store usable.
    keys.fail.store(false, Ordering::SeqCst);
    s.update(cx, |s, cx| s.retry_store(cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    assert!(!keys.replaced.load(Ordering::SeqCst));
    assert_eq!(std::fs::read(db.path(&ws())).unwrap().len(), before.len());
    // A retry on a healthy session does nothing.
    s.update(cx, |s, cx| s.retry_store(cx));
    settle(cx);
    s.read_with(cx, |s, _| assert_eq!(s.store_health(), StoreHealth::Ok));
}

fn flaky_db(e: &Env, keys: &Arc<FlakyKeys>) -> SqliteStore {
    let db = SqliteStore::start(
        SqliteConfig {
            dir: e.dir.path().to_path_buf(),
            cache_mb: 8,
        },
        keys.clone(),
    );
    e.stores.lock().unwrap().push(db.clone());
    db
}

fn reminder_texts(s: &WorkspaceSession) -> Vec<String> {
    let mut t: Vec<String> = s
        .state()
        .reminders
        .iter()
        .flatten()
        .map(|r| r.text.to_string())
        .collect();
    t.sort();
    t
}

#[gpui::test]
async fn local_edits_made_while_unavailable_and_writes_after_retry_reach_the_disk(
    cx: &mut TestAppContext,
) {
    use std::sync::atomic::Ordering;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let e = env();
    let keys = Arc::new(FlakyKeys::default());
    keys.fail.store(true, Ordering::SeqCst);
    let db = flaky_db(&e, &keys);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unavailable)
    });
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().reminders.is_some())
    });
    let key = DraftKey {
        conversation: cid("C1"),
        thread: None,
    };
    // Local-only state, made while the cache cannot be opened.
    s.update(cx, |s, cx| {
        s.set_draft(key.clone(), "kept for later", cx);
        s.set_starred(cid("C1"), true, cx);
        s.add_reminder("while unavailable".into(), "in 20 minutes".into(), cx);
    });
    settle(cx);
    keys.fail.store(false, Ordering::SeqCst);
    s.update(cx, |s, cx| s.retry_store(cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    // Writes after the retry go to the new store, not the dropped memory one.
    s.update(cx, |s, cx| {
        s.set_starred(cid("C2"), true, cx);
        s.add_reminder("after retry".into(), "in 30 minutes".into(), cx);
    });
    settle(cx);
    s.read_with(cx, |s, _| {
        assert_eq!(
            reminder_texts(s),
            ["after retry", "while unavailable"],
            "the retry keeps what was added meanwhile"
        );
    });
    settle_until(cx, |_| {
        store_read(block(db.local_reminders(&ws()))).is_some_and(|r| r.len() == 2)
            && store_read(block(db.local_starred(&ws()))).is_some_and(|r| r.len() == 2)
            && store_read(block(db.drafts(&ws()))).is_some_and(|d| d.len() == 1)
    });
    drop(s);
    db.shutdown();
    // A fresh store reads it all back.
    let db = flaky_db(&e, &keys);
    let s2 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s2.read_with(cx, |s, _| {
            s.state().reminders.as_ref().is_some_and(|r| r.len() == 2)
                && s.draft(&key).is_some()
                && s.is_starred(&cid("C2"))
        })
    });
    s2.read_with(cx, |s, _| {
        assert!(s.is_starred(&cid("C1")));
        assert_eq!(reminder_texts(s), ["after retry", "while unavailable"]);
    });
}

#[gpui::test]
async fn rebuild_sends_later_writes_to_the_rebuilt_store(cx: &mut TestAppContext) {
    let e = env();
    let before = make_unreadable(cx, &e).await;
    let _ = before;
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unreadable)
    });
    // A write while unreadable starts the writer on the memory store.
    s.update(cx, |s, cx| s.set_starred(cid("C1"), true, cx));
    settle(cx);
    s.update(cx, |s, cx| s.rebuild_cache(cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    s.update(cx, |s, cx| s.set_starred(cid("C2"), true, cx));
    settle_until(cx, |_| {
        store_read(block(db.local_starred(&ws()))).is_some_and(|r| r.contains(&cid("C2")))
    });
}

#[gpui::test]
async fn a_lean_request_during_a_retry_is_kept(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let e = env();
    let keys = Arc::new(FlakyKeys::default());
    keys.fail.store(true, Ordering::SeqCst);
    let db = flaky_db(&e, &keys);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unavailable)
    });
    keys.fail.store(false, Ordering::SeqCst);
    s.update(cx, |s, cx| {
        s.retry_store(cx);
        assert!(s.store_busy());
        s.set_lean(true, cx);
    });
    // The retry runs on a background thread: wait for it to finish, then
    // check the lean request survived it.
    settle_until(cx, |cx| s.read_with(cx, |s, _| !s.store_busy()));
    s.read_with(cx, |s, _| {
        assert!(s.is_lean(), "the lean request is not lost");
    });
    // Lean means the store is closed again.
    settle_until(cx, |_| {
        matches!(block(db.latest_all(&ws())), Err(store::StoreError::Closed))
    });
}

#[gpui::test]
async fn store_writes_happen_off_main_thread(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle(cx);
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| db.last_writer_thread().is_some());
    assert_eq!(db.last_writer_thread().as_deref(), Some("parla-store"));
}

#[gpui::test]
async fn startup_prunes_old_messages_in_background(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s1 = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s1.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    // C2 was never opened, so its ancient message is past retention.
    block(db.apply(
        &ws(),
        domain::PersistOp::Messages {
            conversation: cid("C2"),
            messages: vec![msg("C2", "1000.000001", "ancient")],
        },
    ))
    .unwrap();
    let count = |db: &SqliteStore| {
        block(db.read(&ws(), |c, _| {
            c.query_row(
                "SELECT count(*) FROM messages WHERE conversation_id = 'C2'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| store::StoreError::Other(e.to_string()))
        }))
        .unwrap()
    };
    assert_eq!(count(&db), 1);
    drop(s1);
    cx.run_until_parked();
    let _s2 = start(cx, &e, &db);
    settle_until(cx, |_| count(&db) == 0);
}

/// A first launch (the store opens empty) must still reach the bootstrap and
/// paint the conversations the provider returns.
#[gpui::test]
async fn empty_store_still_bootstraps_and_paints(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| {
            s.state().conversations.len() == 2 && !s.connecting()
        })
    });
}

#[gpui::test]
async fn failed_reopen_after_lean_falls_back_to_memory(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    // The key changes while the store is closed, so the reopen cannot read the file.
    block(e.keys.replace(&store_sqlite::DbId::Workspace(ws()))).unwrap();
    s.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unreadable)
    });
}

/// More than a page of live history is stored above a jumped island. Scrolling
/// down from the island asks the provider for what follows it; the stored
/// rows past the hole are not served as its continuation and the hole stays
/// recorded, moved up to the new page.
#[gpui::test]
async fn scrolling_down_from_an_island_does_not_jump_the_hole(cx: &mut TestAppContext) {
    use domain::test_support::mid;
    let e = env();
    for i in 2..=200 {
        e.provider
            .add_message(msg("C1", &format!("{i}.000000"), "m"));
    }
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    let stored = |n: usize| {
        store_read(block(db.messages_before(&ws(), &cid("C1"), None, 500)))
            .is_some_and(|v| v.len() == n)
    };
    let gaps = || store_read(block(db.gaps(&ws(), &cid("C1")))).unwrap_or_default();
    let pair = |a: &str, b: &str| vec![(ts(a), ts(b))];
    let held =
        |g: Vec<domain::Gap>| -> Vec<_> { g.into_iter().map(|g| (g.after, g.before)).collect() };
    // The newest page, then one older page: 101..200 stored.
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| stored(50));
    s.update(cx, |s, cx| s.load_older(cid("C1"), cx));
    settle_until(cx, |_| stored(100));
    // Jump far below: 1..45 lands as an island under a hole.
    s.update(cx, |s, cx| s.jump_to(mid("C1", "20.000000"), cx));
    settle_until(cx, |_| !gaps().is_empty());
    assert_eq!(held(gaps()), pair("45.000000", "101.000000"));
    // The bottom of the island: what follows comes from the provider.
    s.update(cx, |s, cx| s.focus(cid("C1"), true, true, cx));
    // The page is two store writes: the page (closes 46..95 and records the
    // hole above it, leaving the zero-width (45,46) for a moment) and then
    // `CloseGap(45,95)`. Wait for the settled state, not the first change.
    settle_until(cx, |_| held(gaps()) == pair("95.000000", "101.000000"));
    let newest = s.read_with(cx, |s, _| {
        s.state().windows[&cid("C1")]
            .messages()
            .last()
            .map(|m| m.id.ts.clone())
    });
    assert_eq!(newest, Some(ts("95.000000")));
}

fn island_env(stored_from: u32) -> Env {
    let e = env();
    let all = (2..=200).map(|i| msg("C1", &format!("{i}.000000"), "m"));
    e.provider.add_messages(&cid("C1"), all.collect());
    assert!(stored_from == 101 || stored_from == 151);
    e
}

/// Opens C1 (2..=200 at the provider), keeps `stored_from..=200` stored and
/// jumps to 20: the island 1..=45 under a hole up to `stored_from`.
fn jump_to_island(
    cx: &mut TestAppContext,
    e: &Env,
    db: &SqliteStore,
    stored_from: u32,
) -> Entity<WorkspaceSession> {
    use domain::test_support::mid;
    let s = start(cx, e, db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    let stored = |n: usize| {
        store_read(block(db.messages_before(&ws(), &cid("C1"), None, 500)))
            .is_some_and(|v| v.len() == n)
    };
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| stored(50));
    if stored_from == 101 {
        s.update(cx, |s, cx| s.load_older(cid("C1"), cx));
        settle_until(cx, |_| stored(100));
    }
    s.update(cx, |s, cx| s.jump_to(mid("C1", "20.000000"), cx));
    settle_until(cx, |_| held_gaps(db).len() == 1);
    assert_eq!(
        held_gaps(db),
        [(ts("45.000000"), ts(&format!("{stored_from}.000000")))]
    );
    s
}

fn held_gaps(db: &SqliteStore) -> Vec<(domain::MessageTs, domain::MessageTs)> {
    store_read(block(db.gaps(&ws(), &cid("C1"))))
        .unwrap_or_default()
        .into_iter()
        .map(|g| (g.after, g.before))
        .collect()
}

fn window_newest(
    cx: &mut TestAppContext,
    s: &Entity<WorkspaceSession>,
) -> Option<domain::MessageTs> {
    s.read_with(cx, |s, _| {
        s.state()
            .windows
            .get(&cid("C1"))
            .and_then(|w| w.messages().last().map(|m| m.id.ts.clone()))
    })
}

/// The live end moved far beyond the paging bound while an island sits under
/// a recorded hole. Scrolling down pages inside the hole (its upper end is
/// known), so the island still grows; at the end of the hole the stored rows
/// follow and the hole closes.
#[gpui::test]
async fn scrolling_down_a_hole_does_not_depend_on_the_live_end(cx: &mut TestAppContext) {
    let e = island_env(101);
    let db = sqlite(&e);
    let s = jump_to_island(cx, &e, &db, 101);
    let later = (201..=700).map(|i| msg("C1", &format!("{i}.000000"), "m"));
    e.provider.add_messages(&cid("C1"), later.collect());
    s.update(cx, |s, cx| s.focus(cid("C1"), true, true, cx));
    settle_until(cx, |cx| window_newest(cx, &s) == Some(ts("95.000000")));
    settle_until(cx, |_| {
        held_gaps(&db) == [(ts("95.000000"), ts("101.000000"))]
    });
    // The rest of the hole, then the stored rows over it.
    s.update(cx, |s, cx| s.focus(cid("C1"), true, true, cx));
    settle_until(cx, |cx| window_newest(cx, &s) == Some(ts("145.000000")));
    settle_until(cx, |_| held_gaps(&db).is_empty());
    let w = s.read_with(cx, |s, _| {
        let w = &s.state().windows[&cid("C1")];
        (w.is_live(), w.has_more_after())
    });
    assert_eq!(w, (false, true));
}

/// A hole wider than the paging bound cannot be scrolled into from below.
/// The window returns to the newest messages instead of staying stuck at
/// the bottom of the island with nothing loading.
#[gpui::test]
async fn a_hole_out_of_reach_returns_to_the_newest_messages(cx: &mut TestAppContext) {
    let e = island_env(151);
    let db = sqlite(&e);
    let s = jump_to_island(cx, &e, &db, 151);
    let inside = (1..=500).map(|i| msg("C1", &format!("60.{i:06}"), "m"));
    e.provider.add_messages(&cid("C1"), inside.collect());
    s.update(cx, |s, cx| s.focus(cid("C1"), true, true, cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| {
            s.state()
                .windows
                .get(&cid("C1"))
                .is_some_and(|w| w.is_live())
        })
    });
    assert_eq!(window_newest(cx, &s), Some(ts("200.000000")));
}

/// A live post lands while the counts request is still in flight. The catch-up
/// must start from what was stored before the reconnect, not from that post,
/// or the message sent while offline between the two is skipped for good.
#[gpui::test]
async fn reconnect_catch_up_starts_before_a_live_post_that_beats_the_counts(
    cx: &mut TestAppContext,
) {
    let e = env();
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
    });
    // M1 was posted while offline: on the provider, not stored.
    e.provider.add_message(msg("C1", "2.000000", "offline"));
    e.provider.add_message(msg("C1", "3.000000", "live"));
    e.provider.set_counts(vec![ConversationCounts {
        conversation: cid("C1"),
        latest: Some(ts("3.000000")),
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }]);
    e.provider.hold(Op::Counts);
    e.provider
        .push(ProviderEvent::Connected { reconnect: true });
    settle(cx);
    e.provider
        .push(ProviderEvent::MessagePosted(msg("C1", "3.000000", "live")));
    settle_until(cx, |_| {
        block(db.latest_all(&ws()))
            .ok()
            .and_then(|m| m.get(&cid("C1")).cloned())
            == Some(ts("3.000000"))
    });
    e.provider.release();
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| {
            s.state().windows[&cid("C1")]
                .messages()
                .iter()
                .any(|m| m.id.ts == ts("2.000000"))
        })
    });
}

/// A start remembered for the catch-up (a failed counts left it) came from the
/// old store: a rebuilt, empty one starts from nothing.
#[gpui::test]
async fn clear_cache_forgets_where_the_catch_up_starts(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
    });
    e.provider.add_message(msg("C1", "2.000000", "offline"));
    e.provider.set_counts(vec![ConversationCounts {
        conversation: cid("C1"),
        latest: Some(ts("2.000000")),
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }]);
    e.provider
        .fail_next(Op::Counts, ProviderError::Network("down".into()));
    e.provider
        .push(ProviderEvent::Connected { reconnect: true });
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| {
            s.catch_up_start(&cid("C1")) == Some(ts("1.000000"))
        })
    });
    settle(cx);
    e.provider.hold(Op::Bootstrap);
    s.update(cx, |s, cx| s.clear_cache(cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).is_ok_and(|m| m.is_empty())
    });
    settle(cx);
    s.read_with(cx, |s, _| assert_eq!(s.catch_up_start(&cid("C1")), None));
    e.provider.release();
}

/// C1 is opened, and its newest page stored, while the bootstrap runs: the
/// first sync's read already sees 61, and only what the cache read at startup
/// remembers says the catch-up starts at 1 (61 messages were missed, more than
/// a page).
#[gpui::test]
async fn a_conversation_opened_during_the_bootstrap_still_catches_up(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let first = start(cx, &e, &db);
    settle_until(cx, |cx| {
        first.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    first.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
    });
    // A second launch on the same store, with the provider far ahead.
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    for n in 1..=61 {
        provider.add_message(msg("C1", &format!("{n}.000000"), "m"));
    }
    provider.set_counts(vec![ConversationCounts {
        conversation: cid("C1"),
        latest: Some(ts("61.000000")),
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }]);
    provider.hold(Op::Bootstrap);
    let p: Arc<dyn ChatProvider> = provider.clone();
    let (db2, codec) = (db.clone(), domain::NoExtCodec);
    let s = cx.new(|cx| WorkspaceSession::new_sqlite(p, db2, Arc::new(codec), cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| {
            s.catch_up_start(&cid("C1")) == Some(ts("1.000000"))
        })
    });
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    provider.push(ProviderEvent::MessagePosted(msg("C1", "61.000000", "live")));
    settle_until(cx, |_| {
        block(db.latest_all(&ws()))
            .ok()
            .and_then(|m| m.get(&cid("C1")).cloned())
            == Some(ts("61.000000"))
    });
    provider.release();
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    settle_until(cx, |_| {
        let gaps = block(db.gaps(&ws(), &cid("C1"))).unwrap();
        (2..=61).all(|n| {
            let at = ts(&format!("{n}.000000"));
            block(db.message(&ws(), &cid("C1"), &at)).unwrap().is_some()
                || gaps.iter().any(|g| g.after < at && at < g.before)
        })
    });
}

fn send_calls(e: &Env) -> usize {
    e.provider
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::Send { .. }))
        .count()
}

#[gpui::test]
async fn outbox_writes_land_in_order_so_a_sent_message_leaves_no_row(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    // The ledger turns loaded once the outbox read has been applied.
    let ledger = parla::send_ledger::SendLedger::default();
    s.update(cx, |s, _| s.set_send_ledger(ledger.clone()));
    e.provider
        .push(ProviderEvent::Connected { reconnect: false });
    settle(cx);
    s.update(cx, |s, cx| {
        s.open(cid("C1"), cx);
        for i in 0..20 {
            s.send(cid("C1"), format!("m{i}"), cx);
        }
    });
    // Bootstrap (and with it the outbox load) may land before or after the
    // sends: wait for it, then for every send to settle.
    settle_until(cx, |cx| {
        send_calls(&e) >= 20
            && ledger.is_loaded(&ws())
            && s.read_with(cx, |s, _| s.state().outbox().is_empty())
    });
    // Put then Remove must reach the disk in that order for every message.
    // Every outbox write is queued ahead of this draft on the session's one
    // ordered queue, so once the draft is stored the writer has run them all;
    // checking the table before that would pass without any Put committed.
    let key = DraftKey {
        conversation: cid("C1"),
        thread: None,
    };
    s.update(cx, |s, cx| s.set_draft(key, "barrier", cx));
    settle_until(cx, |_| {
        store_read(block(db.drafts(&ws()))).is_some_and(|d| d.len() == 1)
    });
    let rows = store_read(block(db.outbox(&ws()))).unwrap();
    assert!(rows.is_empty(), "rows left on disk: {}", rows.len());
    // The load's read came after the sends: it must not have brought one back.
    assert_eq!(send_calls(&e), 20, "each message is sent exactly once");
    s.read_with(cx, |s, _| assert!(s.state().outbox().is_empty()));
}

/// The store reads on its own threads, so the read that loads the outbox can
/// still return the row of a send that settled meanwhile (its `Remove` queued
/// or not yet committed). The send must not go out a second time, nor come
/// back as a "may have been sent" row. Here the stale row is put back by hand
/// after the session removed it, which is what that read sees.
#[gpui::test]
async fn a_send_settled_before_the_outbox_loads_is_not_resurrected_by_the_load(
    cx: &mut TestAppContext,
) {
    let e = env();
    let db = sqlite(&e);
    e.provider.hold(Op::Bootstrap);
    let s = start(cx, &e, &db);
    let ledger = parla::send_ledger::SendLedger::default();
    s.update(cx, |s, _| s.set_send_ledger(ledger.clone()));
    e.provider
        .push(ProviderEvent::Connected { reconnect: false });
    settle(cx);
    s.update(cx, |s, cx| {
        s.open(cid("C1"), cx);
        s.send(cid("C1"), "once".to_string(), cx);
    });
    let stale = s.read_with(cx, |s, _| s.state().outbox().first().cloned());
    let stale = stale.expect("the send is in the outbox");
    settle_until(cx, |cx| {
        send_calls(&e) == 1 && s.read_with(cx, |s, _| s.state().outbox().is_empty())
    });
    // The row is gone from the disk too; then the stale read brings it back.
    settle_until(cx, |_| {
        store_read(block(db.outbox(&ws()))).is_some_and(|o| o.is_empty())
    });
    block(db.outbox_put(&ws(), stale)).unwrap();
    e.provider.release();
    // The load's read has been applied: only now can it have resurrected it.
    settle_until(cx, |_| ledger.is_loaded(&ws()));
    assert_eq!(send_calls(&e), 1, "sent again by the load");
    s.read_with(cx, |s, _| {
        assert!(s.state().outbox().is_empty(), "brought back by the load");
    });
}

#[gpui::test]
async fn a_message_sent_while_unavailable_is_not_sent_again_after_retry(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let e = env();
    let keys = Arc::new(FlakyKeys::default());
    let db = flaky_db(&e, &keys);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    e.provider
        .push(ProviderEvent::Connected { reconnect: false });
    settle(cx);
    e.provider.hold(Op::Send);
    s.update(cx, |s, cx| {
        s.open(cid("C1"), cx);
        s.send(cid("C1"), "once".to_string(), cx);
    });
    settle_until(cx, |_| {
        store_read(block(db.outbox(&ws()))).is_some_and(|o| o.len() == 1)
    });
    // Lean mode closes the store; the reopen is refused, so it is Unavailable.
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    keys.fail.store(true, Ordering::SeqCst);
    s.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unavailable)
    });
    // The send completes while only memory can record it.
    e.provider.release();
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().outbox().is_empty())
    });
    keys.fail.store(false, Ordering::SeqCst);
    s.update(cx, |s, cx| s.retry_store(cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    settle(cx);
    assert_eq!(send_calls(&e), 1, "no second send");
    s.read_with(cx, |s, _| {
        assert!(s.state().outbox().is_empty(), "not brought back from disk");
    });
    settle_until(cx, |_| {
        store_read(block(db.outbox(&ws()))).is_some_and(|o| o.is_empty())
    });
}

#[gpui::test]
async fn clear_cache_keeps_unsent_messages(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    e.provider
        .push(ProviderEvent::Connected { reconnect: false });
    settle(cx);
    e.provider.hold(Op::Send);
    s.update(cx, |s, cx| {
        s.open(cid("C1"), cx);
        s.send(cid("C1"), "unsent".to_string(), cx);
    });
    settle_until(cx, |_| {
        store_read(block(db.outbox(&ws()))).is_some_and(|o| o.len() == 1)
    });
    s.update(cx, |s, cx| s.clear_cache(cx));
    settle(cx);
    settle_until(cx, |_| {
        store_read(block(db.outbox(&ws()))).is_some_and(|o| o.len() == 1)
    });
    e.provider.release();
}

#[gpui::test]
async fn clear_cache_during_a_retry_does_nothing(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let e = env();
    let keys = Arc::new(FlakyKeys::default());
    keys.fail.store(true, Ordering::SeqCst);
    let db = flaky_db(&e, &keys);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unavailable)
    });
    keys.fail.store(false, Ordering::SeqCst);
    s.update(cx, |s, cx| {
        s.retry_store(cx);
        s.clear_cache(cx);
    });
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    assert!(
        !keys.replaced.load(Ordering::SeqCst),
        "the cache was not rebuilt under a retry"
    );
}

#[gpui::test]
async fn a_reminder_deleted_while_unavailable_stays_deleted_after_retry(cx: &mut TestAppContext) {
    use components::RemindersSource;
    use std::sync::atomic::Ordering;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let e = env();
    let keys = Arc::new(FlakyKeys::default());
    let db = flaky_db(&e, &keys);
    let s = start(cx, &e, &db);
    e.provider
        .push(ProviderEvent::Connected { reconnect: false });
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().reminders.is_some())
    });
    settle(cx);
    s.update(cx, |s, cx| {
        s.add_reminder("gone".into(), "in 20 minutes".into(), cx)
    });
    settle_until(cx, |_| {
        store_read(block(db.local_reminders(&ws()))).is_some_and(|r| r.len() == 1)
    });
    // Outbox loads once the bootstrap answered, so memory is the newer copy.
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().outbox().is_empty())
    });
    settle(cx);
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    keys.fail.store(true, Ordering::SeqCst);
    s.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unavailable)
    });
    let id = s.read_with(cx, |s, _| {
        s.state().reminders.as_ref().unwrap()[0].id.clone()
    });
    s.update(cx, |s, cx| RemindersSource::delete(s, id, cx));
    settle(cx);
    keys.fail.store(false, Ordering::SeqCst);
    s.update(cx, |s, cx| s.retry_store(cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    settle(cx);
    s.read_with(cx, |s, _| assert!(reminder_texts(s).is_empty()));
    settle_until(cx, |_| {
        store_read(block(db.local_reminders(&ws()))).is_some_and(|r| r.is_empty())
    });
}

#[gpui::test]
async fn a_kind_that_failed_to_load_is_never_deleted_by_a_retry(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let e = env();
    let keys = Arc::new(FlakyKeys::default());
    let db = flaky_db(&e, &keys);
    e.provider.hold(Op::Bootstrap);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().store_ready)
    });
    settle(cx);
    let item = domain::LocalSchedule {
        id: domain::ScheduleId(Arc::from("S1")),
        conversation: cid("C1"),
        thread: None,
        text: Arc::from("later"),
        files: vec![],
        post_at: 4_000_000_000,
        created_ms: 0,
        state: domain::LocalScheduleState::Pending,
    };
    block(db.apply(&ws(), domain::PersistOp::LocalSchedulePut(item))).unwrap();
    // The schedules read fails (the table is out of the way), the rest loads.
    block(db.write(&ws(), |c, _| {
        c.execute_batch("ALTER TABLE local_schedules RENAME TO local_schedules_away")
            .map_err(|e| store::StoreError::Other(e.to_string()))
    }))
    .unwrap();
    e.provider.release();
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().self_user.is_some())
    });
    // The loader marks the kind loaded when it starts the read and clears it
    // when the off-thread read fails, so wait for the failure to land.
    settle_until(cx, |cx| s.read_with(cx, |s, _| !s.local_schedules_loaded()));
    block(db.write(&ws(), |c, _| {
        c.execute_batch("ALTER TABLE local_schedules_away RENAME TO local_schedules")
            .map_err(|e| store::StoreError::Other(e.to_string()))
    }))
    .unwrap();
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    keys.fail.store(true, Ordering::SeqCst);
    s.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unavailable)
    });
    keys.fail.store(false, Ordering::SeqCst);
    s.update(cx, |s, cx| s.retry_store(cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    // The retry's reload lands first, so the disk check below sees any write
    // it made.
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().local_schedules.len() == 1)
    });
    settle(cx);
    assert_eq!(
        store_read(block(db.local_schedules(&ws()))).map(|r| r.len()),
        Some(1),
        "the unread schedules stay on disk"
    );
}

/// A sync whose counts are still in flight when the cache is cleared must not
/// leave the old store's start in `catch_up_from`, but it still finishes from
/// its own starts: the open window gets the messages missed while offline.
#[gpui::test]
async fn a_sync_in_flight_when_the_cache_is_cleared_fills_the_window_and_leaves_no_old_start(
    cx: &mut TestAppContext,
) {
    let e = env();
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
    });
    for n in 2..=61 {
        e.provider
            .add_message(msg("C1", &format!("{n}.000000"), "missed"));
    }
    e.provider.set_counts(vec![ConversationCounts {
        conversation: cid("C1"),
        latest: Some(ts("61.000000")),
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }]);
    e.provider.hold(Op::Counts);
    e.provider
        .push(ProviderEvent::Connected { reconnect: true });
    settle(cx);
    s.update(cx, |s, cx| s.clear_cache(cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).is_ok_and(|m| m.is_empty())
    });
    settle(cx);
    e.provider.release();
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| {
            s.state().windows[&cid("C1")]
                .messages()
                .iter()
                .any(|m| m.id.ts == ts("61.000000"))
        })
    });
    // Beyond the newest page: only the catch-up from the old start fills it.
    s.read_with(cx, |s, _| {
        let w = s.state().windows[&cid("C1")].messages();
        assert!(
            w.iter().any(|m| m.id.ts == ts("2.000000")),
            "the window lacks the oldest missed message ({} held)",
            w.len()
        );
    });
    s.read_with(cx, |s, _| {
        assert_eq!(
            s.catch_up_start(&cid("C1")),
            None,
            "the old store's start leaked into the new generation"
        );
    });
}

/// After Try again the socket is live while the cache is read: the catch-up
/// reads what the disk holds in order and syncs, so what was posted while the
/// store was unavailable is fetched.
#[gpui::test]
async fn retry_store_catches_up_what_the_disk_missed(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let e = env();
    let keys = Arc::new(FlakyKeys::default());
    let db = flaky_db(&e, &keys);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    e.provider
        .push(ProviderEvent::Connected { reconnect: false });
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |_| {
        block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
    });
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    keys.fail.store(true, Ordering::SeqCst);
    s.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Unavailable)
    });
    for n in 2..=61 {
        e.provider
            .add_message(msg("C1", &format!("{n}.000000"), "missed"));
    }
    e.provider.set_counts(vec![ConversationCounts {
        conversation: cid("C1"),
        latest: Some(ts("61.000000")),
        last_read: None,
        unread: false,
        mentions: 0,
        thread_mentions: 0,
    }]);
    keys.fail.store(false, Ordering::SeqCst);
    s.update(cx, |s, cx| s.retry_store(cx));
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.store_health() == StoreHealth::Ok)
    });
    settle_until(cx, |_| {
        block(db.message(&ws(), &cid("C1"), &ts("30.000000")))
            .ok()
            .flatten()
            .is_some()
    });
    // The cache read after Try again is not ordered with the live
    // connection's writes: it must not seed a start the sync already took.
    settle(cx);
    s.read_with(cx, |s, _| {
        assert_eq!(
            s.catch_up_start(&cid("C1")),
            None,
            "the retry's cache read seeded a start"
        );
    });
}

fn window_len(cx: &mut TestAppContext, s: &Entity<WorkspaceSession>) -> usize {
    s.read_with(cx, |s, _| {
        s.state()
            .windows
            .get(&cid("C1"))
            .map_or(0, |w| w.messages().len())
    })
}

/// Load more joins the page below the window's oldest row on screen: the
/// provider's answer (the store has nothing older) is an `OlderLoaded` that
/// joins, so the rows show without scrolling again. (The store's own page,
/// `load_older`'s first branch, has no cheap seam here: the start paint shows
/// every stored row, so no older stored page is left to scroll to.)
#[gpui::test]
async fn load_more_puts_the_provider_page_on_screen(cx: &mut TestAppContext) {
    let e = env();
    for i in 2..=200 {
        e.provider
            .add_message(msg("C1", &format!("{i}.000000"), "m"));
    }
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |cx| window_len(cx, &s) == 50);
    s.update(cx, |s, cx| s.load_older(cid("C1"), cx));
    settle_until(cx, |cx| window_len(cx, &s) == 100);
}

/// The reducer asks again for an older page that did not join (its row was
/// deleted meanwhile); a load more issued while that ask is out adds nothing.
#[gpui::test]
async fn a_scroll_while_the_reducer_asks_again_adds_no_second_page(cx: &mut TestAppContext) {
    use domain::test_support::mid;
    let e = env();
    for i in 2..=300 {
        e.provider
            .add_message(msg("C1", &format!("{i}.000000"), "m"));
    }
    let db = sqlite(&e);
    let s = start(cx, &e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.sync_progress().done() && !s.connecting())
    });
    s.update(cx, |s, cx| s.open(cid("C1"), cx));
    settle_until(cx, |cx| window_len(cx, &s) == 50);
    e.provider.hold(Op::History);
    s.update(cx, |s, cx| s.load_older(cid("C1"), cx));
    settle(cx);
    e.provider
        .push_event(domain::ProviderEvent::MessageDeleted(mid(
            "C1",
            "251.000000",
        )));
    settle_until(cx, |cx| window_len(cx, &s) == 49);
    e.provider.release_newest();
    settle(cx);
    let asked = e.provider.request_count();
    s.update(cx, |s, cx| s.load_older(cid("C1"), cx));
    settle(cx);
    assert_eq!(e.provider.request_count(), asked, "no second ask");
    e.provider.release();
    settle_until(cx, |cx| window_len(cx, &s) >= 99);
    settle(cx);
    assert_eq!(window_len(cx, &s), 99, "exactly one page was added");
}

fn draft_key() -> DraftKey {
    DraftKey {
        conversation: cid("C1"),
        thread: None,
    }
}

/// A started session whose bootstrap landed and whose conversations are stored.
fn started_and_stored(
    cx: &mut TestAppContext,
    e: &Env,
    db: &SqliteStore,
) -> Entity<WorkspaceSession> {
    let s = start(cx, e, db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    settle_until(cx, |_| {
        store_read(block(db.conversations(&ws()))).is_some_and(|c| c.len() == 2)
    });
    s
}

/// A draft typed while the store is closed for lean mode is rewritten from
/// memory when the store reopens.
#[gpui::test]
async fn a_draft_changed_while_lean_is_stored_after_wake(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = started_and_stored(cx, &e, &db);
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    s.update(cx, |s, cx| s.set_draft(draft_key(), "typed while lean", cx));
    settle(cx);
    s.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |_| {
        store_read(block(db.drafts(&ws()))).is_some_and(|d| d.len() == 1)
    });
}

/// An unsent message queued while lean reaches the disk on wake.
#[gpui::test]
async fn an_outbox_item_queued_while_lean_is_stored_after_wake(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = started_and_stored(cx, &e, &db);
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    e.provider
        .fail_next(Op::Send, ProviderError::Network("offline".into()));
    s.update(cx, |s, cx| s.send(cid("C2"), "unsent".to_string(), cx));
    settle(cx);
    s.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |_| {
        store_read(block(db.outbox(&ws()))).is_some_and(|o| o.len() == 1)
    });
}

/// An unsent message sent for good while lean is gone from the disk on wake.
#[gpui::test]
async fn an_outbox_item_removed_while_lean_is_gone_after_wake(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = started_and_stored(cx, &e, &db);
    e.provider
        .push(ProviderEvent::Connected { reconnect: false });
    settle(cx);
    e.provider.hold(Op::Send);
    s.update(cx, |s, cx| {
        s.open(cid("C1"), cx);
        s.send(cid("C1"), "once".to_string(), cx);
    });
    settle_until(cx, |_| {
        store_read(block(db.outbox(&ws()))).is_some_and(|o| o.len() == 1)
    });
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    // The send completes while the store is closed.
    e.provider.release();
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().outbox().is_empty())
    });
    s.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |cx| s.read_with(cx, |s, _| !s.is_lean()));
    settle_until(cx, |_| {
        store_read(block(db.outbox(&ws()))).is_some_and(|o| o.is_empty())
    });
    assert_eq!(send_calls(&e), 1, "no second send");
}

/// A read marker applied while lean is stored on wake.
#[gpui::test]
async fn a_read_marker_applied_while_lean_is_stored_after_wake(cx: &mut TestAppContext) {
    let e = env();
    let db = sqlite(&e);
    let s = started_and_stored(cx, &e, &db);
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    e.provider.push(ProviderEvent::ReadMarker {
        conversation: cid("C1"),
        ts: ts("1.000000"),
    });
    settle(cx);
    s.update(cx, |s, cx| s.set_lean(false, cx));
    settle_until(cx, |_| {
        store_read(block(db.conversations(&ws()))).is_some_and(|c| {
            c.iter()
                .any(|c| c.id == cid("C1") && c.last_read == Some(ts("1.000000")))
        })
    });
}

/// While lean no write reaches the closed store, so none fails.
#[gpui::test]
async fn no_store_write_is_attempted_while_lean(cx: &mut TestAppContext) {
    let logs = tempfile::tempdir().unwrap();
    parla::log::init(logs.path());
    parla::log::warn("probe");
    let lines = || parla::log::tail(logs.path(), 200).join("\n");
    assert!(
        lines().contains("probe"),
        "the log sink is not this test's (another test set it first)"
    );
    let e = env();
    let db = sqlite(&e);
    let s = started_and_stored(cx, &e, &db);
    s.update(cx, |s, cx| s.set_lean(true, cx));
    settle(cx);
    s.update(cx, |s, cx| s.set_draft(draft_key(), "typed while lean", cx));
    e.provider.push(ProviderEvent::ReadMarker {
        conversation: cid("C1"),
        ts: ts("1.000000"),
    });
    e.provider
        .fail_next(Op::Send, ProviderError::Network("offline".into()));
    s.update(cx, |s, cx| s.send(cid("C2"), "unsent".to_string(), cx));
    settle(cx);
    let log = lines();
    assert!(!log.contains("store persist failed"), "{log}");
    assert!(!log.contains("draft save failed"), "{log}");
    assert!(!log.contains("outbox write failed"), "{log}");
}

/// One launch over `dir` with `keys`: opens C1, waits until its message is on
/// disk, then quits. Returns the store health that launch saw.
fn launch(
    cx: &mut TestAppContext,
    e: &Env,
    dir: &std::path::Path,
    keys: &Arc<MemoryKeySource>,
) -> StoreHealth {
    let db = SqliteStore::start(
        SqliteConfig {
            dir: dir.to_path_buf(),
            cache_mb: 8,
        },
        keys.clone(),
    );
    e.stores.lock().unwrap().push(db.clone());
    let s = start(cx, e, &db);
    settle_until(cx, |cx| {
        s.read_with(cx, |s, _| s.state().conversations.len() == 2)
    });
    let health = s.read_with(cx, |s, _| s.store_health());
    if health == StoreHealth::Ok {
        s.update(cx, |s, cx| s.open(cid("C1"), cx));
        settle_until(cx, |_| {
            block(db.latest_all(&ws())).map(|m| m.len()).unwrap_or(0) == 1
        });
    }
    drop(s);
    cx.run_until_parked();
    db.shutdown(); // a real quit closes the store
    health
}

/// PAR-148: a release build keeps store keys in the keychain and a debug build
/// in the development credentials file. Both used `<data>/store`, so whichever
/// ran second met a file sealed with the other's key: "store unreadable" on
/// every launch, every conversation loaded from the server. Each key backend
/// now has its own store directory.
#[gpui::test]
async fn release_and_dev_builds_each_reopen_their_own_cache(cx: &mut TestAppContext) {
    use parla::dev_credentials::{Backend, store_dir};
    let e = env();
    let data = e.dir.path();
    // Two key sources that never share a key, like the keychain and the file.
    let keychain = Arc::new(MemoryKeySource::default());
    let dev_file = Arc::new(MemoryKeySource::default());
    let release = store_dir(data, Backend::Keychain);
    let dev = store_dir(data, Backend::DevFile);

    assert_eq!(launch(cx, &e, &release, &keychain), StoreHealth::Ok);
    assert_eq!(
        launch(cx, &e, &dev, &dev_file),
        StoreHealth::Ok,
        "the dev build opens its own cache, not the release build's"
    );
    // Both reopen their cache on the next launch, in either order.
    assert_eq!(launch(cx, &e, &release, &keychain), StoreHealth::Ok);
    assert_eq!(launch(cx, &e, &dev, &dev_file), StoreHealth::Ok);
}
