//! Drafts and the sidebar entry points through the app: the Drafts view lists
//! what the store kept, opens a draft into its composer and deletes one; the
//! New message and "+" buttons open the right picker; collapsed sections are
//! kept per workspace.

use std::sync::Arc;

use components::{
    DraftsEvent, DraftsSource, PickerDelegate as _, SidebarEvent, SidebarRow, SidebarSection,
    SidebarSource, SwitchScope, SwitchTarget,
};
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, ts, uid};
use domain::{ComposedText, ConversationKind, DraftKey};
use gpui::{Entity, TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::{ConfigPaths, WorkspaceKey};
use store::{MemoryStore, Store};

fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, ConfigPaths::at(dir.path()));
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    dir
}

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

fn key(c: &str, thread: Option<&str>) -> DraftKey {
    DraftKey {
        conversation: cid(c),
        thread: thread.map(ts),
    }
}

fn provider() -> Arc<FakeProvider> {
    provider_with(true)
}

fn provider_with(open_direct: bool) -> Arc<FakeProvider> {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(domain::Capabilities {
            open_direct,
            threads: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(conv("C2", "random"));
    let mut dm = conv("D1", "");
    dm.kind = ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    p.add_conversation(dm);
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Ana"));
    p.add_member(member("u3", "Bo"));
    p.add_messages(&cid("C2"), vec![msg("C2", "1.000000", "root")]);
    p
}

async fn seeded_store() -> Arc<MemoryStore> {
    let store = Arc::new(MemoryStore::default());
    store
        .draft_put(
            &ws(),
            key("C2", None),
            Some(ComposedText::plain("hello")),
            100,
        )
        .await
        .unwrap();
    store
        .draft_put(
            &ws(),
            key("C2", Some("1.000000")),
            Some(ComposedText::plain("in the thread")),
            200,
        )
        .await
        .unwrap();
    store
}

async fn start(
    cx: &mut TestAppContext,
    store: Arc<MemoryStore>,
) -> (Entity<RootView>, &mut VisualTestContext) {
    start_with(cx, store, provider()).await
}

async fn start_with(
    cx: &mut TestAppContext,
    store: Arc<MemoryStore>,
    p: Arc<FakeProvider>,
) -> (Entity<RootView>, &mut VisualTestContext) {
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = store;
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, st, window, cx));
    cx.run_until_parked();
    (view, cx)
}

fn open_drafts(view: &Entity<RootView>, cx: &mut VisualTestContext) {
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| SidebarSource::open_drafts(s, cx));
    cx.run_until_parked();
}

#[gpui::test]
async fn the_drafts_view_lists_what_the_store_kept(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, seeded_store().await).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    assert_eq!(session.read_with(cx, |s, _| s.drafts_entry()), Some(2));
    open_drafts(&view, cx);
    let drafts = view.read_with(cx, |v, cx| v.drafts_view(cx).cloned().expect("drafts open"));
    let rows = cx.update(|_, cx| drafts.read(cx).rows(cx));
    let places: Vec<_> = rows.iter().map(|r| r.place.clone()).collect();
    assert_eq!(places, ["Thread in #random", "#random"]);
}

#[gpui::test]
async fn opening_a_draft_puts_it_in_its_composer(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, seeded_store().await).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    open_drafts(&view, cx);
    let drafts = view.read_with(cx, |v, cx| v.drafts_view(cx).cloned().unwrap());
    drafts.update(cx, |_, cx| cx.emit(DraftsEvent::Open(key("C2", None))));
    cx.run_until_parked();
    assert_eq!(
        session.read_with(cx, |s, _| s.selected().cloned()),
        Some(cid("C2"))
    );
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    assert_eq!(
        composer.read_with(cx, |c, cx| c.text(cx).to_string()),
        "hello"
    );
    assert!(view.read_with(cx, |v, cx| v.drafts_view(cx).is_none()));

    // A thread draft opens the thread with the draft in the thread composer.
    open_drafts(&view, cx);
    let drafts = view.read_with(cx, |v, cx| v.drafts_view(cx).cloned().unwrap());
    drafts.update(cx, |_, cx| {
        cx.emit(DraftsEvent::Open(key("C2", Some("1.000000"))))
    });
    cx.run_until_parked();
    let panel = view.read_with(cx, |v, cx| {
        v.thread_panel(cx).cloned().expect("thread open")
    });
    let text = cx.update(|_, cx| panel.read(cx).composer().read(cx).text(cx).to_string());
    assert_eq!(text, "in the thread");
}

#[gpui::test]
async fn deleting_a_draft_removes_it_from_the_store(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let store = seeded_store().await;
    let (view, cx) = start(cx, store.clone()).await;
    let session = session_of(&view, cx).await;
    for k in [key("C2", None), key("C2", Some("1.000000"))] {
        session.update(cx, |s, cx| DraftsSource::delete_draft(s, k, cx));
        cx.run_until_parked();
    }
    assert!(store.drafts(&ws()).await.unwrap().is_empty());
    assert_eq!(session.read_with(cx, |s, _| s.drafts_entry()), None);
}

#[gpui::test]
async fn deleting_the_open_conversations_draft_empties_its_composer(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let store = seeded_store().await;
    let (view, cx) = start(cx, store.clone()).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C2"), cx));
    cx.run_until_parked();
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    assert_eq!(
        composer.read_with(cx, |c, cx| c.text(cx).to_string()),
        "hello"
    );
    session.update(cx, |s, cx| {
        DraftsSource::delete_draft(s, key("C2", None), cx)
    });
    cx.run_until_parked();
    assert_eq!(composer.read_with(cx, |c, cx| c.text(cx).to_string()), "");
    // Leaving does not save it back.
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    assert_eq!(store.drafts(&ws()).await.unwrap().len(), 1);
}

fn collapsed(rows: &[SidebarRow]) -> Vec<SidebarSection> {
    rows.iter()
        .filter_map(|r| match r {
            SidebarRow::Header {
                section,
                collapsed: true,
                ..
            } => Some(*section),
            _ => None,
        })
        .collect()
}

#[gpui::test]
async fn a_collapsed_section_stays_collapsed_after_a_restart(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let store = Arc::new(MemoryStore::default());
    {
        let (view, cx) = start(cx, store.clone()).await;
        let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
        session.update(cx, |s, cx| s.toggle_section(SidebarSection::Channels, cx));
        cx.run_until_parked();
        assert_eq!(
            collapsed(&session.read_with(cx, SidebarSource::rows)),
            [SidebarSection::Channels]
        );
    }
    assert!(
        store
            .sidebar_collapsed(&ws())
            .await
            .unwrap()
            .contains("channels")
    );
    let (view, cx) = start(cx, store.clone()).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    assert_eq!(
        collapsed(&session.read_with(cx, SidebarSource::rows)),
        [SidebarSection::Channels]
    );
    session.update(cx, |s, cx| s.toggle_section(SidebarSection::Channels, cx));
    cx.run_until_parked();
    assert!(store.sidebar_collapsed(&ws()).await.unwrap().is_empty());
}

fn emit(view: &Entity<RootView>, cx: &mut VisualTestContext, ev: SidebarEvent) {
    let sidebar = view.read_with(cx, |v, _| v.sidebar().unwrap().clone());
    sidebar.update(cx, |_, cx| cx.emit(ev));
    cx.run_until_parked();
}

/// The open switcher's scope and the kinds of what it lists.
fn switcher(view: &Entity<RootView>, cx: &mut VisualTestContext) -> (SwitchScope, Vec<String>) {
    let picker = view.read_with(cx, |v, _| {
        v.quick_switcher().cloned().expect("switcher open")
    });
    cx.update(|_, cx| {
        let d = picker.read(cx).delegate();
        let labels = d
            .matches()
            .iter()
            .map(|i| match &i.target {
                SwitchTarget::Conversation(c) => format!("c:{}", i.label).replace(&*c.0, ""),
                SwitchTarget::Person(_) => format!("p:{}", i.label),
                SwitchTarget::Thread(_) | SwitchTarget::File(_) => format!("r:{}", i.label),
                SwitchTarget::NewGroup => "new-group".to_string(),
                SwitchTarget::Go(_) => format!("go:{}", i.label),
            })
            .collect();
        (d.scope(), labels)
    })
}

#[gpui::test]
async fn the_sidebar_buttons_open_the_right_picker(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;

    emit(&view, cx, SidebarEvent::BrowseChannels);
    let (scope, mut items) = switcher(&view, cx);
    items.sort();
    assert_eq!(scope, SwitchScope::Channels);
    assert_eq!(items, ["c:general", "c:random"]);
    emit(&view, cx, SidebarEvent::BrowseChannels); // a second press closes it
    assert!(view.read_with(cx, |v, _| v.quick_switcher().is_none()));

    emit(&view, cx, SidebarEvent::BrowsePeople);
    let (scope, mut items) = switcher(&view, cx);
    items.sort();
    assert_eq!(scope, SwitchScope::People);
    assert_eq!(items, ["c:Ana", "p:Bo"]);
    emit(&view, cx, SidebarEvent::BrowsePeople);

    emit(&view, cx, SidebarEvent::NewMessage);
    let (scope, items) = switcher(&view, cx);
    assert_eq!(scope, SwitchScope::Compose);
    assert_eq!(items.len(), 4);
}

#[gpui::test]
async fn picking_from_new_message_focuses_that_composer(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    emit(&view, cx, SidebarEvent::NewMessage);
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    picker.update(cx, |p, cx| p.set_query("random", cx));
    let first = cx.update(|_, cx| picker.read(cx).delegate().matches()[0].target.clone());
    assert_eq!(first, SwitchTarget::Conversation(cid("C2")));
    picker.update(cx, |p, cx| p.confirm(cx));
    cx.run_until_parked();
    assert_eq!(
        session.read_with(cx, |s, _| s.selected().cloned()),
        Some(cid("C2"))
    );
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    let focused = cx.update(|window, cx| {
        gpui::Focusable::focus_handle(composer.read(cx), cx).is_focused(window)
    });
    assert!(focused, "the composer has the keyboard");
}

#[gpui::test]
async fn the_workspace_name_opens_the_workspace_menu(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
    emit(
        &view,
        cx,
        SidebarEvent::WorkspaceMenu {
            position: gpui::point(gpui::px(80.0), gpui::px(60.0)),
        },
    );
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.notify_menu().is_some()));
    // Preferences and Sign out are on it.
    let labels = view.read_with(cx, |v, cx| {
        v.notify_menu()
            .unwrap()
            .read(cx)
            .extra_labels()
            .into_iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
    });
    for want in ["Settings…", "Sign out"] {
        assert!(
            labels.iter().any(|l| l == want),
            "{want} missing: {labels:?}"
        );
    }
}

/// New message, then a person with no direct message yet: Bo (u3).
fn pick_bo(view: &Entity<RootView>, cx: &mut VisualTestContext) {
    emit(view, cx, SidebarEvent::NewMessage);
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    picker.update(cx, |p, cx| p.set_query("Bo", cx));
    let first = cx.update(|_, cx| picker.read(cx).delegate().matches()[0].target.clone());
    assert_eq!(first, SwitchTarget::Person(uid("u3")));
    picker.update(cx, |p, cx| p.confirm(cx));
}

fn composer_focused(view: &Entity<RootView>, cx: &mut VisualTestContext) -> bool {
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    cx.update(|window, cx| gpui::Focusable::focus_handle(composer.read(cx), cx).is_focused(window))
}

#[gpui::test]
async fn new_message_to_someone_new_waits_for_the_dm_then_focuses_it(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider();
    p.hold(domain::test_support::Op::OpenDirect);
    let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p.clone()).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    pick_bo(&view, cx);
    cx.run_until_parked();
    // Still waiting: nothing new is open yet.
    assert_ne!(
        session.read_with(cx, |s, _| s.selected().cloned()),
        Some(cid("dm-u3"))
    );
    p.release();
    cx.run_until_parked();
    assert_eq!(
        session.read_with(cx, |s, _| s.selected().cloned()),
        Some(cid("dm-u3"))
    );
    assert!(
        composer_focused(&view, cx),
        "the new DM's composer has the keyboard"
    );
    assert!(cx.update(|_, cx| crate::support::toast_keys(cx).is_empty()));
}

#[gpui::test]
async fn new_message_shows_why_a_dm_could_not_open(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = provider();
    p.fail_next(
        domain::test_support::Op::OpenDirect,
        domain::ProviderError::Network("down".into()),
    );
    let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p).await;
    pick_bo(&view, cx);
    cx.run_until_parked();
    let notice = cx.update(|_, cx| crate::support::toast_title(cx, "shell-dm-failed"));
    assert!(
        notice.is_some_and(|n| n.contains("Bo")),
        "a notice names the person"
    );
}

#[gpui::test]
async fn new_message_says_when_the_provider_cannot_start_a_dm(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), provider_with(false)).await;
    pick_bo(&view, cx);
    cx.run_until_parked();
    assert!(cx.update(|_, cx| crate::support::toast_title(cx, "shell-dm-failed").is_some()));
}

#[gpui::test]
async fn folding_unreads_is_not_possible(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let store = Arc::new(MemoryStore::default());
    let (view, cx) = start(cx, store.clone()).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.toggle_section(SidebarSection::Unreads, cx));
    cx.run_until_parked();
    assert!(store.sidebar_collapsed(&ws()).await.unwrap().is_empty());
}

#[gpui::test]
async fn the_drafts_view_shows_what_the_open_composer_held_on_opening(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, seeded_store().await).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open(cid("C1"), cx));
    cx.run_until_parked();
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    composer.update(cx, |c, cx| c.set_text("first".into(), cx));
    open_drafts(&view, cx);
    let drafts = view.read_with(cx, |v, cx| v.drafts_view(cx).cloned().unwrap());
    let general = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            drafts
                .read(cx)
                .rows(cx)
                .into_iter()
                .find(|r| r.key == key("C1", None))
                .map(|r| r.preview)
        })
    };
    assert_eq!(general(cx).as_deref(), Some("first"));
    // Deleting it empties the composer that showed it.
    session.update(cx, |s, cx| {
        DraftsSource::delete_draft(s, key("C1", None), cx)
    });
    cx.run_until_parked();
    assert_eq!(composer.read_with(cx, |c, cx| c.text(cx).to_string()), "");
    assert_eq!(general(cx), None);
}

#[gpui::test]
async fn a_draft_deleted_before_the_store_loads_stays_deleted(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let store = seeded_store().await;
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider()));
    let st: Arc<dyn Store> = store.clone();
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, st, window, cx));
    // Before anything settles: the store has not answered yet.
    let session = view.read_with(cx, |v, _| v.session().cloned());
    if let Some(session) = session {
        session.update(cx, |s, cx| s.forget_draft(key("C2", None), cx));
    }
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.forget_draft(key("C2", None), cx));
    cx.run_until_parked();
    assert!(session.read_with(cx, |s, _| s.draft(&key("C2", None)).is_none()));
    let keys: Vec<_> = store
        .drafts(&ws())
        .await
        .unwrap()
        .into_iter()
        .map(|(k, _, _)| k)
        .collect();
    assert_eq!(keys, [key("C2", Some("1.000000"))]);
}

#[gpui::test]
async fn deleting_a_draft_empties_the_popout_showing_it(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, seeded_store().await).await;
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    cx.update(|_, cx| parla::popout::open_conversation(ws(), cid("C2"), cx));
    cx.run_until_parked();
    let popout = cx.update(|_, cx| {
        parla::popout::composers_for(&ws(), &key("C2", None), cx)
            .into_iter()
            .next()
            .expect("popout composer")
    });
    assert_eq!(
        popout.read_with(cx, |c, cx| c.text(cx).to_string()),
        "hello"
    );
    session.update(cx, |s, cx| {
        DraftsSource::delete_draft(s, key("C2", None), cx)
    });
    cx.run_until_parked();
    assert_eq!(popout.read_with(cx, |c, cx| c.text(cx).to_string()), "");
}

/// Two saves of one draft, a body and then its deletion, must reach the store
/// in that order even when the runtime's workers pick the tasks up out of
/// order: a cleared draft must not come back after a restart.
#[gpui::test]
async fn a_cleared_draft_stays_cleared_when_saves_race(cx: &mut TestAppContext) {
    let _dir = init(cx);
    cx.executor().allow_parking();
    cx.update(|cx| {
        parla::runtime::init_runtime(cx);
    });
    let store = Arc::new(MemoryStore::default());
    let (view, cx) = start(cx, store.clone()).await;
    let session = session_of(&view, cx).await;
    for i in 0..300 {
        let k = key("C2", Some(&format!("{i}.000000")));
        let (a, b) = session.update(cx, |s, cx| {
            (
                s.save_draft(k.clone(), ComposedText::plain("typing"), cx),
                s.save_draft(k.clone(), ComposedText::plain(""), cx),
            )
        });
        a.await;
        b.await;
        assert!(
            store.drafts(&ws()).await.unwrap().is_empty(),
            "draft {i} came back after it was cleared"
        );
    }
}

/// Folding a section and unfolding it again lands in that order.
#[gpui::test]
async fn a_section_toggled_twice_ends_where_the_user_left_it(cx: &mut TestAppContext) {
    let _dir = init(cx);
    cx.executor().allow_parking();
    cx.update(|cx| {
        parla::runtime::init_runtime(cx);
    });
    let store = Arc::new(MemoryStore::default());
    let (view, cx) = start(cx, store.clone()).await;
    let session = session_of(&view, cx).await;
    for _ in 0..300 {
        session.update(cx, |s, cx| {
            s.toggle_section_now(SidebarSection::Channels, cx);
            s.toggle_section_now(SidebarSection::Channels, cx);
        });
        // Two writers on a 2-worker runtime; give them time to land.
        cx.executor()
            .timer(std::time::Duration::from_millis(5))
            .await;
        assert!(
            store.sidebar_collapsed(&ws()).await.unwrap().is_empty(),
            "the section stayed folded in the store"
        );
    }
}

/// The session of a view started with the real runtime, which opens it off
/// the test executor.
async fn session_of(
    view: &Entity<RootView>,
    cx: &mut VisualTestContext,
) -> Entity<parla::session::WorkspaceSession> {
    for _ in 0..200 {
        if let Some(s) = view.read_with(cx, |v, _| v.session().cloned()) {
            return s;
        }
        cx.executor()
            .timer(std::time::Duration::from_millis(10))
            .await;
        cx.run_until_parked();
    }
    panic!("the session did not open");
}

// A draft open in an external editor (Wait mode): what the editor saved is
// never lost by switching conversation, closing the thread or quitting.
mod editor {
    use super::*;
    use components::external_editor::{EditorHost, Waiter};
    use gpui::Focusable as _;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::Duration;

    /// The fake editor: it writes `saved` into the file at once and stays
    /// open until the test sends on `release`.
    struct Editor {
        file: Arc<Mutex<Option<PathBuf>>>,
        release: std::sync::mpsc::Sender<()>,
    }

    const SETTINGS: &str = r#"{"composer":{"external_editor":"zed --wait"}}"#;

    fn setup(cx: &mut TestAppContext, saved: &'static str) -> (tempfile::TempDir, Editor) {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::at(dir.path());
        std::fs::create_dir_all(&paths.root).unwrap();
        std::fs::write(&paths.settings, SETTINGS).unwrap();
        cx.update(|cx| {
            parla::init_without_watcher(cx, paths);
            i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        });
        cx.executor().allow_parking();
        let (host, editor) = editor_host(&dir.path().join("editor"), saved);
        cx.update(|cx| cx.set_global(host));
        (dir, editor)
    }

    /// The host of the fake editor over files under `dir`.
    fn editor_host(dir: &std::path::Path, saved: &'static str) -> (EditorHost, Editor) {
        let file = Arc::new(Mutex::new(None));
        let (tx, rx) = std::sync::mpsc::channel();
        let rx = Arc::new(Mutex::new(Some(rx)));
        let f = file.clone();
        let host = EditorHost {
            spawn: Arc::new(move |_argv: &[String], path: &std::path::Path| {
                std::fs::write(path, saved)?;
                *f.lock().unwrap() = Some(path.to_path_buf());
                let rx = rx.lock().unwrap().take();
                let w: Waiter = Box::new(move || {
                    if let Some(rx) = rx {
                        let _ = rx.recv();
                    }
                });
                Ok(w)
            }),
            open: None,
            var: Arc::new(|_| None),
            dir: dir.to_path_buf(),
        };
        (host, Editor { file, release: tx })
    }

    impl Editor {
        /// The user saves `text` in the editor (it stays open).
        fn save(&self, text: &str) {
            let p = self.file.lock().unwrap().clone().expect("editor started");
            std::fs::write(p, text).unwrap();
        }
        fn exit(&self) {
            let _ = self.release.send(());
        }
        fn file_exists(&self) -> bool {
            self.file
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|p| p.exists())
        }
    }

    fn settle(cx: &mut VisualTestContext, until: impl Fn(&mut VisualTestContext) -> bool) {
        for _ in 0..300 {
            cx.run_until_parked();
            if until(cx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("did not settle");
    }

    async fn open_c1_in_editor(
        view: &Entity<RootView>,
        cx: &mut VisualTestContext,
    ) -> Entity<parla::session::WorkspaceSession> {
        let session = session_of(view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C1"), cx));
        cx.run_until_parked();
        let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
        composer.update(cx, |c, cx| {
            c.set_text("before".into(), cx);
            c.open_in_editor(cx)
        });
        cx.run_until_parked();
        assert!(composer.read_with(cx, |c, _| c.external_editing()));
        session
    }

    fn draft_text(
        session: &Entity<parla::session::WorkspaceSession>,
        cx: &mut VisualTestContext,
        k: DraftKey,
    ) -> Option<String> {
        session.read_with(cx, |s, _| s.draft(&k).map(|d| d.text.to_string()))
    }

    #[gpui::test]
    async fn switching_conversation_keeps_what_the_editor_saved(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "edited in the editor");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = open_c1_in_editor(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        assert_eq!(
            draft_text(&session, cx, key("C1", None)).as_deref(),
            Some("edited in the editor")
        );
        assert!(
            editor.file_exists(),
            "the file lives while the editor is open"
        );
        editor.exit();
    }

    #[gpui::test]
    async fn closing_the_thread_keeps_what_the_editor_saved(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "thread edit");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        let root = domain::MessageId {
            conversation: cid("C2"),
            ts: ts("1.000000"),
        };
        view.update_in(cx, |v, window, cx| v.open_thread_panel(root, window, cx));
        cx.run_until_parked();
        let panel = view.read_with(cx, |v, cx| v.thread_panel(cx).cloned().unwrap());
        let composer = panel.read_with(cx, |p, _| p.composer().clone());
        composer.update(cx, |c, cx| {
            c.set_text("before".into(), cx);
            c.open_in_editor(cx)
        });
        cx.run_until_parked();
        assert!(composer.read_with(cx, |c, _| c.external_editing()));
        let focus = composer.read_with(cx, |c, cx| c.focus_handle(cx));
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.dispatch_action(components::ClosePanel);
        cx.run_until_parked();
        assert_eq!(
            draft_text(&session, cx, key("C2", Some("1.000000"))).as_deref(),
            Some("thread edit")
        );
        editor.exit();
    }

    #[gpui::test]
    async fn the_editor_exiting_after_the_thread_closed_updates_the_thread_draft(
        cx: &mut TestAppContext,
    ) {
        let (_dir, editor) = setup(cx, "first save");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        let root = domain::MessageId {
            conversation: cid("C2"),
            ts: ts("1.000000"),
        };
        view.update_in(cx, |v, window, cx| v.open_thread_panel(root, window, cx));
        cx.run_until_parked();
        let panel = view.read_with(cx, |v, cx| v.thread_panel(cx).cloned().unwrap());
        let composer = panel.read_with(cx, |p, _| p.composer().clone());
        composer.update(cx, |c, cx| {
            c.set_text("before".into(), cx);
            c.open_in_editor(cx)
        });
        cx.run_until_parked();
        let focus = composer.read_with(cx, |c, cx| c.focus_handle(cx));
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.dispatch_action(components::ClosePanel);
        cx.run_until_parked();
        // The panel and its composer are gone, as in the app.
        drop((composer, panel));
        cx.run_until_parked();
        editor.save("thread final");
        editor.exit();
        let k = key("C2", Some("1.000000"));
        settle(cx, |cx| {
            draft_text(&session, cx, k.clone()).as_deref() == Some("thread final")
        });
        assert!(!editor.file_exists());
    }

    #[gpui::test]
    async fn quitting_keeps_what_the_editor_saved(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "saved before quit");
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store.clone()).await;
        let _session = open_c1_in_editor(&view, cx).await;
        let task = view.update(cx, |v, cx| v.save_drafts(cx));
        task.await;
        let drafts = store.drafts(&ws()).await.unwrap();
        let body = drafts
            .iter()
            .find(|(k, _, _)| *k == key("C1", None))
            .map(|(_, b, _)| b.text.to_string());
        assert_eq!(body.as_deref(), Some("saved before quit"));
        editor.exit();
    }

    #[gpui::test]
    async fn the_editor_exiting_after_a_switch_updates_only_its_own_draft(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "first save");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = open_c1_in_editor(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        editor.save("final text");
        editor.exit();
        settle(cx, |cx| {
            draft_text(&session, cx, key("C1", None)).as_deref() == Some("final text")
        });
        let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
        assert_eq!(composer.read_with(cx, |c, cx| c.text(cx).to_string()), "");
        assert!(!composer.read_with(cx, |c, _| c.external_editing()));
        assert_eq!(draft_text(&session, cx, key("C2", None)), None);
        assert!(!editor.file_exists(), "the file goes when the editor has");
    }

    #[gpui::test]
    async fn the_editor_exiting_while_back_in_the_conversation_fills_its_composer(
        cx: &mut TestAppContext,
    ) {
        let (_dir, editor) = setup(cx, "first save");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = open_c1_in_editor(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| s.open(cid("C1"), cx));
        cx.run_until_parked();
        editor.save("final text");
        editor.exit();
        let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
        settle(cx, |cx| {
            composer.read_with(cx, |c, cx| c.text(cx).to_string()) == "final text"
        });
    }

    /// The rule: text typed in the conversation after switching away and back
    /// is newer than the editor's result and is kept.
    #[gpui::test]
    async fn newer_typed_text_is_not_overwritten_by_the_editor(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "first save");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = open_c1_in_editor(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| s.open(cid("C1"), cx));
        cx.run_until_parked();
        let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
        composer.update(cx, |c, cx| c.set_text("typed after".into(), cx));
        editor.save("final text");
        editor.exit();
        std::thread::sleep(Duration::from_millis(300));
        cx.run_until_parked();
        assert_eq!(
            composer.read_with(cx, |c, cx| c.text(cx).to_string()),
            "typed after"
        );
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        assert_eq!(
            draft_text(&session, cx, key("C1", None)).as_deref(),
            Some("typed after")
        );
    }

    /// The stored body of draft `k`, once there is one.
    async fn stored(store: &MemoryStore, k: &DraftKey) -> Option<String> {
        store
            .drafts(&ws())
            .await
            .unwrap()
            .iter()
            .find(|(key, _, _)| key == k)
            .map(|(_, b, _)| b.text.to_string())
    }

    /// A draft deleted from the Drafts view while it is out in an editor stays
    /// deleted when the composer is left.
    #[gpui::test]
    async fn a_draft_deleted_while_editing_stays_deleted(cx: &mut TestAppContext) {
        // The file keeps what was written to it: the editor changed nothing.
        let (_dir, editor) = setup(cx, "before");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = open_c1_in_editor(&view, cx).await;
        session.update(cx, |s, cx| {
            DraftsSource::delete_draft(s, key("C1", None), cx)
        });
        cx.run_until_parked();
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        assert_eq!(draft_text(&session, cx, key("C1", None)), None);
        editor.exit();
        settle(cx, |_| !editor.file_exists());
        assert_eq!(draft_text(&session, cx, key("C1", None)), None);
    }

    /// A draft restored into the composer is kept when the editor changed
    /// nothing.
    #[gpui::test]
    async fn a_restored_draft_is_kept_when_the_editor_changed_nothing(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "hello");
        let (view, cx) = start(cx, seeded_store().await).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
        assert_eq!(
            composer.read_with(cx, |c, cx| c.text(cx).to_string()),
            "hello"
        );
        composer.update(cx, |c, cx| c.open_in_editor(cx));
        cx.run_until_parked();
        session.update(cx, |s, cx| s.open(cid("C1"), cx));
        cx.run_until_parked();
        assert_eq!(
            draft_text(&session, cx, key("C2", None)).as_deref(),
            Some("hello")
        );
        editor.exit();
    }

    /// The host keeps one entry per left-open editor only until it ends, with
    /// a result or without one.
    #[gpui::test]
    async fn an_editor_that_changed_nothing_is_forgotten_when_it_exits(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "before");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = open_c1_in_editor(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        assert_eq!(session.read_with(cx, |s, _| s.parked_editors()), 1);
        editor.exit();
        settle(cx, |cx| {
            session.read_with(cx, |s, _| s.parked_editors()) == 0
        });
    }

    /// ... and with a result.
    #[gpui::test]
    async fn an_editor_with_a_result_is_forgotten_when_it_exits(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "before");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = open_c1_in_editor(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        editor.save("changed");
        editor.exit();
        settle(cx, |cx| {
            session.read_with(cx, |s, _| s.parked_editors()) == 0
        });
    }

    async fn open_thread(
        view: &Entity<RootView>,
        cx: &mut VisualTestContext,
    ) -> Entity<components::Composer<parla::session::WorkspaceSession>> {
        let root = domain::MessageId {
            conversation: cid("C2"),
            ts: ts("1.000000"),
        };
        view.update_in(cx, |v, window, cx| v.open_thread_panel(root, window, cx));
        cx.run_until_parked();
        let panel = view.read_with(cx, |v, cx| v.thread_panel(cx).cloned().unwrap());
        panel.read_with(cx, |p, _| p.composer().clone())
    }

    /// Edits in a thread, closes the panel (the editor stays open) and drops
    /// the panel the way the app does.
    async fn leave_thread_in_editor(view: &Entity<RootView>, cx: &mut VisualTestContext) {
        let composer = open_thread(view, cx).await;
        composer.update(cx, |c, cx| {
            c.set_text("before".into(), cx);
            c.open_in_editor(cx)
        });
        cx.run_until_parked();
        let focus = composer.read_with(cx, |c, cx| c.focus_handle(cx));
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.dispatch_action(components::ClosePanel);
        cx.run_until_parked();
        drop(composer);
        cx.run_until_parked();
    }

    /// The thread was reopened before its editor exited: the reopened
    /// composer gets the editor's text.
    #[gpui::test]
    async fn the_editor_exiting_after_the_thread_reopened_fills_the_new_composer(
        cx: &mut TestAppContext,
    ) {
        let (_dir, editor) = setup(cx, "first save");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        leave_thread_in_editor(&view, cx).await;
        let reopened = open_thread(&view, cx).await;
        assert_eq!(
            reopened.read_with(cx, |c, cx| c.text(cx).to_string()),
            "first save"
        );
        editor.save("thread final");
        editor.exit();
        settle(cx, |cx| {
            reopened.read_with(cx, |c, cx| c.text(cx).to_string()) == "thread final"
        });
    }

    /// Newer text in the reopened composer wins, and the store is left alone.
    #[gpui::test]
    async fn a_reopened_thread_with_newer_text_keeps_it_and_the_store_is_untouched(
        cx: &mut TestAppContext,
    ) {
        let (_dir, editor) = setup(cx, "first save");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        leave_thread_in_editor(&view, cx).await;
        let reopened = open_thread(&view, cx).await;
        reopened.update(cx, |c, cx| c.set_text("typed newer".into(), cx));
        editor.save("thread final");
        editor.exit();
        settle(cx, |_| !editor.file_exists());
        assert_eq!(
            reopened.read_with(cx, |c, cx| c.text(cx).to_string()),
            "typed newer"
        );
        assert_eq!(
            draft_text(&session, cx, key("C2", Some("1.000000"))).as_deref(),
            Some("first save"),
            "the store still holds what was stored when the thread was left"
        );
    }

    /// Quit with a pop-out's editor open: the file text is stored, and the
    /// pop-out's release after the quit does not write the old text over it.
    #[gpui::test]
    async fn quitting_with_a_popout_in_the_editor_keeps_the_editors_text(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "popout edit");
        let app = cx.clone();
        let store = Arc::new(MemoryStore::default());
        let (_view, cx) = start(cx, store.clone()).await;
        cx.update(|_, cx| parla::popout::open_conversation(ws(), cid("C2"), cx));
        cx.run_until_parked();
        let popout = cx.update(|_, cx| {
            parla::popout::composers_for(&ws(), &key("C2", None), cx)
                .into_iter()
                .next()
                .expect("popout composer")
        });
        popout.update(cx, |c, cx| {
            c.set_text("before".into(), cx);
            c.open_in_editor(cx)
        });
        cx.run_until_parked();
        assert!(popout.read_with(cx, |c, _| c.external_editing()));
        app.quit();
        // The windows closed with the quit; their releases have run.
        for _ in 0..50 {
            app.executor().run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            stored(&store, &key("C2", None)).await.as_deref(),
            Some("popout edit")
        );
        editor.exit();
    }

    /// Quit with an editor still open for a draft that was left.
    #[gpui::test]
    async fn quitting_stores_what_a_detached_editor_saved(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "first save");
        let app = cx.clone();
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store.clone()).await;
        let session = open_c1_in_editor(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        editor.save("saved before quit");
        app.quit();
        for _ in 0..50 {
            app.executor().run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            stored(&store, &key("C1", None)).await.as_deref(),
            Some("saved before quit")
        );
        editor.exit();
    }

    /// Quit with an editor open for a draft that was left, and a pop-out of
    /// that draft opened since (its quit handler is registered after the
    /// editor's): the editor's text is stored last, so it wins over the
    /// pop-out's older text.
    #[gpui::test]
    async fn quitting_stores_the_detached_editor_text_after_a_popout_of_the_draft(
        cx: &mut TestAppContext,
    ) {
        let (_dir, editor) = setup(cx, "first save");
        let app = cx.clone();
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store.clone()).await;
        let session = open_c1_in_editor(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        cx.update(|_, cx| parla::popout::open_conversation(ws(), cid("C1"), cx));
        cx.run_until_parked();
        let popout = cx.update(|_, cx| {
            parla::popout::composers_for(&ws(), &key("C1", None), cx)
                .into_iter()
                .next()
                .expect("popout composer")
        });
        assert_eq!(
            popout.read_with(cx, |c, cx| c.text(cx).to_string()),
            "first save"
        );
        editor.save("saved before quit");
        app.quit();
        for _ in 0..50 {
            app.executor().run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            stored(&store, &key("C1", None)).await.as_deref(),
            Some("saved before quit")
        );
        editor.exit();
    }

    /// Closing the thread panel by opening a centre view (Drafts here) keeps
    /// the editor's later saves for the thread's draft.
    #[gpui::test]
    async fn another_right_panel_replacing_the_thread_keeps_the_open_editor(
        cx: &mut TestAppContext,
    ) {
        let (_dir, editor) = setup(cx, "first save");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        let composer = open_thread(&view, cx).await;
        composer.update(cx, |c, cx| {
            c.set_text("before".into(), cx);
            c.open_in_editor(cx)
        });
        cx.run_until_parked();
        view.update_in(cx, |v, window, cx| v.open_drafts(window, cx));
        cx.run_until_parked();
        drop(composer);
        cx.run_until_parked();
        assert!(editor.file_exists(), "the editor's file outlives the panel");
        editor.save("saved after the panel went");
        editor.exit();
        settle(cx, |_| !editor.file_exists());
        assert_eq!(
            draft_text(&session, cx, key("C2", Some("1.000000"))).as_deref(),
            Some("saved after the panel went")
        );
    }

    /// Closing a pop-out with its editor open keeps the editor's later saves
    /// for the draft.
    #[gpui::test]
    async fn closing_a_popout_keeps_the_open_editor(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "first save");
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store).await;
        let session = session_of(&view, cx).await;
        cx.update(|_, cx| parla::popout::open_conversation(ws(), cid("C2"), cx));
        cx.run_until_parked();
        let popout = cx.update(|_, cx| {
            parla::popout::composers_for(&ws(), &key("C2", None), cx)
                .into_iter()
                .next()
                .expect("popout composer")
        });
        popout.update(cx, |c, cx| {
            c.set_text("before".into(), cx);
            c.open_in_editor(cx)
        });
        cx.run_until_parked();
        assert!(popout.read_with(cx, |c, _| c.external_editing()));
        cx.update(|_, cx| parla::popout::close_workspace(&ws(), cx));
        cx.run_until_parked();
        drop(popout);
        cx.run_until_parked();
        assert!(
            editor.file_exists(),
            "the editor's file outlives the window"
        );
        editor.save("saved after the window closed");
        editor.exit();
        settle(cx, |_| !editor.file_exists());
        assert_eq!(
            draft_text(&session, cx, key("C2", None)).as_deref(),
            Some("saved after the window closed")
        );
    }

    /// Switching workspace drops the chat: the editor's file must survive it,
    /// and the draft keeps what the editor saved.
    #[gpui::test]
    async fn switching_workspace_keeps_the_open_editor(cx: &mut TestAppContext) {
        use crate::support::{env, settle as settle_app, workspaces};
        let e = env(cx, SETTINGS);
        let w = workspaces(cx, &e);
        cx.executor().allow_parking();
        let (host, editor) = editor_host(&e.dir.path().join("editor"), "edited");
        let (data, cache) = (e.data.clone(), e.cache.clone());
        cx.update(|cx| {
            cx.set_global(parla::removal::AppDirs { data, cache });
            cx.set_global(parla::workspaces::WorkspacesHandle(w.clone()));
            cx.set_global(host);
            i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        });
        let registry = e.registry.clone();
        let h = cx.add_window(move |window, cx| {
            let w = cx.global::<parla::workspaces::WorkspacesHandle>().0.clone();
            RootView::with_workspaces_on(&registry, w, Some(crate::support::key("w1")), window, cx)
        });
        settle_app(cx);
        let session = h
            .update(cx, |v, _, _| v.session().cloned())
            .unwrap()
            .expect("a session is shown");
        session.update(cx, |s, cx| s.open(cid("D1"), cx));
        settle_app(cx);
        let composer = h
            .update(cx, |v, _, cx| v.composer(cx).cloned())
            .unwrap()
            .expect("a composer");
        composer.update(cx, |c, cx| {
            c.set_text("before".into(), cx);
            c.open_in_editor(cx)
        });
        settle_app(cx);
        assert!(composer.read_with(cx, |c, _| c.external_editing()));
        w.update(cx, |w, cx| {
            w.activate_in(Some(h.window_id()), &crate::support::key("w2"), cx)
        });
        settle_app(cx);
        assert!(editor.file_exists(), "the workspace switch kept the file");
        assert_eq!(
            session.read_with(cx, |s, _| s
                .draft(&key("D1", None))
                .map(|d| d.text.to_string())),
            Some("edited".to_string())
        );
        // What the editor saves after the switch still reaches the draft.
        drop(composer);
        editor.save("saved after the switch");
        editor.exit();
        for _ in 0..300 {
            settle_app(cx);
            if !editor.file_exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            session.read_with(cx, |s, _| s
                .draft(&key("D1", None))
                .map(|d| d.text.to_string())),
            Some("saved after the switch".to_string())
        );
    }

    /// The editor exits for a draft whose workspace the main window no longer
    /// shows: the pop-out of that draft takes the result (it showed the
    /// baseline), so closing it does not write the baseline over the store.
    #[gpui::test]
    async fn a_popout_takes_the_editors_result_while_the_main_window_shows_another_workspace(
        cx: &mut TestAppContext,
    ) {
        use crate::support::{env, settle as settle_app, workspaces};
        let e = env(cx, SETTINGS);
        let w = workspaces(cx, &e);
        cx.executor().allow_parking();
        let (host, editor) = editor_host(&e.dir.path().join("editor"), "edited");
        let (data, cache) = (e.data.clone(), e.cache.clone());
        cx.update(|cx| {
            cx.set_global(parla::removal::AppDirs { data, cache });
            cx.set_global(parla::workspaces::WorkspacesHandle(w.clone()));
            cx.set_global(host);
            i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        });
        let registry = e.registry.clone();
        let h = cx.add_window(move |window, cx| {
            let w = cx.global::<parla::workspaces::WorkspacesHandle>().0.clone();
            RootView::with_workspaces_on(&registry, w, Some(crate::support::key("w1")), window, cx)
        });
        settle_app(cx);
        let session = h
            .update(cx, |v, _, _| v.session().cloned())
            .unwrap()
            .expect("a session is shown");
        session.update(cx, |s, cx| s.open(cid("D1"), cx));
        settle_app(cx);
        let composer = h
            .update(cx, |v, _, cx| v.composer(cx).cloned())
            .unwrap()
            .expect("a composer");
        composer.update(cx, |c, cx| {
            c.set_text("before".into(), cx);
            c.open_in_editor(cx)
        });
        settle_app(cx);
        w.update(cx, |w, cx| {
            w.activate_in(Some(h.window_id()), &crate::support::key("w2"), cx)
        });
        settle_app(cx);
        drop(composer);
        let w1 = crate::support::key("w1");
        cx.update(|cx| parla::popout::open_conversation(w1.clone(), cid("D1"), cx));
        settle_app(cx);
        let popout = cx.update(|cx| {
            parla::popout::composers_for(&w1, &key("D1", None), cx)
                .into_iter()
                .next()
                .expect("popout composer")
        });
        assert_eq!(
            popout.read_with(cx, |c, cx| c.text(cx).to_string()),
            "edited",
            "the pop-out shows the stored baseline"
        );
        editor.save("saved after the switch");
        editor.exit();
        for _ in 0..300 {
            settle_app(cx);
            if popout.read_with(cx, |c, cx| c.text(cx).to_string()) == "saved after the switch" {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            popout.read_with(cx, |c, cx| c.text(cx).to_string()),
            "saved after the switch"
        );
    }

    /// The other order: the pop-out of the draft is already open when the main
    /// window leaves for another workspace. It shows the baseline, takes the
    /// result, and closing it does not write the baseline over the store.
    #[gpui::test]
    async fn a_popout_opened_before_the_workspace_switch_takes_the_editors_result(
        cx: &mut TestAppContext,
    ) {
        use crate::support::{env, settle as settle_app, workspaces};
        let e = env(cx, SETTINGS);
        let w = workspaces(cx, &e);
        cx.executor().allow_parking();
        let (host, editor) = editor_host(&e.dir.path().join("editor"), "edited");
        let (data, cache) = (e.data.clone(), e.cache.clone());
        cx.update(|cx| {
            cx.set_global(parla::removal::AppDirs { data, cache });
            cx.set_global(parla::workspaces::WorkspacesHandle(w.clone()));
            cx.set_global(host);
            i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        });
        let registry = e.registry.clone();
        let h = cx.add_window(move |window, cx| {
            let w = cx.global::<parla::workspaces::WorkspacesHandle>().0.clone();
            RootView::with_workspaces_on(&registry, w, Some(crate::support::key("w1")), window, cx)
        });
        settle_app(cx);
        let session = h
            .update(cx, |v, _, _| v.session().cloned())
            .unwrap()
            .expect("a session is shown");
        session.update(cx, |s, cx| {
            s.set_draft(key("D1", None), ComposedText::plain("edited"), cx);
            s.open(cid("D1"), cx)
        });
        settle_app(cx);
        let w1 = crate::support::key("w1");
        cx.update(|cx| parla::popout::open_conversation(w1.clone(), cid("D1"), cx));
        settle_app(cx);
        let popout = cx.update(|cx| {
            parla::popout::composers_for(&w1, &key("D1", None), cx)
                .into_iter()
                .next()
                .expect("popout composer")
        });
        assert_eq!(
            popout.read_with(cx, |c, cx| c.text(cx).to_string()),
            "edited"
        );
        let composer = h
            .update(cx, |v, _, cx| v.composer(cx).cloned())
            .unwrap()
            .expect("a composer");
        assert_eq!(
            composer.read_with(cx, |c, cx| c.text(cx).to_string()),
            "edited"
        );
        composer.update(cx, |c, cx| c.open_in_editor(cx));
        settle_app(cx);
        assert!(composer.read_with(cx, |c, _| c.external_editing()));
        w.update(cx, |w, cx| {
            w.activate_in(Some(h.window_id()), &crate::support::key("w2"), cx)
        });
        settle_app(cx);
        drop(composer);
        editor.save("saved after the switch");
        editor.exit();
        for _ in 0..300 {
            settle_app(cx);
            if popout.read_with(cx, |c, cx| c.text(cx).to_string()) == "saved after the switch" {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            popout.read_with(cx, |c, cx| c.text(cx).to_string()),
            "saved after the switch"
        );
        cx.update(|cx| parla::popout::close_workspace(&w1, cx));
        drop(popout);
        settle_app(cx);
        assert_eq!(
            session.read_with(cx, |s, _| s
                .draft(&key("D1", None))
                .map(|d| d.text.to_string())),
            Some("saved after the switch".to_string())
        );
    }

    /// One parked editor per draft: the newest wins whichever exits first.
    #[gpui::test]
    async fn only_the_newest_parked_editor_of_a_draft_is_delivered(cx: &mut TestAppContext) {
        use components::ComposerSource as _;
        let _dir = init(cx);
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = session_of(&view, cx).await;
        let (old, new) = session.update(cx, |s, cx| {
            (
                s.park_editor(&cid("C1"), None, cx),
                s.park_editor(&cid("C1"), None, cx),
            )
        });
        let base = ComposedText::plain("");
        session.update(cx, |s, cx| {
            s.late_editor_draft(
                cid("C1"),
                None,
                old,
                base.clone(),
                ComposedText::plain("old"),
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(draft_text(&session, cx, key("C1", None)), None);
        session.update(cx, |s, cx| {
            s.late_editor_draft(
                cid("C1"),
                None,
                new,
                base.clone(),
                ComposedText::plain("new"),
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(
            draft_text(&session, cx, key("C1", None)).as_deref(),
            Some("new")
        );
    }

    /// At quit an editor result that is not stored (the draft moved on) must
    /// not be substituted into a later save of the baseline.
    #[gpui::test]
    async fn a_quit_result_that_is_not_stored_is_not_substituted_later(cx: &mut TestAppContext) {
        use components::ComposerSource as _;
        let _dir = init(cx);
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), ComposedText::plain("typed"), cx)
        });
        let park = session.update(cx, |s, cx| s.park_editor(&cid("C1"), None, cx));
        session.update(cx, |s, cx| {
            s.late_editor_store(
                cid("C1"),
                None,
                park,
                ComposedText::plain("base"),
                ComposedText::plain("late"),
                cx,
            )
            .detach();
            s.save_draft(key("C1", None), ComposedText::plain("base"), cx)
                .detach();
        });
        cx.run_until_parked();
        assert_eq!(
            draft_text(&session, cx, key("C1", None)).as_deref(),
            Some("base")
        );
    }

    /// Deleting the draft while its editor is open ends the session, so
    /// leaving the conversation does not store the editor's text again.
    #[gpui::test]
    async fn a_draft_deleted_while_the_editor_changed_it_stays_deleted(cx: &mut TestAppContext) {
        let (_dir, editor) = setup(cx, "edited in the editor");
        let (view, cx) = start(cx, Arc::new(MemoryStore::default())).await;
        let session = open_c1_in_editor(&view, cx).await;
        let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
        session.update(cx, |s, cx| {
            DraftsSource::delete_draft(s, key("C1", None), cx)
        });
        cx.run_until_parked();
        assert!(!composer.read_with(cx, |c, _| c.external_editing()));
        session.update(cx, |s, cx| s.open(cid("C2"), cx));
        cx.run_until_parked();
        assert_eq!(draft_text(&session, cx, key("C1", None)), None);
        editor.exit();
    }
}

// Drafts follow the user across devices with a provider that keeps them.
mod sync {
    use super::*;
    use domain::test_support::{Call, Op};
    use domain::{ProviderError, ProviderEvent, RemoteDraft};

    fn syncing() -> Arc<FakeProvider> {
        let p = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(
            domain::Capabilities {
                threads: true,
                drafts_sync: true,
                ..Default::default()
            },
        ));
        p.add_conversation(conv("C1", "general"));
        p.add_conversation(conv("C2", "random"));
        p.add_member(member("u1", "Me"));
        p.add_messages(&cid("C2"), vec![msg("C2", "1.000000", "root")]);
        p
    }

    fn remote(k: DraftKey, text: &str, updated: i64) -> RemoteDraft {
        RemoteDraft {
            key: k,
            text: Arc::from(text),
            updated,
        }
    }

    fn connect(p: &FakeProvider, cx: &mut VisualTestContext) {
        p.push_event(ProviderEvent::Connected { reconnect: false });
        cx.run_until_parked();
    }

    fn puts(p: &FakeProvider) -> Vec<(DraftKey, Option<String>)> {
        p.calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::PutDraft { key, text, .. } => Some((key, text)),
                _ => None,
            })
            .collect()
    }

    fn draft(
        session: &Entity<parla::session::WorkspaceSession>,
        cx: &mut VisualTestContext,
        k: &DraftKey,
    ) -> Option<String> {
        session.read_with(cx, |s, _| s.draft(k).map(|d| d.text.to_string()))
    }

    async fn stored(store: &MemoryStore, k: DraftKey) -> Option<String> {
        store
            .drafts(&ws())
            .await
            .unwrap()
            .into_iter()
            .find(|(key, _, _)| *key == k)
            .map(|(_, b, _)| b.text.to_string())
    }

    async fn seeded(items: &[(DraftKey, &str, i64)]) -> Arc<MemoryStore> {
        let store = Arc::new(MemoryStore::default());
        for (k, t, at) in items {
            store
                .draft_put(&ws(), k.clone(), Some(ComposedText::plain(t)), *at)
                .await
                .unwrap();
        }
        store
    }

    #[gpui::test]
    async fn connect_merges_remote_drafts(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        p.set_remote_drafts(vec![
            remote(key("C1", None), "new remote", 500),
            remote(key("C2", None), "old remote", 50),
            remote(key("C2", Some("1.000000")), "thread remote", 10),
        ]);
        let store = seeded(&[
            (key("C2", None), "local wins", 100),
            (key("C1", None), "older local", 100),
        ])
        .await;
        let (view, cx) = start_with(cx, store.clone(), p.clone()).await;
        connect(&p, cx);
        let session = session_of(&view, cx).await;
        assert_eq!(
            draft(&session, cx, &key("C1", None)).as_deref(),
            Some("new remote")
        );
        assert_eq!(
            draft(&session, cx, &key("C2", None)).as_deref(),
            Some("local wins")
        );
        assert_eq!(
            draft(&session, cx, &key("C2", Some("1.000000"))).as_deref(),
            Some("thread remote")
        );
        assert_eq!(
            stored(&store, key("C1", None)).await.as_deref(),
            Some("new remote")
        );
        // What was taken is never pushed back; the newer local draft is sent.
        assert_eq!(
            puts(&p),
            vec![(key("C2", None), Some("local wins".to_string()))]
        );
    }

    #[gpui::test]
    async fn a_local_only_draft_is_kept(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        let store = seeded(&[(key("C1", None), "only here", 100)]).await;
        let (view, cx) = start_with(cx, store.clone(), p.clone()).await;
        assert_eq!(store.drafts_synced_at(&ws()).await.unwrap(), None);
        connect(&p, cx);
        let session = session_of(&view, cx).await;
        assert_eq!(
            draft(&session, cx, &key("C1", None)).as_deref(),
            Some("only here")
        );
        // The first sync has no time to compare with: it is uploaded.
        assert_eq!(
            puts(&p),
            vec![(key("C1", None), Some("only here".to_string()))]
        );
        assert!(store.drafts_synced_at(&ws()).await.unwrap().is_some());
    }

    #[gpui::test]
    async fn a_draft_the_provider_dropped_since_the_last_sync_goes_locally(
        cx: &mut TestAppContext,
    ) {
        let _dir = init(cx);
        let p = syncing();
        let store = seeded(&[
            (key("C1", None), "sent from the phone", 100),
            (key("C2", None), "typed after the sync", 300),
        ])
        .await;
        store.drafts_synced_at_put(&ws(), 200).await.unwrap();
        let (view, cx) = start_with(cx, store.clone(), p.clone()).await;
        connect(&p, cx);
        let session = session_of(&view, cx).await;
        assert_eq!(draft(&session, cx, &key("C1", None)), None);
        assert_eq!(stored(&store, key("C1", None)).await, None);
        assert_eq!(
            draft(&session, cx, &key("C2", None)).as_deref(),
            Some("typed after the sync")
        );
        assert_eq!(
            puts(&p),
            vec![(key("C2", None), Some("typed after the sync".to_string()))]
        );
    }

    #[gpui::test]
    async fn a_deleted_draft_is_not_brought_back_by_the_merge(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        p.set_remote_drafts(vec![remote(key("C1", None), "remote", 500)]);
        let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p.clone()).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), ComposedText::plain(""), cx)
        });
        cx.run_until_parked();
        connect(&p, cx);
        assert_eq!(draft(&session, cx, &key("C1", None)), None);
    }

    #[gpui::test]
    async fn saving_and_clearing_a_draft_pushes_it(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p.clone()).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), ComposedText::plain("hi"), cx)
        });
        cx.run_until_parked();
        // The same body again is not a change.
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), ComposedText::plain("hi"), cx)
        });
        cx.run_until_parked();
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), ComposedText::plain(" "), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            puts(&p),
            vec![
                (key("C1", None), Some("hi".to_string())),
                (key("C1", None), None)
            ]
        );
    }

    #[gpui::test]
    async fn a_send_that_is_not_the_composers_keeps_the_draft(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p.clone()).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| {
            s.set_draft(key("C2", Some("1.000000")), ComposedText::plain("r"), cx);
            s.set_draft(key("C1", None), ComposedText::plain("m"), cx);
        });
        cx.run_until_parked();
        let before = puts(&p);
        // A notification reply, a due local schedule or a `/msg` goes through
        // `send` and `reply`: the draft being typed elsewhere stays.
        session.update(cx, |s, cx| {
            s.send(cid("C1"), "other text".into(), cx);
            s.reply(
                domain::MessageId {
                    conversation: cid("C2"),
                    ts: ts("1.000000"),
                },
                "other".into(),
                false,
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(puts(&p), before);
        assert_eq!(draft(&session, cx, &key("C1", None)).as_deref(), Some("m"));
        assert_eq!(
            draft(&session, cx, &key("C2", Some("1.000000"))).as_deref(),
            Some("r")
        );
    }

    #[gpui::test]
    async fn clearing_the_draft_at_submit_deletes_the_remote_one(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p.clone()).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), ComposedText::plain("m"), cx)
        });
        cx.run_until_parked();
        // What the composer's submit does: clear the draft, then send.
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), "", cx);
            s.send(cid("C1"), "m".into(), cx);
        });
        cx.run_until_parked();
        assert!(puts(&p).contains(&(key("C1", None), None)));
    }

    #[gpui::test]
    async fn two_saves_during_a_push_send_only_the_latest_after_it(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p.clone()).await;
        let session = session_of(&view, cx).await;
        p.hold(Op::PutDraft);
        for body in ["a", "ab", "abc"] {
            session.update(cx, |s, cx| {
                s.set_draft(key("C1", None), ComposedText::plain(body), cx)
            });
            cx.run_until_parked();
        }
        // One push in flight; the others wait for it.
        assert_eq!(puts(&p), vec![(key("C1", None), Some("a".to_string()))]);
        p.release();
        cx.run_until_parked();
        assert_eq!(
            puts(&p),
            vec![
                (key("C1", None), Some("a".to_string())),
                (key("C1", None), Some("abc".to_string()))
            ]
        );
    }

    #[gpui::test]
    async fn an_echo_of_a_push_in_flight_does_not_replace_the_draft(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p.clone()).await;
        let session = session_of(&view, cx).await;
        p.hold(Op::PutDraft);
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), ComposedText::plain("rich *text*"), cx)
        });
        cx.run_until_parked();
        // The provider's own frame, in a lossier form, newer than the edit.
        p.push_event(ProviderEvent::DraftChanged {
            key: key("C1", None),
            text: Some(Arc::from("rich text")),
            updated: 9_999_999_999,
        });
        cx.run_until_parked();
        assert_eq!(
            draft(&session, cx, &key("C1", None)).as_deref(),
            Some("rich *text*")
        );
        p.release();
    }

    #[gpui::test]
    async fn a_failed_push_is_retried_at_the_next_connect(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p.clone()).await;
        let session = session_of(&view, cx).await;
        p.fail_next(Op::PutDraft, ProviderError::Network("offline".into()));
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), ComposedText::plain("hi"), cx)
        });
        cx.run_until_parked();
        assert!(puts(&p).is_empty());
        connect(&p, cx);
        assert_eq!(puts(&p), vec![(key("C1", None), Some("hi".to_string()))]);
        // The provider's drafts are read before anything is pushed, so an id
        // it knows is not unknown to the push.
        let calls = p.calls();
        let at = |f: fn(&Call) -> bool| calls.iter().position(f).unwrap();
        assert!(at(|c| matches!(c, Call::ListDrafts)) < at(|c| matches!(c, Call::PutDraft { .. })));
        // Delivered: the next connect sends nothing.
        connect(&p, cx);
        assert_eq!(puts(&p).len(), 1);
    }

    #[gpui::test]
    async fn events_update_and_delete_drafts(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        let store = seeded(&[(key("C2", None), "mine", 100)]).await;
        let (view, cx) = start_with(cx, store.clone(), p.clone()).await;
        let session = session_of(&view, cx).await;
        let event = |k: DraftKey, t: Option<&str>, updated: i64, cx: &mut VisualTestContext| {
            p.push_event(ProviderEvent::DraftChanged {
                key: k,
                text: t.map(Arc::from),
                updated,
            });
            cx.run_until_parked();
        };
        // New draft, and a newer edit of an existing one.
        event(key("C1", None), Some("from phone"), 300, cx);
        event(key("C2", None), Some("edited there"), 400, cx);
        assert_eq!(
            draft(&session, cx, &key("C1", None)).as_deref(),
            Some("from phone")
        );
        assert_eq!(
            draft(&session, cx, &key("C2", None)).as_deref(),
            Some("edited there")
        );
        assert_eq!(
            stored(&store, key("C2", None)).await.as_deref(),
            Some("edited there")
        );
        // An older edit loses.
        event(key("C2", None), Some("stale"), 200, cx);
        assert_eq!(
            draft(&session, cx, &key("C2", None)).as_deref(),
            Some("edited there")
        );
        // A delete at or after the local edit removes it; an older one does not.
        event(key("C1", None), None, 100, cx);
        assert!(draft(&session, cx, &key("C1", None)).is_some());
        event(key("C1", None), None, 900, cx);
        assert_eq!(draft(&session, cx, &key("C1", None)), None);
        assert_eq!(stored(&store, key("C1", None)).await, None);
        // Nothing an event brought is pushed back.
        assert!(puts(&p).is_empty());
    }

    #[gpui::test]
    async fn an_event_updates_an_untouched_open_composer_only(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = syncing();
        let store = seeded(&[(key("C1", None), "base", 100)]).await;
        let (view, cx) = start_with(cx, store, p.clone()).await;
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| s.open(cid("C1"), cx));
        cx.run_until_parked();
        let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
        assert_eq!(
            composer.read_with(cx, |c, cx| c.text(cx).to_string()),
            "base"
        );
        p.push_event(ProviderEvent::DraftChanged {
            key: key("C1", None),
            text: Some(Arc::from("v2")),
            updated: 200,
        });
        cx.run_until_parked();
        assert_eq!(composer.read_with(cx, |c, cx| c.text(cx).to_string()), "v2");
        // Typed since: the composer wins over the next event.
        composer.update(cx, |c, cx| c.set_text("typing".into(), cx));
        p.push_event(ProviderEvent::DraftChanged {
            key: key("C1", None),
            text: Some(Arc::from("v3")),
            updated: 300,
        });
        cx.run_until_parked();
        assert_eq!(
            composer.read_with(cx, |c, cx| c.text(cx).to_string()),
            "typing"
        );
    }

    #[gpui::test]
    async fn without_the_capability_nothing_is_called(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let p = provider();
        let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p.clone()).await;
        let session = session_of(&view, cx).await;
        p.push_event(ProviderEvent::Connected { reconnect: false });
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), ComposedText::plain("hi"), cx)
        });
        cx.run_until_parked();
        assert!(puts(&p).is_empty());
        assert!(!p.calls().iter().any(|c| matches!(c, Call::PutDraft { .. })));
    }

    /// A send clears its draft on the provider too.
    #[gpui::test]
    async fn a_send_clears_its_draft_on_the_provider(cx: &mut TestAppContext) {
        use gpui::Focusable as _;
        let _dir = init(cx);
        let p = syncing();
        let (view, cx) = start_with(cx, Arc::new(MemoryStore::default()), p.clone()).await;
        connect(&p, cx);
        let session = session_of(&view, cx).await;
        session.update(cx, |s, cx| {
            s.set_draft(key("C1", None), ComposedText::plain("hi"), cx);
            s.open(cid("C1"), cx);
        });
        cx.run_until_parked();
        let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
        assert_eq!(composer.read_with(cx, |c, cx| c.text(cx).to_string()), "hi");
        let focus = composer.read_with(cx, |c, cx| c.focus_handle(cx));
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.dispatch_action(components::Send);
        cx.run_until_parked();
        assert_eq!(
            puts(&p),
            vec![
                (key("C1", None), Some("hi".to_string())),
                (key("C1", None), None),
            ]
        );
    }
}

// One draft in more than one window: a composer nobody typed in never writes
// over, or deletes, what another window stored.
mod windows {
    use super::*;
    use crate::reconnect_gap::GateStore;
    use std::time::Duration;

    type ComposerHandle = Entity<components::Composer<parla::session::WorkspaceSession>>;

    const THREAD: Option<&str> = Some("1.000000");

    fn text(composer: &ComposerHandle, cx: &mut VisualTestContext) -> String {
        composer.read_with(cx, |c, cx| c.text(cx).to_string())
    }

    fn type_in(composer: &ComposerHandle, text: &str, cx: &mut VisualTestContext) {
        composer.update(cx, |c, cx| c.set_text(text.into(), cx));
        cx.run_until_parked();
    }

    async fn show(view: &Entity<RootView>, c: &str, cx: &mut VisualTestContext) {
        let session = session_of(view, cx).await;
        session.update(cx, |s, cx| s.open(cid(c), cx));
        cx.run_until_parked();
    }

    fn main_composer(view: &Entity<RootView>, cx: &mut VisualTestContext) -> ComposerHandle {
        view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone())
    }

    /// Opens the thread of `C2` in the right panel of the main window.
    fn open_thread(view: &Entity<RootView>, cx: &mut VisualTestContext) -> ComposerHandle {
        let root = domain::MessageId {
            conversation: cid("C2"),
            ts: ts("1.000000"),
        };
        view.update_in(cx, |v, window, cx| v.open_thread_panel(root, window, cx));
        cx.run_until_parked();
        let panel = view.read_with(cx, |v, cx| v.thread_panel(cx).cloned().unwrap());
        panel.read_with(cx, |p, _| p.composer().clone())
    }

    fn close_thread(composer: &ComposerHandle, cx: &mut VisualTestContext) {
        use gpui::Focusable as _;
        let focus = composer.read_with(cx, |c, cx| c.focus_handle(cx));
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.dispatch_action(components::ClosePanel);
        cx.run_until_parked();
    }

    fn open_popout(k: &DraftKey, cx: &mut VisualTestContext) -> ComposerHandle {
        cx.update(|_, cx| match &k.thread {
            Some(t) => {
                parla::popout::open_thread(ws(), k.conversation.clone(), t.clone(), cx);
            }
            None => {
                parla::popout::open_conversation(ws(), k.conversation.clone(), cx);
            }
        });
        cx.run_until_parked();
        cx.update(|_, cx| parla::popout::composers_for(&ws(), k, cx))
            .pop()
            .expect("popout composer")
    }

    fn close_popouts(cx: &mut VisualTestContext) {
        cx.update(|_, cx| {
            for window in cx.windows() {
                if let Some(popout) = window.downcast::<parla::popout::PopoutView>() {
                    popout
                        .update(cx, |_, window, _| window.remove_window())
                        .unwrap();
                }
            }
        });
        cx.run_until_parked();
    }

    /// Types `text` in a pop-out of `k` and closes it.
    fn leave_a_popout_draft(k: &DraftKey, text: &str, cx: &mut VisualTestContext) {
        let composer = open_popout(k, cx);
        type_in(&composer, text, cx);
        drop(composer);
        close_popouts(cx);
    }

    /// Stores `text` as another window does, without a pop-out whose close
    /// would join it to what is typed here.
    fn store_elsewhere(
        view: &Entity<RootView>,
        k: &DraftKey,
        text: &str,
        cx: &mut VisualTestContext,
    ) {
        let session = view
            .read_with(cx, |v, _| v.session().cloned())
            .expect("a session is shown");
        session.update(cx, |s, cx| {
            s.set_draft(k.clone(), ComposedText::plain(text), cx)
        });
        cx.run_until_parked();
    }

    async fn stored(store: &dyn Store, k: &DraftKey) -> Option<(String, i64)> {
        store
            .drafts(&ws())
            .await
            .unwrap()
            .iter()
            .find(|(key, _, _)| key == k)
            .map(|(_, b, at)| (b.text.to_string(), *at))
    }

    async fn stored_text(store: &dyn Store, k: &DraftKey) -> Option<String> {
        stored(store, k).await.map(|(t, _)| t)
    }

    fn quit(app: &TestAppContext) {
        app.quit();
        // The windows closed with the quit; their releases have run.
        for _ in 0..50 {
            app.executor().run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[gpui::test]
    async fn a_popout_draft_outlives_the_blank_main_composer(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C1", cx).await;
        let k = key("C1", None);
        leave_a_popout_draft(&k, "typed in the pop-out", cx);
        show(&view, "C2", cx).await;
        assert_eq!(
            stored_text(&*store, &k).await.as_deref(),
            Some("typed in the pop-out"),
            "leaving the blank composer deleted the draft"
        );
        show(&view, "C1", cx).await;
        assert_eq!(text(&main_composer(&view, cx), cx), "typed in the pop-out");
    }

    #[gpui::test]
    async fn a_popout_thread_draft_outlives_the_blank_thread_panel(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        let panel = open_thread(&view, cx);
        let k = key("C2", THREAD);
        leave_a_popout_draft(&k, "typed in the thread pop-out", cx);
        close_thread(&panel, cx);
        assert_eq!(
            stored_text(&*store, &k).await.as_deref(),
            Some("typed in the thread pop-out"),
            "closing the blank thread panel deleted the draft"
        );
        let panel = open_thread(&view, cx);
        assert_eq!(text(&panel, cx), "typed in the thread pop-out");
    }

    #[gpui::test]
    async fn a_popout_draft_outlives_an_older_text_in_the_main_composer(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = seeded_store().await;
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        assert_eq!(text(&main_composer(&view, cx), cx), "hello");
        let k = key("C2", None);
        leave_a_popout_draft(&k, "hello and more", cx);
        show(&view, "C1", cx).await;
        assert_eq!(
            stored_text(&*store, &k).await.as_deref(),
            Some("hello and more"),
            "the older text of the main window replaced the newer draft"
        );
        show(&view, "C2", cx).await;
        assert_eq!(text(&main_composer(&view, cx), cx), "hello and more");
    }

    #[gpui::test]
    async fn a_closed_popouts_draft_survives_quitting(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let app = cx.clone();
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        open_thread(&view, cx);
        for k in [key("C2", None), key("C2", THREAD)] {
            leave_a_popout_draft(&k, "typed in the pop-out", cx);
        }
        quit(&app);
        for k in [key("C2", None), key("C2", THREAD)] {
            assert_eq!(
                stored_text(&*store, &k).await.as_deref(),
                Some("typed in the pop-out"),
                "quitting deleted {k:?}"
            );
        }
    }

    #[gpui::test]
    async fn an_open_popouts_draft_survives_quitting(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let app = cx.clone();
        let store = seeded_store().await;
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        let k = key("C2", None);
        let popout = open_popout(&k, cx);
        type_in(&popout, "newer in the pop-out", cx);
        drop(popout);
        quit(&app);
        assert_eq!(
            stored_text(&*store, &k).await.as_deref(),
            Some("newer in the pop-out")
        );
    }

    /// The other way round: a pop-out left as it was filled does not write
    /// over what the main window stored.
    #[gpui::test]
    async fn an_untouched_popout_leaves_the_main_windows_draft(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C1", cx).await;
        let k = key("C1", None);
        drop(open_popout(&k, cx));
        type_in(&main_composer(&view, cx), "typed in the main window", cx);
        show(&view, "C2", cx).await;
        close_popouts(cx);
        assert_eq!(
            stored_text(&*store, &k).await.as_deref(),
            Some("typed in the main window"),
            "closing the blank pop-out deleted the draft"
        );
    }

    #[gpui::test]
    async fn an_untouched_composer_never_writes(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = seeded_store().await;
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        let panel = open_thread(&view, cx);
        close_thread(&panel, cx);
        show(&view, "C1", cx).await;
        assert_eq!(
            stored(&*store, &key("C2", None)).await,
            Some(("hello".into(), 100)),
            "the draft and its time are as they were"
        );
        assert_eq!(
            stored(&*store, &key("C2", THREAD)).await,
            Some(("in the thread".into(), 200))
        );
    }

    #[gpui::test]
    async fn a_composer_emptied_on_purpose_deletes_its_draft(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = seeded_store().await;
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        type_in(&main_composer(&view, cx), "", cx);
        let panel = open_thread(&view, cx);
        type_in(&panel, "", cx);
        close_thread(&panel, cx);
        show(&view, "C1", cx).await;
        assert!(store.drafts(&ws()).await.unwrap().is_empty());
    }

    /// Typed and deleted again: the composer held no draft, so there is none
    /// to delete, and another window's stays.
    #[gpui::test]
    async fn a_composer_typed_in_and_emptied_leaves_another_windows_draft(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C1", cx).await;
        let k = key("C1", None);
        let main = main_composer(&view, cx);
        type_in(&main, "never mind", cx);
        store_elsewhere(&view, &k, "typed in the pop-out", cx);
        assert_eq!(text(&main, cx), "never mind", "typed text is not replaced");
        type_in(&main, "", cx);
        show(&view, "C2", cx).await;
        assert_eq!(
            stored_text(&*store, &k).await.as_deref(),
            Some("typed in the pop-out")
        );
    }

    #[gpui::test]
    async fn an_untouched_composer_shows_the_draft_another_window_stored(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let (view, cx) = start(cx, seeded_store().await).await;
        show(&view, "C2", cx).await;
        let panel = open_thread(&view, cx);
        leave_a_popout_draft(&key("C2", None), "newer", cx);
        leave_a_popout_draft(&key("C2", THREAD), "newer in the thread", cx);
        assert_eq!(text(&main_composer(&view, cx), cx), "newer");
        assert_eq!(text(&panel, cx), "newer in the thread");
        // Emptied in another window: the untouched composer empties too.
        leave_a_popout_draft(&key("C2", None), "", cx);
        assert_eq!(text(&main_composer(&view, cx), cx), "");
    }

    #[gpui::test]
    async fn typed_text_is_never_replaced_by_another_windows_draft(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = seeded_store().await;
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        let main = main_composer(&view, cx);
        type_in(&main, "being typed", cx);
        store_elsewhere(&view, &key("C2", None), "newer", cx);
        assert_eq!(text(&main, cx), "being typed");
    }

    /// The composer was built before the store answered: it shows the draft
    /// once it is read, and leaving it does not delete the draft.
    #[gpui::test]
    async fn a_draft_read_after_the_composer_opened_is_kept(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = GateStore::new();
        let k = key("C2", None);
        store
            .draft_put(&ws(), k.clone(), Some(ComposedText::plain("hello")), 100)
            .await
            .unwrap();
        let (open, gate) = futures::channel::oneshot::channel();
        *store.drafts_gate.lock().unwrap() = Some(gate);
        let mut registry = ProviderRegistry::new();
        registry.add(FakeFactory::default().with_provider(provider()));
        let st: Arc<dyn Store> = store.clone();
        let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, st, window, cx));
        cx.run_until_parked();
        show(&view, "C2", cx).await;
        let main = main_composer(&view, cx);
        assert_eq!(text(&main, cx), "", "the drafts are not read yet");
        open.send(()).unwrap();
        cx.run_until_parked();
        let shown = text(&main, cx);
        show(&view, "C1", cx).await;
        assert_eq!(
            stored_text(&*store, &k).await.as_deref(),
            Some("hello"),
            "leaving the composer deleted a draft it never showed"
        );
        assert_eq!(shown, "hello");
    }

    /// A draft that waits while a message is edited is stored when the
    /// conversation is left.
    #[gpui::test]
    async fn a_draft_waiting_behind_an_edit_is_kept(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        let main = main_composer(&view, cx);
        type_in(&main, "half a message", cx);
        main.update(cx, |c, cx| {
            c.handle_timeline_event(
                &components::TimelineEvent::EditRequested {
                    id: domain::MessageId {
                        conversation: cid("C2"),
                        ts: ts("1.000000"),
                    },
                    text: "root".into(),
                },
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(text(&main, cx), "root", "the edit is open");
        show(&view, "C1", cx).await;
        assert_eq!(
            stored_text(&*store, &key("C2", None)).await.as_deref(),
            Some("half a message")
        );
    }

    /// Presses Send in `composer`, which is in the window of `cx`.
    fn send(composer: &ComposerHandle, cx: &mut VisualTestContext) {
        use gpui::Focusable as _;
        let focus = composer.read_with(cx, |c, cx| c.focus_handle(cx));
        cx.update(|window, cx| window.focus(&focus, cx));
        cx.dispatch_action(components::Send);
        cx.run_until_parked();
    }

    /// Presses Send in `composer`, the composer of the only open pop-out.
    fn send_in_popout(composer: &ComposerHandle, cx: &mut VisualTestContext) {
        let handle = cx
            .windows()
            .into_iter()
            .find(|w| w.downcast::<parla::popout::PopoutView>().is_some())
            .expect("a pop-out is open");
        let mut popout = VisualTestContext::from_window(handle, cx);
        send(composer, &mut popout);
    }

    /// The texts of the messages of `c` in the session's window.
    async fn sent(view: &Entity<RootView>, c: &str, cx: &mut VisualTestContext) -> Vec<String> {
        let session = session_of(view, cx).await;
        session.read_with(cx, |s, _| {
            s.state().windows[&cid(c)]
                .messages()
                .iter()
                .map(|m| m.text.to_string())
                .collect()
        })
    }

    #[gpui::test]
    async fn a_sent_gif_leaves_the_draft_in_the_composer(cx: &mut TestAppContext) {
        use components::gif_picker::{GifPickMode, GifPicked, GifSources, fake};
        let _dir = init(cx);
        let gif = fake::item("cat", "A cat", 4, 3);
        let source = fake::FakeGifSource::new(vec![fake::ready_tab("gifs", "Gifs")])
            .with_answer(Ok(fake::page(vec![gif.clone()], None)));
        cx.update(|cx| cx.set_global(GifSources(Arc::new(source))));
        let store = seeded_store().await;
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        let main = main_composer(&view, cx);
        assert_eq!(text(&main, cx), "hello");
        main.update_in(cx, |c, window, cx| c.toggle_gif_picker(window, cx));
        cx.run_until_parked();
        let picker = main.read_with(cx, |c, _| c.gif_picker().cloned().expect("picker open"));
        picker.update(cx, |_, cx| {
            cx.emit(GifPicked {
                item: gif.clone(),
                mode: GifPickMode::Send,
            })
        });
        cx.run_until_parked();
        assert!(
            sent(&view, "C2", cx)
                .await
                .contains(&gif.full_url.to_string()),
            "the GIF was sent"
        );
        assert_eq!(text(&main, cx), "hello", "the GIF emptied the composer");
        let k = key("C2", None);
        assert_eq!(stored_text(&*store, &k).await.as_deref(), Some("hello"));
        show(&view, "C1", cx).await;
        assert_eq!(stored_text(&*store, &k).await.as_deref(), Some("hello"));
    }

    /// Both windows show the stored draft; the pop-out sends another text.
    #[gpui::test]
    async fn a_send_from_a_popout_leaves_the_main_windows_text(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = seeded_store().await;
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        let main = main_composer(&view, cx);
        let k = key("C2", None);
        let popout = open_popout(&k, cx);
        assert_eq!(text(&popout, cx), "hello");
        type_in(&popout, "something else", cx);
        send_in_popout(&popout, cx);
        assert!(
            sent(&view, "C2", cx)
                .await
                .contains(&"something else".to_string())
        );
        assert_eq!(text(&popout, cx), "");
        assert_eq!(text(&main, cx), "hello", "text that was not sent is gone");
        show(&view, "C1", cx).await;
        assert_eq!(
            stored_text(&*store, &k).await.as_deref(),
            Some("hello"),
            "the text left on screen is stored when it is left"
        );
    }

    #[gpui::test]
    async fn a_send_from_the_main_window_leaves_a_popouts_text(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = seeded_store().await;
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        let main = main_composer(&view, cx);
        let k = key("C2", None);
        let popout = open_popout(&k, cx);
        type_in(&main, "something else", cx);
        send(&main, cx);
        assert_eq!(text(&main, cx), "");
        assert_eq!(text(&popout, cx), "hello", "text that was not sent is gone");
        drop(popout);
        close_popouts(cx);
        assert_eq!(stored_text(&*store, &k).await.as_deref(), Some("hello"));
    }

    /// The draft another window stored since is not the sender's to clear.
    #[gpui::test]
    async fn a_send_leaves_a_draft_another_window_stored(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = Arc::new(MemoryStore::default());
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C1", cx).await;
        let main = main_composer(&view, cx);
        type_in(&main, "a quick answer", cx);
        let k = key("C1", None);
        store_elsewhere(&view, &k, "a long draft", cx);
        send(&main, cx);
        assert!(
            sent(&view, "C1", cx)
                .await
                .contains(&"a quick answer".to_string())
        );
        assert_eq!(
            stored_text(&*store, &k).await.as_deref(),
            Some("a long draft"),
            "the send deleted a draft that was not sent"
        );
        show(&view, "C2", cx).await;
        show(&view, "C1", cx).await;
        assert_eq!(text(&main_composer(&view, cx), cx), "a long draft");
    }

    /// The very text on screen in both windows is sent: it is nowhere after.
    #[gpui::test]
    async fn a_send_clears_its_own_draft_in_every_window(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = seeded_store().await;
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        let main = main_composer(&view, cx);
        let k = key("C2", None);
        let popout = open_popout(&k, cx);
        send_in_popout(&popout, cx);
        assert!(sent(&view, "C2", cx).await.contains(&"hello".to_string()));
        assert_eq!(text(&popout, cx), "");
        assert_eq!(text(&main, cx), "");
        assert_eq!(stored_text(&*store, &k).await, None);
        show(&view, "C1", cx).await;
        assert_eq!(stored_text(&*store, &k).await, None);
    }

    /// A draft changed before the send is still the sender's own.
    #[gpui::test]
    async fn a_send_clears_the_draft_its_composer_was_filled_with(cx: &mut TestAppContext) {
        let _dir = init(cx);
        let store = seeded_store().await;
        let (view, cx) = start(cx, store.clone()).await;
        show(&view, "C2", cx).await;
        let main = main_composer(&view, cx);
        type_in(&main, "hello, all", cx);
        send(&main, cx);
        assert_eq!(text(&main, cx), "");
        assert_eq!(stored_text(&*store, &key("C2", None)).await, None);
        let panel = open_thread(&view, cx);
        assert_eq!(text(&panel, cx), "in the thread");
        send(&panel, cx);
        assert_eq!(text(&panel, cx), "");
        close_thread(&panel, cx);
        assert_eq!(stored_text(&*store, &key("C2", THREAD)).await, None);
    }
}
