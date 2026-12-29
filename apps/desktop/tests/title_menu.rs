//! The conversation title menu: the name and chevron in the header open the
//! conversation's existing actions, only those the provider can do, and each
//! entry runs the same handler as its button or row menu entry.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, uid};
use domain::{Capabilities, ConversationKind};
use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use parla::session::WorkspaceSession;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        parla::init_without_watcher(cx, ConfigPaths::at(dir.path()));
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    dir
}

fn fake(admin: bool) -> Arc<FakeProvider> {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            channel_admin: admin,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    let mut dm = conv("D1", "ada");
    dm.kind = ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    p.add_conversation(dm);
    let mut group = conv("G1", "ada, grace");
    group.kind = ConversationKind::Group;
    p.add_conversation(group);
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Ada Lovelace"));
    p
}

/// The app with `open` shown.
async fn start<'a>(
    cx: &'a mut TestAppContext,
    admin: bool,
    open: &'static str,
) -> (Entity<RootView>, &'a mut VisualTestContext) {
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(fake(admin)));
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store, window, cx));
    cx.run_until_parked();
    let s = session(&view, cx);
    s.update(cx, |s, cx| {
        components::SidebarSource::open(s, cid(open), cx)
    });
    frames(cx);
    (view, cx)
}

fn session(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Entity<WorkspaceSession> {
    view.read_with(cx, |v, _| v.session().unwrap().clone())
}

/// Two frames: a deferred menu lays out on the frame after it opens.
fn frames(cx: &mut VisualTestContext) {
    for _ in 0..2 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

fn click(cx: &mut VisualTestContext, sel: &'static str) {
    frames(cx);
    let b = cx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel} is drawn"));
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    frames(cx);
}

/// Opens the title menu and returns its host entries' labels.
fn open_menu(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Vec<String> {
    click(cx, "header-title-menu");
    view.read_with(cx, |v, cx| {
        let m = v.notify_menu().expect("the title menu is open").read(cx);
        m.extra_labels().iter().map(|l| l.to_string()).collect()
    })
}

/// The host entry labelled `label` in the open menu.
fn entry(view: &Entity<RootView>, cx: &mut VisualTestContext, label: &str) -> &'static str {
    let ix = view.read_with(cx, |v, cx| {
        v.notify_menu()
            .unwrap()
            .read(cx)
            .extra_labels()
            .iter()
            .position(|l| l == label)
            .unwrap_or_else(|| panic!("{label} is in the menu"))
    });
    // Debug selectors are static strings.
    format!("notify-extra-{ix}").leak()
}

#[gpui::test]
async fn a_channel_menu_has_its_actions_and_leave_with_admin(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, true, "C1").await;
    assert_eq!(
        open_menu(&view, cx),
        [
            "View channel details",
            "Star channel",
            "Copy link",
            "Collapse previews",
            "Open in new window",
            "Open in Split",
            "Leave channel"
        ]
    );
    view.read_with(cx, |v, cx| {
        let m = v.notify_menu().unwrap().read(cx);
        assert_eq!(m.kind(), &components::MenuKind::Row(cid("C1")));
    });
    assert!(cx.debug_bounds("notify-levels").is_some(), "notifications");
    assert!(cx.debug_bounds("notify-mute").is_some(), "mute");
}

#[gpui::test]
async fn without_channel_admin_there_is_no_leave(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, false, "C1").await;
    assert!(!open_menu(&view, cx).contains(&"Leave channel".to_string()));
}

#[gpui::test]
async fn a_direct_message_menu_is_the_subset(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, true, "D1").await;
    assert_eq!(
        open_menu(&view, cx),
        [
            "View profile",
            "Copy link",
            "Collapse previews",
            "Open in new window",
            "Open in Split"
        ]
    );
    assert!(cx.debug_bounds("notify-levels").is_none());
    assert!(cx.debug_bounds("notify-mute").is_some(), "mute");
}

#[gpui::test]
async fn a_group_menu_has_details_instead_of_a_profile(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, true, "G1").await;
    assert_eq!(
        open_menu(&view, cx),
        [
            "View details",
            "Copy link",
            "Collapse previews",
            "Open in new window",
            "Open in Split"
        ]
    );
    assert!(cx.debug_bounds("notify-mute").is_some(), "mute");
}

#[gpui::test]
async fn entries_run_the_existing_handlers(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, true, "C1").await;
    let s = session(&view, cx);

    open_menu(&view, cx);
    let sel = entry(&view, cx, "Star channel");
    click(cx, sel);
    assert!(s.read_with(cx, |s, _| s.is_starred(&cid("C1"))));
    assert!(open_menu(&view, cx).contains(&"Unstar channel".to_string()));
    cx.simulate_keystrokes("escape");
    frames(cx);

    open_menu(&view, cx);
    let sel = entry(&view, cx, "View channel details");
    click(cx, sel);
    assert!(view.read_with(cx, |v, cx| v.details_panel(cx).is_some()));

    open_menu(&view, cx);
    let sel = entry(&view, cx, "Copy link");
    click(cx, sel);
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()),
        Some("https://fake.example.test/C1".to_string())
    );

    let windows = cx.update(|_, cx| cx.windows().len());
    open_menu(&view, cx);
    let sel = entry(&view, cx, "Open in new window");
    click(cx, sel);
    assert_eq!(cx.update(|_, cx| cx.windows().len()), windows + 1);

    open_menu(&view, cx);
    click(cx, "notify-mute");
    assert!(s.read_with(cx, |s, _| {
        s.state().prefs_for(&cid("C1")).is_some_and(|p| p.muted)
    }));

    open_menu(&view, cx);
    let sel = entry(&view, cx, "Leave channel");
    click(cx, sel);
    assert!(view.read_with(cx, |v, _| v.admin_confirm().is_some()));
}

#[gpui::test]
async fn view_profile_opens_the_peers_profile(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, false, "D1").await;
    open_menu(&view, cx);
    let sel = entry(&view, cx, "View profile");
    click(cx, sel);
    assert!(view.read_with(cx, |v, cx| v.profile_panel(cx).is_some()));
}

/// A press on the title while its menu is open closes the menu; the next one
/// opens it again.
#[gpui::test]
async fn the_title_toggles_its_menu(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, false, "C1").await;
    open_menu(&view, cx);
    click(cx, "header-title-menu");
    assert!(
        view.read_with(cx, |v, _| v.notify_menu().is_none()),
        "closed"
    );
    click(cx, "header-title-menu");
    assert!(
        view.read_with(cx, |v, _| v.notify_menu().is_some()),
        "open again"
    );
}

/// In the open menu the arrows and Enter run an entry, and Escape closes it.
#[gpui::test]
async fn the_keyboard_moves_and_closes(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, false, "C1").await;
    let s = session(&view, cx);
    open_menu(&view, cx);
    cx.simulate_keystrokes("escape");
    frames(cx);
    assert!(
        view.read_with(cx, |v, _| v.notify_menu().is_none()),
        "closed"
    );
    open_menu(&view, cx);
    // Details, Star.
    cx.simulate_keystrokes("down down enter");
    frames(cx);
    assert!(s.read_with(cx, |s, _| s.is_starred(&cid("C1"))));
    assert!(
        view.read_with(cx, |v, _| v.notify_menu().is_none()),
        "ran and closed"
    );
}

/// The entry flips the conversation's flag, kept by Parla only, and reads
/// "Expand previews" while it is collapsed.
#[gpui::test]
async fn the_previews_entry_collapses_and_expands(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, false, "C1").await;
    let s = session(&view, cx);
    assert!(!s.read_with(cx, |s, _| s.previews_collapsed(&cid("C1"))));

    open_menu(&view, cx);
    let sel = entry(&view, cx, "Collapse previews");
    click(cx, sel);
    assert!(s.read_with(cx, |s, _| s.previews_collapsed(&cid("C1"))));
    let labels = open_menu(&view, cx);
    assert!(labels.contains(&"Expand previews".to_string()));
    assert!(!labels.contains(&"Collapse previews".to_string()));

    let sel = entry(&view, cx, "Expand previews");
    click(cx, sel);
    assert!(!s.read_with(cx, |s, _| s.previews_collapsed(&cid("C1"))));
}

/// A picked entry closes the menu over its fade: it stays drawn, is no longer
/// a menu to assistive technology, then goes, with the focus on the composer.
#[gpui::test]
async fn a_picked_menu_fades_out_and_goes(cx: &mut TestAppContext) {
    // Installed before the app starts, or it follows the machine's "reduce
    // motion" setting (on for Windows CI runners), where menus close at once.
    cx.update(|cx| components::set_motion(cx, components::Motion::Live));
    let _dir = init(cx);
    let (view, cx) = start(cx, false, "C1").await;
    open_menu(&view, cx);
    settle(cx);
    assert!(menu_nodes(cx) > 0, "open");
    // Details, Star.
    cx.simulate_keystrokes("down down enter");
    frames(cx);
    assert!(view.read_with(cx, |v, _| v.notify_menu().is_none()));
    assert!(cx.debug_bounds("notify-menu").is_some(), "leaving");
    assert_eq!(menu_nodes(cx), 0, "leaving");
    settle(cx);
    assert!(cx.debug_bounds("notify-menu").is_none(), "gone");
    cx.update(|window, cx| {
        let composer = view.read(cx).composer(cx).expect("composer").clone();
        assert!(composer.read(cx).focus_handle(cx).is_focused(window));
    });
    cx.update(|w, cx| {
        w.simulate_next_frame(cx);
    });
    frames(cx);
    assert_eq!(cx.update(|w, cx| w.simulate_next_frame(cx)), 0);
}

/// Past the popup fade.
fn settle(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(themes::metrics::DURATION_FAST + std::time::Duration::from_millis(1));
    frames(cx);
}

/// The menu and menu item nodes in the accessibility tree.
fn menu_nodes(cx: &mut VisualTestContext) -> usize {
    if !cx.update(|w, _| w.is_a11y_active()) {
        cx.simulate_accessibility_activation();
    }
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let json = cx
        .update(|w, _| w.debug_a11y_tree_json())
        .expect("accessibility is active");
    let tree: serde_json::Value = serde_json::from_str(&json).expect("tree dump is json");
    tree["nodes"]
        .as_object()
        .expect("nodes")
        .values()
        .filter(|n| {
            n["aria"]["role"]
                .as_str()
                .is_some_and(|r| r.starts_with("Menu") && r != "MenuBar")
        })
        .count()
}
