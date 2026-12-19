//! Lists through the app: a list file card in a message opens a read-only
//! viewer window titled with the list, Esc closes it, and a provider without
//! lists downloads the file instead.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, msg, sample_list, uid};
use domain::{Capabilities, FileId, FileKind, FileRef, ProviderExt};
use gpui::{Entity, TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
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

fn redraw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn app(
    cx: &mut TestAppContext,
    provider: FakeProvider,
) -> (
    Entity<RootView>,
    Entity<parla::session::WorkspaceSession>,
    &mut VisualTestContext,
) {
    let p = Arc::new(provider);
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, st, window, cx));
    cx.run_until_parked();
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| {
        components::SidebarSource::open(s, cid("C1"), cx)
    });
    redraw(cx);
    (view, session, cx)
}

fn fake(lists: bool) -> FakeProvider {
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
        lists,
        ..Capabilities::default()
    });
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p
}

fn list_file() -> FileRef {
    FileRef {
        id: FileId(Arc::from("F9")),
        name: Arc::from("launch"),
        title: Some(Arc::from("Launch tasks")),
        mime: Arc::from("application/vnd.list"),
        size: 0,
        kind: FileKind::List,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

fn with_list_message(p: FakeProvider) -> FakeProvider {
    let mut m = msg("C1", "1000.000001", "the plan");
    m.files = Arc::from([list_file()]);
    p.add_message(m);
    p
}

#[gpui::test]
async fn clicking_a_list_file_opens_the_viewer_with_the_list_title(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let outer = cx.clone();
    let p = with_list_message(fake(true)).with_list(sample_list("F9"));
    let (_, _, vcx) = app(cx, p);
    assert!(
        vcx.update(|_, cx| parla::list_viewer::open_window(cx))
            .is_none()
    );
    let card = vcx.debug_bounds("file-card-F9").expect("the list card");
    vcx.simulate_click(card.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    let w = vcx
        .update(|_, cx| parla::list_viewer::open_window(cx))
        .expect("the viewer opened");
    vcx.run_until_parked();
    let title = vcx.update(|_, cx| {
        w.read_with(cx, |v, cx| v.list_title(cx).map(|t| t.to_string()))
            .unwrap()
    });
    assert_eq!(title.as_deref(), Some("Launch tasks"));

    // Esc closes it.
    let viewer = VisualTestContext::from_window(w.into(), &outer).into_mut();
    viewer.simulate_keystrokes("escape");
    viewer.run_until_parked();
    assert!(
        w.update(viewer, |_, _, _| ()).is_err(),
        "Esc closed the window"
    );
}

#[gpui::test]
async fn close_removes_the_viewer(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = fake(true).with_list(sample_list("F9"));
    let (_, session, vcx) = app(cx, p);
    session.update(vcx, |s, cx| {
        components::TimelineSource::open_list(s, &list_file(), cx)
    });
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| parla::list_viewer::open_window(cx))
            .is_some()
    );
    vcx.update(|_, cx| parla::list_viewer::close(cx));
    assert!(
        vcx.update(|_, cx| parla::list_viewer::open_window(cx))
            .is_none()
    );
}

#[gpui::test]
async fn without_the_capability_a_list_file_opens_no_viewer(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (_, session, vcx) = app(cx, fake(false));
    session.update(vcx, |s, cx| {
        components::TimelineSource::open_list(s, &list_file(), cx)
    });
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| parla::list_viewer::open_window(cx))
            .is_none()
    );
}
