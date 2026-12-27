//! Group messages and closing direct messages through the app: New message
//! offers "Message several people" when the service has group messages, the
//! people picker starts one, and a direct or group row can add people or be
//! closed.

use std::sync::Arc;

use components::{PickerDelegate as _, SidebarEvent, SwitchScope, SwitchTarget};
use domain::test_support::{Call, FakeFactory, FakeProvider, cid, conv, member, uid};
use domain::{Capabilities, ConversationKind};
use gpui::{Entity, TestAppContext, VisualTestContext};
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

fn fake(group: bool) -> Arc<FakeProvider> {
    let p = Arc::new(
        FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
            open_direct: true,
            group_direct: group,
            close_direct: group,
            ..Default::default()
        }),
    );
    p.add_conversation(conv("C1", "general"));
    let mut dm = conv("D1", "Ada Lovelace");
    dm.kind = ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    p.add_conversation(dm);
    p.add_member(member("u1", "Me"));
    p.add_member(member("u2", "Ada Lovelace"));
    p.add_member(member("u3", "Grace Hopper"));
    p.add_member(member("u4", "Alan Turing"));
    p
}

async fn start(
    cx: &mut TestAppContext,
    p: Arc<FakeProvider>,
) -> (Entity<RootView>, &mut VisualTestContext) {
    let mut registry = ProviderRegistry::new();
    registry.add(FakeFactory::default().with_provider(p));
    let store: Arc<dyn Store> = Arc::new(MemoryStore::default());
    let (view, cx) = cx.add_window_view(|window, cx| RootView::new(&registry, store, window, cx));
    cx.run_until_parked();
    (view, cx)
}

fn session(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Entity<WorkspaceSession> {
    view.read_with(cx, |v, _| v.session().unwrap().clone())
}

fn new_message(view: &Entity<RootView>, cx: &mut VisualTestContext) -> Vec<SwitchTarget> {
    let sidebar = view.read_with(cx, |v, _| v.sidebar().unwrap().clone());
    sidebar.update(cx, |_, cx| cx.emit(SidebarEvent::NewMessage));
    cx.run_until_parked();
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().expect("switcher"));
    cx.update(|_, cx| {
        let d = picker.read(cx).delegate();
        assert_eq!(d.scope(), SwitchScope::Compose);
        d.matches().iter().map(|i| i.target.clone()).collect()
    })
}

fn menu_labels(view: &Entity<RootView>, cx: &mut VisualTestContext, c: &str) -> Vec<String> {
    let sidebar = view.read_with(cx, |v, _| v.sidebar().unwrap().clone());
    sidebar.update(cx, |_, cx| {
        cx.emit(SidebarEvent::ContextMenu {
            conversation: cid(c),
            position: gpui::point(gpui::px(100.0), gpui::px(100.0)),
        })
    });
    cx.run_until_parked();
    for _ in 0..2 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    view.read_with(cx, |v, cx| {
        v.notify_menu()
            .expect("the menu is open")
            .read(cx)
            .extra_labels()
            .into_iter()
            .map(|l| l.to_string())
            .collect()
    })
}

fn click_menu(cx: &mut VisualTestContext, ix: usize) {
    let sel = format!("notify-extra-{ix}");
    let b = cx
        .debug_bounds(Box::leak(sel.into_boxed_str()))
        .expect("the entry is drawn");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
async fn new_message_offers_several_people_only_with_group_messages(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, fake(false)).await;
    let items = new_message(&view, cx);
    assert!(!items.contains(&SwitchTarget::NewGroup));
}

#[gpui::test]
async fn the_action_row_leads_new_message(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, fake(true)).await;
    let items = new_message(&view, cx);
    assert_eq!(items.first(), Some(&SwitchTarget::NewGroup));
    // The full switcher never has it.
    // The first press closes New message, the second opens the full switcher.
    view.update_in(cx, |v, window, cx| v.open_quick_switcher(window, cx));
    view.update_in(cx, |v, window, cx| v.open_quick_switcher(window, cx));
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    let all = cx.update(|_, cx| {
        picker
            .read(cx)
            .delegate()
            .matches()
            .iter()
            .any(|i| i.target == SwitchTarget::NewGroup)
    });
    assert!(!all);
}

#[gpui::test]
async fn picking_two_people_opens_a_group_with_the_composer_focused(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = fake(true);
    let (view, cx) = start(cx, p.clone()).await;
    new_message(&view, cx);
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    // The first person is highlighted; the action row sits above it.
    picker.update(cx, |p, cx| {
        p.select(0, cx);
        p.confirm(cx)
    });
    cx.run_until_parked();
    let d = view
        .read_with(cx, |v, _| v.invite_dialog().cloned())
        .expect("the people picker is open");
    // Nobody is offered twice, and not the signed-in user.
    let names: Vec<String> = d.read_with(cx, |d, _| {
        d.shown().iter().map(|r| r.name.to_string()).collect()
    });
    assert_eq!(names, ["Ada Lovelace", "Alan Turing", "Grace Hopper"]);
    d.update(cx, |d, cx| {
        d.toggle(&uid("u3"), cx);
        d.toggle(&uid("u4"), cx);
        d.submit(cx);
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.invite_dialog().is_none()));
    assert!(
        p.calls()
            .iter()
            .any(|c| matches!(c, Call::OpenGroup(u) if u.len() == 2 && u.contains(&uid("u3")) && u.contains(&uid("u4"))))
    );
    let s = session(&view, cx);
    let shown = s
        .read_with(cx, |s, _| s.selected().cloned())
        .expect("a group is open");
    s.read_with(cx, |s, _| {
        assert_eq!(
            s.state().conversations[&shown].kind,
            ConversationKind::Group
        )
    });
    let composer = view.read_with(cx, |v, cx| v.composer(cx).unwrap().clone());
    let focused = cx.update(|window, cx| {
        gpui::Focusable::focus_handle(composer.read(cx), cx).is_focused(window)
    });
    assert!(focused, "the composer has the keyboard");
}

#[gpui::test]
async fn one_picked_person_is_the_direct_message(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = fake(true);
    let (view, cx) = start(cx, p.clone()).await;
    new_message(&view, cx);
    let picker = view.read_with(cx, |v, _| v.quick_switcher().cloned().unwrap());
    // The first person is highlighted; the action row sits above it.
    picker.update(cx, |p, cx| {
        p.select(0, cx);
        p.confirm(cx)
    });
    cx.run_until_parked();
    let d = view
        .read_with(cx, |v, _| v.invite_dialog().cloned())
        .unwrap();
    d.update(cx, |d, cx| {
        d.toggle(&uid("u2"), cx);
        d.submit(cx);
    });
    cx.run_until_parked();
    assert!(!p.calls().iter().any(|c| matches!(c, Call::OpenGroup(_))));
    assert_eq!(
        session(&view, cx).read_with(cx, |s, _| s.selected().cloned()),
        Some(cid("D1"))
    );
}

#[gpui::test]
async fn the_menu_of_a_direct_message_adds_people_and_closes(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, fake(true)).await;
    let labels = menu_labels(&view, cx, "D1");
    assert!(labels.iter().any(|l| l == "Add people…"), "{labels:?}");
    assert!(
        labels.iter().any(|l| l == "Close conversation"),
        "{labels:?}"
    );
}

#[gpui::test]
async fn the_menu_of_a_channel_has_neither(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, fake(true)).await;
    let labels = menu_labels(&view, cx, "C1");
    assert!(!labels.iter().any(|l| l == "Add people…"), "{labels:?}");
    assert!(
        !labels.iter().any(|l| l == "Close conversation"),
        "{labels:?}"
    );
}

#[gpui::test]
async fn without_the_capabilities_the_direct_menu_has_neither(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let (view, cx) = start(cx, fake(false)).await;
    let labels = menu_labels(&view, cx, "D1");
    assert!(!labels.iter().any(|l| l == "Add people…"), "{labels:?}");
    assert!(
        !labels.iter().any(|l| l == "Close conversation"),
        "{labels:?}"
    );
}

#[gpui::test]
async fn adding_people_starts_a_group_with_the_peer(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = fake(true);
    let (view, cx) = start(cx, p.clone()).await;
    let labels = menu_labels(&view, cx, "D1");
    let ix = labels.iter().position(|l| l == "Add people…").unwrap();
    click_menu(cx, ix);
    let d = view
        .read_with(cx, |v, _| v.invite_dialog().cloned())
        .expect("the picker is open");
    // The peer is already in.
    let names: Vec<String> = d.read_with(cx, |d, _| {
        d.shown().iter().map(|r| r.name.to_string()).collect()
    });
    assert_eq!(names, ["Alan Turing", "Grace Hopper"]);
    d.update(cx, |d, cx| {
        d.toggle(&uid("u3"), cx);
        d.submit(cx);
    });
    cx.run_until_parked();
    assert!(
        p.calls()
            .iter()
            .any(|c| matches!(c, Call::OpenGroup(u) if u.len() == 2 && u.contains(&uid("u2")) && u.contains(&uid("u3"))))
    );
}

#[gpui::test]
async fn closing_the_shown_conversation_hides_it_and_moves_off(cx: &mut TestAppContext) {
    let _dir = init(cx);
    let p = fake(true);
    let (view, cx) = start(cx, p.clone()).await;
    let s = session(&view, cx);
    s.update(cx, |s, cx| s.open(cid("D1"), cx));
    cx.run_until_parked();
    let labels = menu_labels(&view, cx, "D1");
    let ix = labels
        .iter()
        .position(|l| l == "Close conversation")
        .unwrap();
    click_menu(cx, ix);
    assert!(
        p.calls()
            .iter()
            .any(|c| matches!(c, Call::CloseConversation(c) if *c == cid("D1")))
    );
    s.read_with(cx, |s, _| {
        assert!(!s.state().conversations[&cid("D1")].is_open);
        assert_ne!(s.selected(), Some(&cid("D1")));
    });
}
