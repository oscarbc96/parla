//! The profile panel wired to the window: switcher, search, mentions and
//! authors open it; the status dialog and presence go to the provider.

use std::sync::Arc;

use components::{ProfileSource as _, TimelineSource as _};
use domain::test_support::{Call, FakeFactory, FakeProvider, cid, conv, member, uid};
use domain::{Capabilities, PresenceSetting, Profile};
use gpui::TestAppContext;
use parla::providers::ProviderRegistry;
use parla::root_view::RootView;
use settings::ConfigPaths;
use store::{MemoryStore, Store};

fn init(cx: &mut TestAppContext) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        // Panels and the sidebar move at once here; motion_panels tests them.
        cx.set_reduce_motion(true);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    dir
}

fn profile(u: &str, name: &str) -> Profile {
    Profile {
        user: uid(u),
        display_name: Arc::from(name),
        own_display_name: Default::default(),
        real_name: Arc::from(name),
        title: Some(Arc::from("Engineer")),
        pronouns: None,
        tz: None,
        status: None,
        email: None,
        phone: None,
        fields: Vec::new(),
        image: None,
        is_bot: false,
        deleted: false,
    }
}

type View<'a> = (
    gpui::Entity<RootView>,
    Arc<FakeProvider>,
    &'a mut gpui::VisualTestContext,
);

fn window(cx: &mut TestAppContext) -> View<'_> {
    let provider = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            status: true,
            presence: true,
            dnd: true,
            profile_edit: true,
            profile_photo: true,
            ..Default::default()
        }),
    );
    provider.add_conversation(conv("C1", "general"));
    let mut dm = conv("D1", "Bob");
    dm.kind = domain::ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    provider.add_conversation(dm);
    provider.add_member(member("u1", "Me"));
    provider.add_member(member("u2", "Bob"));
    provider.add_member(member("u9", "Zed Zorro"));
    provider.set_profile(profile("u9", "Zed Zorro"));
    provider.set_profile(profile("u2", "Bob"));
    provider.set_profile(profile("u1", "Me"));
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(provider.clone()));
    let st: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, vcx) = cx.add_window_view(|w, cx| RootView::new(&registry, st, w, cx));
    vcx.run_until_parked();
    (view, provider, vcx)
}

fn shown(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext) -> Option<String> {
    let panel = view.read_with(cx, |v, cx| v.profile_panel(cx).cloned())?;
    let model = panel.read_with(cx, |p, cx| p.model(cx));
    model.map(|m| m.name)
}

fn switch_to(view: &gpui::Entity<RootView>, cx: &mut gpui::VisualTestContext, query: &str) {
    view.update_in(cx, |v, w, cx| v.open_quick_switcher(w, cx));
    cx.run_until_parked();
    cx.simulate_input(query);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

#[gpui::test]
async fn person_without_dm_opens_profile(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _p, cx) = window(cx);
    switch_to(&view, cx, "Zorro");
    assert_eq!(shown(&view, cx).as_deref(), Some("Zed Zorro"));
}

#[gpui::test]
async fn person_with_dm_opens_the_dm_not_the_profile(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _p, cx) = window(cx);
    switch_to(&view, cx, "Bob");
    view.read_with(cx, |v, cx| {
        assert_eq!(v.shown_conversation(cx), Some(&cid("D1")));
        assert!(v.profile_panel(cx).is_none());
    });
}

#[gpui::test]
async fn mentions_and_authors_open_the_profile(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _p, cx) = window(cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open_profile(uid("u9"), cx));
    cx.run_until_parked();
    assert_eq!(shown(&view, cx).as_deref(), Some("Zed Zorro"));
    // Another person replaces it; the profile loads from the provider.
    session.update(cx, |s, cx| s.open_profile(uid("u2"), cx));
    cx.run_until_parked();
    assert_eq!(shown(&view, cx).as_deref(), Some("Bob"));
}

#[gpui::test]
async fn search_person_hit_opens_the_profile(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _p, cx) = window(cx);
    view.update_in(cx, |v, w, cx| v.open_search(w, cx));
    cx.run_until_parked();
    let panel = view
        .read_with(cx, |v, cx| v.search_panel(cx).cloned())
        .unwrap();
    panel.update(cx, |_, cx| {
        cx.emit(components::SearchPanelEvent::OpenPerson(uid("u9")))
    });
    cx.run_until_parked();
    assert_eq!(shown(&view, cx).as_deref(), Some("Zed Zorro"));
    // Search is a screen of its own: the profile opens beside it.
    view.read_with(cx, |v, cx| assert!(v.search_panel(cx).is_some()));
}

#[gpui::test]
async fn closing_the_profile_clears_the_session(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, _p, cx) = window(cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open_profile(uid("u9"), cx));
    cx.run_until_parked();
    let panel = view
        .read_with(cx, |v, cx| v.profile_panel(cx).cloned())
        .unwrap();
    panel.update(cx, |p, cx| p.close(cx));
    cx.run_until_parked();
    view.read_with(cx, |v, cx| assert!(v.profile_panel(cx).is_none()));
    session.read_with(cx, |s, _| assert!(s.shown_profile().is_none()));
}

#[gpui::test]
async fn set_status_action_saves_through_the_provider(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, provider, cx) = window(cx);
    view.update_in(cx, |v, w, cx| v.set_status_action(w, cx));
    cx.run_until_parked();
    let dialog = view
        .read_with(cx, |v, _| v.status_dialog().cloned())
        .expect("dialog");
    dialog.update(cx, |d, cx| {
        d.set_text("Heads down", cx);
        d.save(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |v, _| assert!(v.status_dialog().is_none()));
    assert!(
        provider
            .calls()
            .iter()
            .any(|c| matches!(c, Call::SetStatus(Some(s)) if &*s.text == "Heads down")),
        "{:?}",
        provider.calls()
    );
}

#[gpui::test]
async fn presence_goes_to_the_provider(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, provider, cx) = window(cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.set_presence(PresenceSetting::Away, cx));
    cx.run_until_parked();
    assert!(
        provider
            .calls()
            .contains(&Call::SetPresence(PresenceSetting::Away))
    );
    session.read_with(cx, |s, _| {
        assert_eq!(s.own_presence(), Some(PresenceSetting::Away))
    });
}

#[gpui::test]
async fn a_failed_profile_load_shows_retry_and_retry_loads_it(cx: &mut TestAppContext) {
    use domain::ProviderError;
    use domain::test_support::Op;
    let _dir = init(cx);
    let (view, provider, cx) = window(cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    provider.fail_next(Op::Profile, ProviderError::Other("offline".into()));
    session.update(cx, |s, cx| s.open_profile(uid("u9"), cx));
    cx.run_until_parked();
    assert_eq!(shown(&view, cx), None);
    session.read_with(cx, |s, _| assert!(s.profile_failed(&uid("u9"))));
    let panel = view
        .read_with(cx, |v, cx| v.profile_panel(cx).cloned())
        .unwrap();
    panel.update_in(cx, |p, w, cx| p.retry(w, cx));
    cx.run_until_parked();
    session.read_with(cx, |s, _| assert!(!s.profile_failed(&uid("u9"))));
    assert_eq!(shown(&view, cx).as_deref(), Some("Zed Zorro"));
}

fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|w, cx| w.draw(cx).clear(cx));
    }
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
async fn edit_profile_opens_the_editor_and_save_reaches_the_provider(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, provider, cx) = window(cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open_profile(uid("u1"), cx));
    cx.run_until_parked();
    click(cx, "profile-edit-profile");
    let editor = view
        .read_with(cx, |v, _| v.profile_editor().cloned())
        .expect("the editor opened");
    editor.update(cx, |e, cx| {
        e.set_text(components::EditorField::Title, "Staff engineer", cx)
    });
    click(cx, "profile-editor-save");
    // The save settled: the dialog closed.
    cx.run_until_parked();
    view.read_with(cx, |v, _| assert!(v.profile_editor().is_none()));
    assert!(
        provider.calls().iter().any(|c| matches!(
            c,
            Call::SetProfile(e) if e.title.as_deref() == Some("Staff engineer")
                && e.real_name.is_none()
        )),
        "{:?}",
        provider.calls()
    );
}

#[gpui::test]
async fn a_failed_save_keeps_the_editor_open(cx: &mut TestAppContext) {
    use domain::ProviderError;
    use domain::test_support::Op;
    let _dir = init(cx);
    let (view, provider, cx) = window(cx);
    let session = view.read_with(cx, |v, _| v.session().unwrap().clone());
    session.update(cx, |s, cx| s.open_profile(uid("u1"), cx));
    cx.run_until_parked();
    click(cx, "profile-edit-profile");
    let editor = view
        .read_with(cx, |v, _| v.profile_editor().cloned())
        .expect("the editor opened");
    editor.update(cx, |e, cx| {
        e.set_text(components::EditorField::Title, "Staff engineer", cx)
    });
    provider.fail_next(Op::SetProfile, ProviderError::Other("offline".into()));
    click(cx, "profile-editor-save");
    cx.run_until_parked();
    view.read_with(cx, |v, _| assert!(v.profile_editor().is_some()));
    assert!(cx.debug_bounds("profile-editor-save-failed").is_some());
    let edit = editor.read_with(cx, |e, cx| e.edit(cx));
    assert_eq!(edit.title.as_deref(), Some("Staff engineer"));
}

/// The status dialog closes on a press outside its box, and its "Clear after"
/// list hangs below that box: a press on a row picks it, and a press outside
/// closes the list first.
#[gpui::test]
async fn every_clear_after_row_keeps_the_status_dialog(cx: &mut TestAppContext) {
    use gpui::{Bounds, Modifiers, point, px, size};
    fn frames(cx: &mut gpui::VisualTestContext) {
        for _ in 0..2 {
            cx.update(|w, _| w.refresh());
            cx.run_until_parked();
        }
    }
    let _dir = init(cx);
    let (view, _p, cx) = window(cx);
    cx.simulate_resize(size(px(800.), px(480.)));
    let screen = Bounds::new(point(px(-200.), px(-200.)), size(px(1600.), px(1000.)));
    cx.update(|w, _| w.simulate_popup_room(Some(screen)));
    let mut lost = Vec::new();
    let mut lowest = px(0.);
    for ix in 0..7 {
        if view.read_with(cx, |v, _| v.status_dialog().is_none()) {
            view.update_in(cx, |v, w, cx| v.set_status_action(w, cx));
        }
        let dialog = view
            .read_with(cx, |v, _| v.status_dialog().cloned())
            .expect("dialog");
        dialog.update(cx, |d, cx| d.toggle_expiry_menu(cx));
        frames(cx);
        let row = cx
            .debug_bounds(format!("status-expiry-{ix}").leak())
            .expect("row");
        lowest = lowest.max(row.bottom());
        cx.simulate_click(row.center(), Modifiers::none());
        frames(cx);
        if view.read_with(cx, |v, _| v.status_dialog().is_none()) {
            lost.push((ix, row.center().y));
        } else {
            assert!(!dialog.read_with(cx, |d, _| d.expiry_menu_open()));
        }
    }
    assert!(lost.is_empty(), "the dialog closed on rows {lost:?}");
    assert!(lowest > px(480.), "the list ends at {lowest:?}");

    let dialog = view
        .read_with(cx, |v, _| v.status_dialog().cloned())
        .expect("dialog");
    dialog.update(cx, |d, cx| d.toggle_expiry_menu(cx));
    frames(cx);
    let outside = point(px(4.), px(470.));
    cx.simulate_click(outside, Modifiers::none());
    frames(cx);
    assert!(!dialog.read_with(cx, |d, _| d.expiry_menu_open()));
    view.read_with(cx, |v, _| assert!(v.status_dialog().is_some()));
    cx.simulate_click(outside, Modifiers::none());
    frames(cx);
    view.read_with(cx, |v, _| assert!(v.status_dialog().is_none()));
}
