//! A save added or removed on another device reaches the timeline, with the
//! Later view never opened.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, Op, cid, conv, member, msg, uid};
use domain::{Capabilities, MessageId, ProviderEvent, SavedItem};
use gpui::{TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn mid() -> MessageId {
    msg("C1", "1700000100.000000", "").id
}

fn item(id: MessageId) -> SavedItem {
    SavedItem {
        message: id,
        saved_at: 5,
        due: None,
        done: false,
        archived: false,
    }
}

type View<'a> = (
    gpui::Entity<RootView>,
    Arc<FakeProvider>,
    &'a mut VisualTestContext,
    tempfile::TempDir,
);

fn window(cx: &mut TestAppContext, saved: bool) -> View<'_> {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let caps = Capabilities {
        saved: true,
        ..Default::default()
    };
    let provider = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    provider.add_conversation(conv("C1", "general"));
    provider.add_member(member("u1", "Me"));
    let mut m = msg("C1", "1700000100.000000", "save me");
    m.saved = saved;
    provider.add_message(m);
    if saved {
        provider.set_saved_items(vec![item(mid())]);
    }
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    let session = view.read_with(vcx, |v, _| v.session().unwrap().clone());
    session.update(vcx, |s, cx| s.open(cid("C1"), cx));
    vcx.run_until_parked();
    (view, provider, vcx, dir)
}

/// What the timeline row shows.
fn shown_saved(view: &gpui::Entity<RootView>, cx: &mut VisualTestContext) -> bool {
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.read_with(cx, |s, _| {
        s.state().windows[&cid("C1")]
            .messages()
            .iter()
            .find(|m| m.id == mid())
            .expect("on screen")
            .saved
    })
}

#[gpui::test]
fn a_save_removed_elsewhere_leaves_the_timeline(cx: &mut TestAppContext) {
    let (view, p, cx, _dir) = window(cx, true);
    assert!(shown_saved(&view, cx));
    let before = p.request_count();
    p.set_saved_items(Vec::new());
    p.push_event(ProviderEvent::SavedChanged);
    cx.run_until_parked();
    assert!(!shown_saved(&view, cx));
    // Not in the list, nor in the archive.
    assert_eq!(p.request_count() - before, 2);
}

#[gpui::test]
fn a_save_added_elsewhere_reaches_the_timeline(cx: &mut TestAppContext) {
    let (view, p, cx, _dir) = window(cx, false);
    let before = p.request_count();
    // The second message is not on screen: it must not be asked for.
    let other = msg("C1", "1600000000.000000", "").id;
    p.set_saved_items(vec![item(mid()), item(other)]);
    p.push_event(ProviderEvent::SavedChanged);
    cx.run_until_parked();
    assert!(shown_saved(&view, cx));
    assert_eq!(p.request_count() - before, 1);
}

#[gpui::test]
fn a_burst_of_events_reads_the_list_once_and_once_after(cx: &mut TestAppContext) {
    let (_view, p, cx, _dir) = window(cx, true);
    let before = p.request_count();
    cx.run_until_parked();
    assert_eq!(p.request_count(), before, "no event, no request");
    p.hold(Op::Saved);
    for _ in 0..5 {
        p.push_event(ProviderEvent::SavedChanged);
    }
    cx.run_until_parked();
    assert_eq!(p.request_count() - before, 1);
    p.release();
    cx.run_until_parked();
    assert_eq!(p.request_count() - before, 2);
}

#[gpui::test]
fn a_save_archived_elsewhere_stays_marked(cx: &mut TestAppContext) {
    let (view, p, cx, _dir) = window(cx, true);
    p.set_saved_items(vec![SavedItem {
        archived: true,
        ..item(mid())
    }]);
    p.push_event(ProviderEvent::SavedChanged);
    cx.run_until_parked();
    assert!(shown_saved(&view, cx));
}
