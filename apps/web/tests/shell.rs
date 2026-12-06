//! The signed-in window: the address bar picks the conversation, the pane
//! follows the selection and tells the page when it changes.

use std::sync::Arc;

use domain::test_support::{FakeProvider, cid, conv, member, msg, uid};
use domain::{ChatProvider, ProviderEvent};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla_web::{Route, Shell, ShellEvent, WebSession};

fn shell(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext, Arc<FakeProvider>) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    p.add_messages(&cid("c1"), vec![msg("c1", "1.000001", "hello")]);
    let fake = Arc::new(p);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let session = cx.new(|cx| WebSession::start(provider, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let (shell, cx) = cx.add_window_view(|_, cx| Shell::new(session, "w1".into(), cx));
    (shell, cx, fake)
}

#[gpui::test]
fn nothing_is_open_until_the_address_names_a_conversation(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    shell.read_with(cx, |s, _| assert!(s.conversation().is_none()));
}

#[gpui::test]
fn the_address_opens_a_conversation(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    shell.read_with(cx, |s, _| assert_eq!(s.conversation(), Some(&cid("c1"))));
}

#[gpui::test]
fn another_workspace_in_the_address_is_ignored(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "other".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    shell.read_with(cx, |s, _| assert!(s.conversation().is_none()));
}

#[gpui::test]
fn picking_a_conversation_moves_the_address(cx: &mut TestAppContext) {
    let (shell, cx, _) = shell(cx);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&shell, move |_, ev: &ShellEvent, _| {
            log.lock().unwrap().push(ev.clone())
        })
        .detach();
    });
    let session = shell.read_with(cx, |s, _| s.session().clone());
    session.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(
        *seen.lock().unwrap(),
        [ShellEvent::Navigated(Route::Conversation {
            ws: "w1".into(),
            conv: "c1".into()
        })]
    );
}
