//! Controls of the shared screens in the browser: each one acts, or is not
//! drawn and not in the accessibility tree.

use std::sync::Arc;

use components::{SidebarSource, TimelineSource};
use domain::test_support::{FakeProvider, cid, conv, member, msg, uid};
use domain::{Capabilities, ChatProvider, ConversationKind, ProviderEvent};
use gpui::{AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use parla_web::{Route, Shell, WebSession};
use store::{MemoryStore, Store};

use crate::support::a11y_nodes;

/// Two channels (c1 is open), one person without a direct message and more
/// direct messages than the collapsed section shows.
fn fake() -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
        open_direct: true,
        ..Capabilities::default()
    });
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u99", "Zoe"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    for i in 0..domain::DIRECT_MESSAGES_SHOWN + 2 {
        let user = format!("u{}", i + 2);
        p.add_member(member(&user, &format!("Person {i:02}")));
        let mut dm = conv(&format!("d{i}"), "");
        dm.kind = ConversationKind::Direct;
        dm.peer = Some(uid(&user));
        p.add_conversation(dm);
    }
    p.add_messages(&cid("c1"), vec![msg("c1", "1.000001", "hello")]);
    Arc::new(p)
}

fn session(
    cx: &mut TestAppContext,
    fake: &Arc<FakeProvider>,
    store: &Arc<MemoryStore>,
) -> Entity<WebSession> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p: Arc<dyn ChatProvider> = fake.clone();
    let st: Arc<dyn Store> = store.clone();
    let s = cx.new(|cx| WebSession::start_with_store(p, None, st, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    s
}

fn shell(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext) {
    let s = session(cx, &fake(), &Arc::new(MemoryStore::default()));
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, "w1".into(), window, cx));
    // After the window exists, so the shell builds the conversation pane.
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    draw(cx);
    (shell, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| w.draw(cx).clear(cx));
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not drawn"));
    cx.simulate_click(b.center(), Modifiers::none());
    draw(cx);
}

fn hover(cx: &mut VisualTestContext, selector: &'static str) {
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not drawn"));
    cx.simulate_mouse_move(b.center(), None, Modifiers::none());
    // Let the message bar's rest delay and any hover fade finish.
    cx.executor()
        .advance_clock(themes::metrics::DURATION_FAST * 2);
    draw(cx);
}

fn row_count(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> usize {
    let s = shell.read_with(cx, |s, _| s.session().clone());
    s.read_with(cx, |s, cx| s.rows(cx).len())
}

fn switched_to(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Vec<String> {
    let picker = shell
        .read_with(cx, |s, _| s.switcher().cloned())
        .expect("the switcher is open");
    picker.read_with(cx, |p, _| {
        use components::PickerDelegate as _;
        p.delegate()
            .matches()
            .iter()
            .map(|i| i.label.to_string())
            .collect()
    })
}

#[gpui::test]
fn a_section_header_collapses_its_rows(cx: &mut TestAppContext) {
    let (_shell, cx) = shell(cx);
    assert!(cx.debug_bounds("sidebar-row-c2").is_some());
    click(cx, "sidebar-section-channels");
    assert!(cx.debug_bounds("sidebar-row-c2").is_none(), "collapsed");
    click(cx, "sidebar-section-channels");
    assert!(cx.debug_bounds("sidebar-row-c2").is_some(), "expanded");
}

#[gpui::test]
fn a_collapsed_section_stays_collapsed_in_the_next_session(cx: &mut TestAppContext) {
    let fake = fake();
    let store = Arc::new(MemoryStore::default());
    let first = session(cx, &fake, &store);
    let open = first.read_with(cx, |s, cx| s.rows(cx).len());
    first.update(cx, |s, cx| {
        s.toggle_section(components::SidebarSection::Channels, cx)
    });
    cx.run_until_parked();
    let folded = first.read_with(cx, |s, cx| s.rows(cx).len());
    assert!(folded < open, "{folded} < {open}");
    let next = session(cx, &fake, &store);
    assert_eq!(next.read_with(cx, |s, cx| s.rows(cx).len()), folded);
}

#[gpui::test]
fn show_more_lists_the_rest_of_the_direct_messages(cx: &mut TestAppContext) {
    let (shell, cx) = shell(cx);
    let before = row_count(&shell, cx);
    click(cx, "sidebar-show-more");
    assert_eq!(row_count(&shell, cx), before + 2);
}

#[gpui::test]
fn mark_unread_marks_the_conversation_unread(cx: &mut TestAppContext) {
    let (shell, cx) = shell(cx);
    let s = shell.read_with(cx, |s, _| s.session().clone());
    assert!(!s.read_with(cx, |s, _| s.state().conversations[&cid("c1")].unread));
    hover(cx, "timeline-row-1.000001");
    click(cx, "message-more");
    click(cx, "message-action-MarkUnread");
    assert!(s.read_with(cx, |s, _| s.state().conversations[&cid("c1")].unread));
}

#[gpui::test]
fn a_channel_link_opens_the_channel(cx: &mut TestAppContext) {
    let (shell, cx) = shell(cx);
    let s = shell.read_with(cx, |s, _| s.session().clone());
    s.update(cx, |s, cx| s.open_conversation(cid("c2"), cx));
    draw(cx);
    shell.read_with(cx, |s, _| assert_eq!(s.conversation(), Some(&cid("c2"))));
}

#[gpui::test]
fn open_in_new_window_is_not_offered(cx: &mut TestAppContext) {
    let (_shell, cx) = shell(cx);
    hover(cx, "timeline-row-1.000001");
    click(cx, "message-more");
    assert!(cx.debug_bounds("message-action-MarkUnread").is_some());
    assert!(cx.debug_bounds("message-action-OpenInNewWindow").is_none());
    let nodes = a11y_nodes(cx);
    assert!(
        !nodes.iter().any(|(_, label)| label.contains("new window")),
        "{nodes:?}"
    );
}

#[gpui::test]
fn new_message_opens_the_switcher(cx: &mut TestAppContext) {
    let (shell, cx) = shell(cx);
    click(cx, "sidebar-new-message");
    let items = switched_to(&shell, cx);
    assert!(items.iter().any(|i| i == "general"), "{items:?}");
    assert!(items.iter().any(|i| i == "Zoe"), "{items:?}");
}

#[gpui::test]
fn the_channels_plus_opens_the_switcher_on_channels(cx: &mut TestAppContext) {
    let (shell, cx) = shell(cx);
    hover(cx, "sidebar-section-channels");
    click(cx, "sidebar-add-channels");
    let items = switched_to(&shell, cx);
    assert!(items.iter().any(|i| i == "random"), "{items:?}");
    assert!(!items.iter().any(|i| i == "Zoe"), "{items:?}");
}

#[gpui::test]
fn the_direct_messages_plus_opens_the_switcher_on_people(cx: &mut TestAppContext) {
    let (shell, cx) = shell(cx);
    hover(cx, "sidebar-section-direct_messages");
    click(cx, "sidebar-add-direct_messages");
    let items = switched_to(&shell, cx);
    assert!(items.iter().any(|i| i == "Zoe"), "{items:?}");
    assert!(!items.iter().any(|i| i == "general"), "{items:?}");
}

#[gpui::test]
fn the_workspace_name_is_not_a_menu_button(cx: &mut TestAppContext) {
    let (shell, cx) = shell(cx);
    let s = shell.read_with(cx, |s, _| s.session().clone());
    let name = s
        .read_with(cx, |s, cx| s.workspace_name(cx))
        .expect("a name")
        .to_string();
    assert!(cx.debug_bounds("sidebar-workspace-name").is_some());
    let nodes = a11y_nodes(cx);
    assert!(
        !nodes.iter().any(|(r, l)| r == "Button" && *l == name),
        "{nodes:?}"
    );
}

#[gpui::test]
fn a_conversation_row_has_no_menu(cx: &mut TestAppContext) {
    let (shell, cx) = shell(cx);
    let s = shell.read_with(cx, |s, _| s.session().clone());
    assert!(!s.read_with(cx, |s, _| s.row_menu()));
    // A right click draws nothing and opens nothing.
    let b = cx.debug_bounds("sidebar-row-c2").expect("the row");
    cx.simulate_mouse_down(b.center(), MouseButton::Right, Modifiers::none());
    draw(cx);
    shell.read_with(cx, |s, _| assert_eq!(s.conversation(), Some(&cid("c1"))));
}

#[gpui::test]
fn group_mentions_are_not_links(cx: &mut TestAppContext) {
    let (shell, cx) = shell(cx);
    let s = shell.read_with(cx, |s, _| s.session().clone());
    assert!(!s.read_with(cx, |s, _| s.opens_user_groups()));
}

#[gpui::test]
fn user_mentions_are_not_links(cx: &mut TestAppContext) {
    let (shell, cx) = shell(cx);
    let s = shell.read_with(cx, |s, _| s.session().clone());
    assert!(!s.read_with(cx, |s, _| s.opens_profiles()));
}
