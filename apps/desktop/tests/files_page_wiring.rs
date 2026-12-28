//! The workspace Files page wired to the window: the sidebar entry opens it
//! and it lists the provider's files newest first; the entry is hidden where
//! the provider cannot list files.

use std::sync::Arc;

use components::SidebarSource as _;
use domain::test_support::{FakeFactory, FakeProvider, cid, conv, member, uid};
use domain::{Capabilities, FileHit, FileId, FileKind, FileRef, ProviderExt};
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

fn hit(id: &str, name: &str, at: i64) -> FileHit {
    FileHit {
        file: FileRef {
            id: FileId(Arc::from(id)),
            name: Arc::from(name),
            title: None,
            mime: Arc::from("application/octet-stream"),
            size: 10,
            kind: FileKind::Other,
            thumbs: Arc::from([]),
            animated: [].into(),
            download: None,
            preview: None,
            video: None,
            tombstone: false,
            lines: None,
            ext: ProviderExt::none(),
        },
        conversation: Some(cid("C1")),
        author: Some(uid("u2")),
        ts: None,
        created: Some(jiff::Timestamp::from_second(at).unwrap()),
    }
}

fn window(cx: &mut TestAppContext, list_files: bool) -> (Entity<RootView>, &mut VisualTestContext) {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            list_files,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Bob"));
    p.add_workspace_file(hit("F1", "old.bin", 1_700_000_000));
    p.add_workspace_file(hit("F2", "new.bin", 1_700_100_000));
    p.add_workspace_file(hit("F3", "mid.bin", 1_700_050_000));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    (view, vcx)
}

#[gpui::test]
async fn the_sidebar_entry_opens_the_page_with_the_files_newest_first(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx, true);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    assert!(session.read_with(cx, |s, _| s.files_entry()));
    session.update(cx, |s, cx| s.open_files(cx));
    cx.run_until_parked();
    let page = view
        .read_with(cx, |v, cx| v.files_page(cx).cloned())
        .expect("page open");
    let tab = page.read_with(cx, |p, _| p.tab().clone());
    cx.run_until_parked();
    assert_eq!(
        tab.read_with(cx, |t, _| t.file_names()),
        ["new.bin", "mid.bin", "old.bin"]
    );
    // The type filter narrows it by what the provider says.
    page.update(cx, |p, cx| p.set_kind(Some(FileKind::Image), cx));
    cx.run_until_parked();
    assert!(tab.read_with(cx, |t, _| t.file_names().is_empty()));
}

#[gpui::test]
async fn the_entry_is_hidden_where_files_cannot_be_listed(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx, false);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    assert!(!session.read_with(cx, |s, _| s.files_entry()));
}
