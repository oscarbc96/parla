//! Drafts, Files, People, Reminders and Scheduled fill the centre column like
//! Threads and Later: the right column stays free for a thread, profile,
//! search, details or plugin, Back and Escape close them, and the sidebar
//! marks the open one.

use std::sync::Arc;

use components::{
    DraftsEvent, FilesPageEvent, PeopleEvent, RemindersEvent, ScheduledEvent, SidebarView,
};
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, uid};
use domain::{Capabilities, MessageId};
use gpui::{Entity, TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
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

fn mid() -> MessageId {
    msg("C1", "1700000100.000000", "").id
}

fn window(cx: &mut TestAppContext) -> (Entity<RootView>, &mut VisualTestContext) {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            threads: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Bob"));
    let mut m = msg("C1", "1700000100.000000", "hello");
    m.author = Some(uid("u2"));
    p.add_message(m);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    vcx.run_until_parked();
    (view, vcx)
}

const VIEWS: [SidebarView; 5] = [
    SidebarView::Drafts,
    SidebarView::Files,
    SidebarView::People,
    SidebarView::Reminders,
    SidebarView::Scheduled,
];

fn open(view: &Entity<RootView>, which: SidebarView, cx: &mut VisualTestContext) {
    view.update_in(cx, |v, w, cx| match which {
        SidebarView::Drafts => v.open_drafts(w, cx),
        SidebarView::People => v.open_people(w, cx),
        SidebarView::Files => v.open_files(w, cx),
        SidebarView::Reminders => v.open_reminders(w, cx),
        SidebarView::Scheduled => v.open_scheduled(w, cx),
        _ => unreachable!(),
    });
    cx.run_until_parked();
}

/// What the view's own close button or Escape emits.
fn close(view: &Entity<RootView>, which: SidebarView, cx: &mut VisualTestContext) {
    match which {
        SidebarView::Drafts => {
            let v = view.read_with(cx, |v, cx| v.drafts_view(cx).cloned().unwrap());
            v.update(cx, |_, cx| cx.emit(DraftsEvent::Close));
        }
        SidebarView::People => {
            let v = view.read_with(cx, |v, cx| v.people_directory(cx).cloned().unwrap());
            v.update(cx, |_, cx| cx.emit(PeopleEvent::Close));
        }
        SidebarView::Files => {
            let v = view.read_with(cx, |v, cx| v.files_page(cx).cloned().unwrap());
            v.update(cx, |_, cx| cx.emit(FilesPageEvent::Close));
        }
        SidebarView::Reminders => {
            let v = view.read_with(cx, |v, cx| v.reminders_view(cx).cloned().unwrap());
            v.update(cx, |_, cx| cx.emit(RemindersEvent::Close));
        }
        SidebarView::Scheduled => {
            let v = view.read_with(cx, |v, cx| v.scheduled_view(cx).cloned().unwrap());
            v.update(cx, |_, cx| cx.emit(ScheduledEvent::Close));
        }
        _ => unreachable!(),
    }
    cx.run_until_parked();
}

fn sidebar_view(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Option<SidebarView> {
    let sidebar = view.read_with(cx, |v, _| v.sidebar().unwrap().clone());
    sidebar.read_with(cx, |s, _| s.open_view())
}

#[gpui::test]
async fn each_view_opens_in_the_centre_and_closes_the_right_panel(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    for which in VIEWS {
        view.update_in(cx, |v, w, cx| v.open_thread_panel(mid(), w, cx));
        view.read_with(cx, |v, cx| assert!(v.thread_panel(cx).is_some()));
        open(&view, which, cx);
        view.read_with(cx, |v, cx| {
            assert_eq!(v.open_collection_kind(cx), Some(which), "{which:?}");
            assert!(!v.right_panel_open(cx), "{which:?} left a right panel open");
        });
        assert_eq!(sidebar_view(&view, cx), Some(which));
        close(&view, which, cx);
        view.read_with(cx, |v, cx| assert!(!v.collection_open(cx)));
    }
}

#[gpui::test]
async fn closing_a_view_returns_to_the_conversation(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    for which in VIEWS {
        open(&view, which, cx);
        close(&view, which, cx);
        view.read_with(cx, |v, cx| {
            assert!(!v.collection_open(cx), "{which:?}");
            assert_eq!(v.shown_conversation(cx), Some(&cid("C1")));
        });
        assert_eq!(sidebar_view(&view, cx), None);
    }
}

#[gpui::test]
async fn back_closes_the_view_and_keeps_the_conversation(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    for which in VIEWS {
        open(&view, which, cx);
        view.update_in(cx, |v, w, cx| v.go_back(w, cx));
        cx.run_until_parked();
        view.read_with(cx, |v, cx| {
            assert!(!v.collection_open(cx), "{which:?}");
            assert_eq!(v.shown_conversation(cx), Some(&cid("C1")));
        });
        assert_eq!(sidebar_view(&view, cx), None);
    }
}

#[gpui::test]
async fn a_thread_can_open_beside_a_view(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    for which in VIEWS {
        open(&view, which, cx);
        view.update_in(cx, |v, w, cx| v.open_thread_panel(mid(), w, cx));
        view.read_with(cx, |v, cx| {
            assert!(v.thread_panel(cx).is_some());
            assert_eq!(v.open_collection_kind(cx), Some(which));
        });
        close(&view, which, cx);
    }
}

#[gpui::test]
async fn opening_a_view_again_keeps_it(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    open(&view, SidebarView::People, cx);
    let first = view.read_with(cx, |v, cx| v.people_directory(cx).cloned().unwrap());
    open(&view, SidebarView::People, cx);
    let again = view.read_with(cx, |v, cx| v.people_directory(cx).cloned().unwrap());
    assert_eq!(first, again);
}

#[gpui::test]
async fn a_profile_from_people_keeps_people_in_the_centre(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    open(&view, SidebarView::People, cx);
    let dir = view.read_with(cx, |v, cx| v.people_directory(cx).cloned().unwrap());
    dir.update(cx, |_, cx| cx.emit(PeopleEvent::ViewProfile(uid("u2"))));
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        assert_eq!(v.open_collection_kind(cx), Some(SidebarView::People));
        assert!(v.profile_panel(cx).is_some() && v.right_panel_open(cx));
    });
    assert_eq!(sidebar_view(&view, cx), Some(SidebarView::People));
    let panel = view.read_with(cx, |v, cx| v.profile_panel(cx).cloned().unwrap());
    panel.update(cx, |p, cx| p.close(cx));
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        assert_eq!(v.open_collection_kind(cx), Some(SidebarView::People));
        assert!(!v.right_panel_open(cx));
    });
}

#[gpui::test]
async fn picking_a_conversation_leaves_the_view(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx);
    open(&view, SidebarView::Drafts, cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    // A sidebar click: even the conversation already shown leaves the view.
    session.update(cx, |s, cx| {
        components::SidebarSource::open(s, cid("C1"), cx)
    });
    cx.run_until_parked();
    view.read_with(cx, |v, cx| assert!(!v.collection_open(cx)));
    assert_eq!(sidebar_view(&view, cx), None);
}
