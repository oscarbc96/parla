//! ⌘K jumps anywhere: screens, Settings pages and sections, loaded threads,
//! saved items, and the "Search messages for ..." last row.

use std::sync::Arc;

use components::quick_switcher::Destination;
use components::{PickerDelegate as _, SidebarView, SwitchItem, SwitchTarget};
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use domain::{Capabilities, MessageId, SavedItem};
use gpui::{TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use parla::settings_window::Page;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    dir
}

fn thread_root() -> MessageId {
    msg("C1", "1700000100.000000", "").id
}

fn window(cx: &mut TestAppContext) -> (gpui::Entity<RootView>, &mut VisualTestContext) {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            threads: true,
            thread_inbox: true,
            saved: true,
            scheduled_send: true,
            list_files: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    let mut root = msg(
        "C1",
        "1700000100.000000",
        "one two three four five six seven pelican plans",
    );
    root.author = Some(uid("u1"));
    root.reply_count = 2;
    p.add_message(root);
    let mut saved = msg("C1", "1700000200.000000", "remember the walrus");
    saved.author = Some(uid("u1"));
    p.add_message(saved.clone());
    p.set_saved_items(vec![SavedItem {
        message: saved.id,
        saved_at: 1,
        due: None,
        done: false,
        archived: false,
    }]);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    vcx.run_until_parked();
    // Later loads the saved items; the switcher itself fetches nothing.
    view.update_in(vcx, |v, w, cx| v.open_collection(false, w, cx));
    vcx.run_until_parked();
    view.update_in(vcx, |v, w, cx| v.go_back(w, cx));
    vcx.run_until_parked();
    (view, vcx)
}

fn open_switcher(view: &gpui::Entity<RootView>, cx: &mut VisualTestContext) {
    view.update_in(cx, |v, w, cx| v.open_quick_switcher(w, cx));
    cx.run_until_parked();
}

fn items(view: &gpui::Entity<RootView>, cx: &mut VisualTestContext) -> Vec<SwitchItem> {
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    picker.read_with(cx, |p, _| p.delegate().items().to_vec())
}

fn matches(view: &gpui::Entity<RootView>, cx: &mut VisualTestContext) -> Vec<SwitchItem> {
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    picker.read_with(cx, |p, _| p.delegate().matches().to_vec())
}

fn destination(items: &[SwitchItem], d: Destination) -> Option<&SwitchItem> {
    items
        .iter()
        .find(|i| i.target == SwitchTarget::Go(d.clone()))
}

#[gpui::test]
async fn every_sidebar_screen_and_settings_page_is_listed(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    open_switcher(&view, cx);
    let items = items(&view, cx);
    let l = cx.update(|_, cx| i18n::gpui::localizer(cx));
    for screen in SidebarView::ALL {
        let it = destination(&items, Destination::Screen(screen))
            .unwrap_or_else(|| panic!("{screen:?} missing from the switcher"));
        assert_eq!(it.label, screen.label(&l));
    }
    for page in Page::ALL {
        let it = destination(&items, Destination::SettingsPage(page.id()))
            .unwrap_or_else(|| panic!("{page:?} missing from the switcher"));
        assert_eq!(it.label.as_ref(), page.label(&l));
        for &key in page.sections() {
            if Page::section_available(key) {
                let row = destination(&items, Destination::SettingsSection(page.id(), key))
                    .unwrap_or_else(|| panic!("{page:?} {key} missing from the switcher"));
                assert!(!row.label.contains(key), "{key} is not translated");
            }
        }
    }
}

#[gpui::test]
async fn enter_opens_a_screen_and_it_becomes_recent(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    open_switcher(&view, cx);
    assert!(
        destination(
            &matches(&view, cx),
            Destination::Screen(SidebarView::Scheduled)
        )
        .is_none(),
        "an empty query shows only what was opened"
    );
    cx.simulate_input("Scheduled");
    cx.run_until_parked();
    assert_eq!(
        matches(&view, cx)[0].target,
        SwitchTarget::Go(Destination::Screen(SidebarView::Scheduled))
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        assert_eq!(v.open_collection_kind(cx), Some(SidebarView::Scheduled));
    });
    open_switcher(&view, cx);
    assert!(
        destination(
            &matches(&view, cx),
            Destination::Screen(SidebarView::Scheduled)
        )
        .is_some()
    );
}

#[gpui::test]
async fn threads_match_by_parent_text_and_saved_by_message_text(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    open_switcher(&view, cx);
    cx.simulate_input("pelican");
    cx.run_until_parked();
    assert!(
        matches(&view, cx)
            .iter()
            .any(|i| i.target == SwitchTarget::Thread(thread_root()))
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    open_switcher(&view, cx);
    cx.simulate_input("walrus");
    cx.run_until_parked();
    let saved = msg("C1", "1700000200.000000", "").id;
    assert!(destination(&matches(&view, cx), Destination::Saved(saved)).is_some());
}

#[gpui::test]
async fn the_last_row_searches_messages_for_the_query(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    open_switcher(&view, cx);
    cx.simulate_input("zzzz");
    cx.run_until_parked();
    let found = matches(&view, cx);
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].target,
        SwitchTarget::Go(Destination::Search("zzzz".into()))
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let panel = view.read_with(cx, |v, cx| v.search_panel(cx).cloned().expect("search"));
    assert_eq!(panel.read_with(cx, |p, _| p.query().to_string()), "zzzz");
}

#[gpui::test]
async fn advanced_search_is_a_screen_of_the_switcher(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    open_switcher(&view, cx);
    cx.simulate_input("advanced search");
    cx.run_until_parked();
    assert_eq!(
        matches(&view, cx)[0].target,
        SwitchTarget::Go(Destination::AdvancedSearch)
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        assert!(v.search_panel(cx).is_some() && v.collection_open(cx));
    });
}

/// The titlebar is drawn only on macOS.
#[cfg(target_os = "macos")]
#[gpui::test]
async fn the_titlebar_search_pill_opens_the_switcher(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    let pill = cx
        .debug_bounds("titlebar-search")
        .expect("the pill is drawn");
    cx.simulate_click(pill.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.quick_switcher().is_some()));
}
