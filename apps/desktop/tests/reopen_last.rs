//! Restarting Parla reopens each workspace on the conversation its main window
//! showed: two app lifetimes over the same data dir and encrypted store, with
//! `FakeProvider` accounts.

use std::sync::Arc;

use crate::support::*;
use domain::ConversationId;
use domain::test_support::{FakeProvider, cid, conv, member, msg, uid};
use gpui::{Entity, TestAppContext};
use parla::root_view::SqliteHandle;
use parla::workspaces::Workspaces;
use store::Store as _;
use store_sqlite::{SqliteConfig, SqliteStore};

/// Two accounts `w1` and `w2`, each with channels `C1` and `C2`.
fn providers(caps: Option<domain::Capabilities>) -> Vec<Arc<FakeProvider>> {
    ["w1", "w2"]
        .iter()
        .map(|id| {
            let mut p = FakeProvider::new(id, uid("u1"));
            if let Some(c) = &caps {
                p = p.with_capabilities(c.clone());
            }
            p.add_conversation(conv("C1", "general"));
            p.add_conversation(conv("C2", "random"));
            p.add_member(member("u1", "Me"));
            p.add_message(msg("C1", "1.000000", "one"));
            p.add_message(msg("C2", "2.000000", "two"));
            Arc::new(p)
        })
        .collect()
}

/// The second launch's store, closed when the test ends (SQLCipher's exit
/// hook must not run under a live store thread).
struct Relaunch(SqliteStore);

impl Drop for Relaunch {
    fn drop(&mut self) {
        self.0.shutdown();
    }
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    futures::executor::block_on(f)
}

fn selected(w: &Entity<Workspaces>, id: &str, cx: &mut TestAppContext) -> Option<ConversationId> {
    w.read_with(cx, |w, cx| {
        w.session(&key(id))
            .and_then(|s| s.read(cx).selected().cloned())
    })
}

fn open(w: &Entity<Workspaces>, id: &str, c: &str, cx: &mut TestAppContext) {
    let s = w.read_with(cx, |w, _| w.session(&key(id)).unwrap());
    s.update(cx, |s, cx| s.open(cid(c), cx));
}

/// Quits the first launch (its store closes) and starts a second one over the
/// same data dir.
fn relaunch(
    cx: &mut TestAppContext,
    e: &Env,
    first: Entity<Workspaces>,
) -> (Entity<Workspaces>, Relaunch) {
    drop(first);
    settle(cx);
    e.sqlite.shutdown();
    let db = SqliteStore::start(
        SqliteConfig {
            dir: e.data.join("store"),
            cache_mb: 8,
        },
        e.keys.clone(),
    );
    let guard = Relaunch(db.clone());
    cx.update(|cx| cx.set_global(SqliteHandle(db)));
    (workspaces(cx, e), guard)
}

#[gpui::test]
async fn a_restart_reopens_each_workspace_on_its_last_conversation(cx: &mut TestAppContext) {
    let e = env_with(cx, "{}", providers(None));
    let w = workspaces(cx, &e);
    assert_eq!(
        selected(&w, "w1", cx),
        None,
        "nothing open on a first launch"
    );
    open(&w, "w1", "C2", cx);
    open(&w, "w2", "C1", cx);
    // A pop-out's conversation is not the main window's.
    let s2 = w.read_with(cx, |w, _| w.session(&key("w2")).unwrap());
    s2.update(cx, |s, cx| s.open_unfocused(cid("C2"), cx));
    settle_until(cx, |_| {
        block(e.sqlite.last_open(&key("w1"))).ok().flatten() == Some(cid("C2"))
            && block(e.sqlite.last_open(&key("w2"))).ok().flatten() == Some(cid("C1"))
    });

    let (w, _db) = relaunch(cx, &e, w);
    settle_until(cx, |cx| {
        selected(&w, "w1", cx).is_some() && selected(&w, "w2", cx).is_some()
    });
    assert_eq!(selected(&w, "w1", cx), Some(cid("C2")));
    assert_eq!(selected(&w, "w2", cx), Some(cid("C1")));
    // It opened as a conversation the user looks at: its newest page is shown.
    w.read_with(cx, |w, cx| {
        let s = w.session(&key("w1")).unwrap();
        let s = s.read(cx);
        let win = s.state().windows.get(&cid("C2")).expect("C2 loaded");
        assert!(win.messages().iter().any(|m| &*m.text == "two"));
    });
}

#[gpui::test]
async fn a_conversation_gone_while_closed_is_not_reopened(cx: &mut TestAppContext) {
    let caps = domain::Capabilities {
        conversation_lookup: true,
        ..Default::default()
    };
    let e = env_with(cx, "{}", providers(Some(caps)));
    let w = workspaces(cx, &e);
    open(&w, "w1", "C2", cx);
    open(&w, "w2", "C2", cx);
    settle_until(cx, |_| {
        block(e.sqlite.last_open(&key("w1"))).ok().flatten() == Some(cid("C2"))
            && block(e.sqlite.last_open(&key("w2"))).ok().flatten() == Some(cid("C2"))
    });
    // While Parla was closed, C2 was deleted in w1 only.
    e.providers[0].remove_conversation(&cid("C2"));

    let (w, _db) = relaunch(cx, &e, w);
    settle_until(cx, |cx| {
        w.read_with(cx, |w, cx| {
            !w.session(&key("w1"))
                .unwrap()
                .read(cx)
                .state()
                .conversations
                .contains_key(&cid("C2"))
        })
    });
    settle(cx);
    assert_ne!(
        selected(&w, "w1", cx),
        Some(cid("C2")),
        "a gone conversation is not shown"
    );
    assert_eq!(
        selected(&w, "w2", cx),
        Some(cid("C2")),
        "the other workspace keeps its own"
    );
}

#[gpui::test]
async fn a_saved_conversation_the_workspace_never_lists_falls_back_to_none(
    cx: &mut TestAppContext,
) {
    let e = env_with(cx, "{}", providers(None));
    let w = workspaces(cx, &e);
    // A conversation id the store and the provider know nothing about.
    block(e.sqlite.last_open_put(&key("w1"), Some(cid("C404")))).unwrap();
    open(&w, "w2", "C1", cx);
    settle_until(cx, |_| {
        block(e.sqlite.last_open(&key("w2"))).ok().flatten() == Some(cid("C1"))
    });

    let (w, _db) = relaunch(cx, &e, w);
    settle_until(cx, |cx| selected(&w, "w2", cx).is_some());
    settle(cx);
    assert_eq!(selected(&w, "w1", cx), None, "the default: nothing open");
    assert_eq!(selected(&w, "w2", cx), Some(cid("C1")));
}
