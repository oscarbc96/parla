//! Canvases through the app: the Canvas tab shows only where the open channel
//! has one, reads the canvas on click, and a canvas file opens a read-only
//! viewer window.

use std::sync::Arc;

use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, sample_canvas, uid};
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

fn fake() -> FakeProvider {
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
        canvases: true,
        ..Capabilities::default()
    });
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p
}

#[gpui::test]
async fn the_canvas_tab_shows_only_where_the_channel_has_a_canvas(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (_, _, vcx) = app(cx, fake());
    assert!(vcx.debug_bounds("header-tab-files").is_some());
    assert!(vcx.debug_bounds("header-tab-canvas").is_none());
}

#[gpui::test]
async fn the_canvas_tab_reads_the_canvas_and_shows_its_title(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _, vcx) = app(cx, fake().with_canvas(&cid("C1"), sample_canvas("F9")));
    let tab = vcx.debug_bounds("header-tab-canvas").expect("canvas tab");
    assert!(vcx.debug_bounds("canvas-view").is_none());
    vcx.simulate_click(tab.center(), gpui::Modifiers::none());
    redraw(vcx);
    assert_eq!(
        view.read_with(vcx, |v, _| v.conversation_tab()),
        components::ConversationTab::Canvas
    );
    assert!(vcx.debug_bounds("canvas-view").is_some());
    assert!(vcx.debug_bounds("canvas-title").is_some(), "the title");
    assert!(vcx.debug_bounds("canvas-open-browser").is_some());
    assert!(vcx.debug_bounds("canvas-check-checked").is_some());
    assert!(vcx.debug_bounds("canvas-check-unchecked").is_some());
    let back = vcx.debug_bounds("header-tab-messages").expect("messages");
    vcx.simulate_click(back.center(), gpui::Modifiers::none());
    redraw(vcx);
    assert!(vcx.debug_bounds("canvas-view").is_none());
}

#[gpui::test]
async fn a_canvas_without_the_capability_asks_nothing_and_has_no_tab(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    let (_, _, vcx) = app(cx, p.with_canvas(&cid("C1"), sample_canvas("F9")));
    assert!(vcx.debug_bounds("header-tab-canvas").is_none());
}

fn canvas_file() -> FileRef {
    FileRef {
        id: FileId(Arc::from("F9")),
        name: Arc::from("handbook"),
        title: Some(Arc::from("Team handbook")),
        mime: Arc::from("text/html"),
        size: 0,
        kind: FileKind::Canvas,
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

#[gpui::test]
async fn a_canvas_file_opens_the_read_only_viewer_window(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (_, session, vcx) = app(cx, fake().with_canvas(&cid("C1"), sample_canvas("F9")));
    assert!(
        vcx.update(|_, cx| parla::canvas_viewer::open_window(cx))
            .is_none()
    );
    session.update(vcx, |s, cx| {
        components::TimelineSource::open_canvas(s, &canvas_file(), cx)
    });
    vcx.run_until_parked();
    assert!(
        vcx.update(|_, cx| parla::canvas_viewer::open_window(cx))
            .is_some()
    );
    vcx.update(|_, cx| parla::canvas_viewer::close(cx));
    assert!(
        vcx.update(|_, cx| parla::canvas_viewer::open_window(cx))
            .is_none()
    );
}
