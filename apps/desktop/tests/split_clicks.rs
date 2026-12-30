//! ⌥-click on macOS, middle click on Linux and Windows: a sidebar row or a
//! search hit opens in a new pane to the right
//! (`docs/design/split-panes.md`, "Opening things: routing").

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use components::SearchScope;
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, ts, uid};
use domain::{Capabilities, MessageId, NoExtCodec, PersistOp};
use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, px};
use parla::providers::ProviderRegistry;
use parla::root_view::{Pane, RootView};
use settings::{ConfigPaths, WorkspaceKey};
use store::{MemoryStore, Store};
use store_sqlite::{MemoryKeySource, SqliteConfig, SqliteStore};

const MAC: bool = cfg!(target_os = "macos");
const SEARCHED: &str = "1700000000.000000";
/// Room for two panes.
const WIDE: f32 = 2100.0;
/// The narrowest window.
const NARROW: f32 = 800.0;

type Window<'a> = (
    tempfile::TempDir,
    Entity<RootView>,
    &'a mut VisualTestContext,
);

/// C1 in the only pane of a window `width` wide.
fn window(width: f32, store: Arc<dyn Store>, cx: &mut TestAppContext) -> Window<'_> {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    // Server search gives the search screen its People and Conversations tabs.
    let caps = Capabilities {
        search: true,
        ..Default::default()
    };
    let p = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Bob"));
    p.add_message(msg("C1", "1700000100.000000", "hello"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let (view, cx) = cx.add_window_view(|w, cx| RootView::new(&registry, store, w, cx));
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(gpui::size(px(width), px(900.0)));
    frames(cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    frames(cx);
    view.update_in(cx, |v, w, cx| v.focus_pane(Pane::Composer, w, cx));
    frames(cx);
    (dir, view, cx)
}

fn memory_window(width: f32, cx: &mut TestAppContext) -> Window<'_> {
    window(width, Arc::new(MemoryStore::default()), cx)
}

fn frames(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    for _ in 0..2 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

#[track_caller]
fn centre(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Point<gpui::Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
        .center()
}

#[track_caller]
fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = centre(cx, selector);
    cx.simulate_click(at, Modifiers::none());
    frames(cx);
}

#[track_caller]
fn option_click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = centre(cx, selector);
    cx.simulate_click(at, Modifiers::alt());
    frames(cx);
}

#[track_caller]
fn middle_click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = centre(cx, selector);
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.simulate_mouse_down(at, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Middle, Modifiers::none());
    frames(cx);
}

/// The platform's click that opens in a new pane.
#[track_caller]
fn split_click(cx: &mut VisualTestContext, selector: &'static str) {
    if MAC {
        option_click(cx, selector);
    } else {
        middle_click(cx, selector);
    }
}

fn contents(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Vec<String> {
    view.read_with(cx, |v, cx| v.split_contents(cx))
}

fn focused_pane(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Option<usize> {
    view.update_in(cx, |v, window, cx| {
        v.split_focus_handles(cx)
            .iter()
            .position(|h| h.contains_focused(window, cx))
    })
}

#[gpui::test]
async fn a_sidebar_row_opens_in_a_new_pane(cx: &mut TestAppContext) {
    let (_dir, view, cx) = memory_window(WIDE, cx);
    split_click(cx, "sidebar-row-C2");
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
    assert_eq!(focused_pane(&view, cx), Some(1));
    // One already on screen is focused, not shown twice.
    split_click(cx, "sidebar-row-C1");
    assert_eq!(contents(&view, cx), ["C1", "C2"]);
    assert_eq!(focused_pane(&view, cx), Some(0));
}

#[gpui::test]
async fn a_plain_click_keeps_one_pane(cx: &mut TestAppContext) {
    let (_dir, view, cx) = memory_window(WIDE, cx);
    click(cx, "sidebar-row-C2");
    assert_eq!(contents(&view, cx), ["C2"]);
}

/// The other platform's click does what it did before: on macOS a middle
/// click does nothing, elsewhere Alt-click is a plain click.
#[gpui::test]
async fn the_other_platforms_click_opens_no_pane(cx: &mut TestAppContext) {
    let (_dir, view, cx) = memory_window(WIDE, cx);
    if MAC {
        middle_click(cx, "sidebar-row-C2");
        assert_eq!(contents(&view, cx), ["C1"]);
    } else {
        option_click(cx, "sidebar-row-C2");
        assert_eq!(contents(&view, cx), ["C2"]);
    }
}

/// As "Open in Split": nothing happens without room for a second pane.
#[gpui::test]
async fn a_split_click_without_room_changes_nothing(cx: &mut TestAppContext) {
    let (_dir, view, cx) = memory_window(NARROW, cx);
    split_click(cx, "sidebar-row-C2");
    assert_eq!(contents(&view, cx), ["C1"]);
}

/// Opens search in `scope` and waits for a first hit for `query`.
fn search(view: &Entity<RootView>, scope: SearchScope, query: &str, cx: &mut VisualTestContext) {
    view.update_in(cx, |v, w, cx| v.open_search(w, cx));
    frames(cx);
    let panel = view.read_with(cx, |v, cx| v.search_panel(cx).unwrap().clone());
    panel.update(cx, |p, cx| {
        p.set_scope(scope, cx);
        p.set_query(query, cx);
    });
    cx.executor().advance_clock(Duration::from_millis(400));
    let deadline = Instant::now() + Duration::from_secs(60);
    while cx.debug_bounds("search-hit-0").is_none() {
        assert!(Instant::now() < deadline, "no hit for {query}");
        std::thread::sleep(Duration::from_millis(10));
        frames(cx);
    }
}

#[gpui::test]
async fn a_conversation_hit_opens_in_a_new_pane(cx: &mut TestAppContext) {
    let (_dir, view, cx) = memory_window(WIDE, cx);
    search(&view, SearchScope::Conversations, "random", cx);
    split_click(cx, "search-hit-0");
    assert_eq!(contents(&view, cx).len(), 2);
    assert_eq!(
        view.read_with(cx, |v, cx| v.shown_conversation(cx).cloned()),
        Some(cid("C2"))
    );
    assert_eq!(focused_pane(&view, cx), Some(1));
}

/// A person hit is a profile, not a conversation.
#[gpui::test]
async fn a_person_hit_opens_no_pane(cx: &mut TestAppContext) {
    let (_dir, view, cx) = memory_window(WIDE, cx);
    search(&view, SearchScope::People, "Bob", cx);
    split_click(cx, "search-hit-0");
    assert_eq!(contents(&view, cx).len(), 1);
}

/// Closes the store when the test ends (see `unreads.rs`).
struct Shutdown(SqliteStore);

impl Drop for Shutdown {
    fn drop(&mut self) {
        self.0.shutdown();
    }
}

/// A store holding an old message of C2, for the search to find.
async fn cached_store(dir: &Path) -> (SqliteStore, Shutdown) {
    let ws = WorkspaceKey::new("fake", "w1");
    let db = SqliteStore::start(
        SqliteConfig {
            dir: dir.to_path_buf(),
            cache_mb: 8,
        },
        Arc::new(MemoryKeySource::default()),
    );
    let guard = Shutdown(db.clone());
    db.open(&ws, Arc::new(NoExtCodec)).await.unwrap();
    db.apply(
        &ws,
        PersistOp::Conversations(vec![conv("C1", "general"), conv("C2", "random")]),
    )
    .await
    .unwrap();
    let mut old = msg("C2", SEARCHED, "the deploy finished late");
    old.author = Some(uid("u2"));
    db.apply(
        &ws,
        PersistOp::Messages {
            conversation: cid("C2"),
            messages: vec![old],
        },
    )
    .await
    .unwrap();
    (db, guard)
}

#[gpui::test]
async fn a_message_hit_opens_in_a_new_pane_at_the_message(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let data = tempfile::tempdir().unwrap();
    let (db, _guard) = cached_store(data.path()).await;
    let (_dir, view, cx) = window(WIDE, Arc::new(db), cx);
    search(&view, SearchScope::Messages, "deploy", cx);
    split_click(cx, "search-hit-0");
    assert_eq!(contents(&view, cx).len(), 2);
    assert_eq!(focused_pane(&view, cx), Some(1));
    let id = MessageId {
        conversation: cid("C2"),
        ts: ts(SEARCHED),
    };
    let timeline = view.read_with(cx, |v, cx| v.timeline(cx).unwrap().clone());
    let deadline = Instant::now() + Duration::from_secs(60);
    while !timeline.read_with(cx, |t, _| t.selected() == Some(&id)) {
        assert!(Instant::now() < deadline, "the hit is not revealed");
        std::thread::sleep(Duration::from_millis(10));
        frames(cx);
    }
}
