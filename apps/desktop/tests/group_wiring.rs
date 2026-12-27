//! The user group panel wired to the window: a group mention or a People
//! search row opens it (asking the provider for the members), a member opens
//! the profile, closing or replacing it clears the session's one slot.

use std::sync::Arc;

use components::{GroupPanelEvent, PeopleEvent, SidebarSource as _, TimelineSource as _};
use domain::test_support::{FakeFactory, FakeProvider, conv, member, uid};
use domain::{Capabilities, UserGroup};
use gpui::{Entity, TestAppContext, VisualTestContext};
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    // These tests read the session as soon as a panel closes, so no slide.
    std::fs::write(
        dir.path().join("settings.json"),
        r#"{ "reduce_motion": "on" }"#,
    )
    .unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    dir
}

fn provider() -> Arc<FakeProvider> {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            user_groups: true,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Bob"));
    for (id, handle) in [("S1", "design"), ("S2", "ops")] {
        p.add_user_group(UserGroup {
            id: id.into(),
            handle: handle.into(),
            name: handle.into(),
            member_count: 1,
            is_member: false,
            description: "".into(),
        });
        p.add_user_group_members(id, vec![uid("u2")]);
    }
    p
}

fn window(
    cx: &mut TestAppContext,
    p: Arc<FakeProvider>,
) -> (Entity<RootView>, &mut VisualTestContext) {
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    (view, vcx)
}

fn shown(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Option<Arc<str>> {
    view.read_with(cx, |v, cx| v.group_panel(cx).cloned())
        .map(|p| p.read_with(cx, |p, _| p.group_id().clone()))
}

fn slot(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Option<Arc<str>> {
    let s = view.read_with(cx, |v, _| v.session().unwrap().clone());
    s.read_with(cx, |s, _| {
        components::GroupSource::group_state(s)
            .user_group_members
            .as_ref()
            .map(|m| m.id.clone())
    })
}

#[gpui::test]
async fn a_group_mention_opens_the_panel_and_asks_for_the_members(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx, provider());
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open_user_group("S1".into(), cx));
    cx.run_until_parked();
    assert_eq!(shown(&view, cx).as_deref(), Some("S1"));
    assert_eq!(slot(&view, cx).as_deref(), Some("S1"));
    let members = session.read_with(cx, |s, _| {
        components::GroupSource::group_state(s)
            .user_group_members
            .as_ref()
            .and_then(|m| m.members.clone())
    });
    assert_eq!(members, Some(vec![uid("u2")]));
}

#[gpui::test]
async fn a_people_search_group_row_opens_the_panel(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx, provider());
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open_people(cx));
    cx.run_until_parked();
    let dir = view
        .read_with(cx, |v, cx| v.people_directory(cx).cloned())
        .expect("directory open");
    dir.update(cx, |_, cx| cx.emit(PeopleEvent::ViewGroup("S2".into())));
    cx.run_until_parked();
    assert_eq!(shown(&view, cx).as_deref(), Some("S2"));
}

#[gpui::test]
async fn a_member_opens_the_profile_and_the_group_slot_clears(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx, provider());
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open_user_group("S1".into(), cx));
    cx.run_until_parked();
    let panel = view
        .read_with(cx, |v, cx| v.group_panel(cx).cloned())
        .expect("group open");
    panel.update(cx, |_, cx| cx.emit(GroupPanelEvent::ViewProfile(uid("u2"))));
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        assert!(v.group_panel(cx).is_none());
        assert!(v.profile_panel(cx).is_some());
    });
    assert_eq!(slot(&view, cx), None);
}

#[gpui::test]
async fn closing_clears_the_slot_and_a_second_group_replaces_the_first(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = window(cx, provider());
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open_user_group("S1".into(), cx));
    cx.run_until_parked();
    session.update(cx, |s, cx| s.open_user_group("S2".into(), cx));
    cx.run_until_parked();
    assert_eq!(shown(&view, cx).as_deref(), Some("S2"));
    assert_eq!(
        slot(&view, cx).as_deref(),
        Some("S2"),
        "the slot kept the new group"
    );
    let panel = view
        .read_with(cx, |v, cx| v.group_panel(cx).cloned())
        .expect("group open");
    panel.update(cx, |p, cx| p.close(cx));
    cx.run_until_parked();
    view.read_with(cx, |v, cx| assert!(v.group_panel(cx).is_none()));
    assert_eq!(slot(&view, cx), None);
}
