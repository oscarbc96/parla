//! The root's phases: sign-in, starting, the shell, a notice, and sign-out.

use std::sync::Arc;

use domain::ProviderError;
use gpui::{Entity, TestAppContext, VisualTestContext};
use native_web::{MemoryKeyValue, WebAccounts};
use parla_web::{BootConfig, Resume, Route, WebRoot};
use settings::WorkspaceKey;

use crate::support::{fake, flow, keep_account, starter};

fn root<'a>(
    cx: &'a mut TestAppContext,
    kv: &Arc<MemoryKeyValue>,
    start: Result<Arc<domain::test_support::FakeProvider>, ProviderError>,
) -> (Entity<WebRoot>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
        i18n::gpui::add_catalog(cx, native::catalog());
    });
    let config = BootConfig::from_page(
        Some("embedded"),
        "https://chat.example.com/app/",
        "https://chat.example.com",
    )
    .unwrap();
    let (flow, starter) = (flow(kv.clone()), starter(start));
    cx.add_window_view(|_, cx| WebRoot::new(config, flow, starter, cx))
}

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

#[gpui::test]
fn a_kept_account_opens_the_shell(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    let (root, cx) = root(cx, &kv, Ok(fake()));
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws()), cx));
    cx.run_until_parked();
    root.read_with(cx, |r, _| assert!(r.shell().is_some()));
}

#[gpui::test]
fn the_address_before_sign_in_opens_once_the_shell_is_up(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    let (root, cx) = root(cx, &kv, Ok(fake()));
    let route = Route::Conversation {
        ws: "w1".into(),
        conv: "c1".into(),
    };
    root.update(cx, |r, cx| r.set_route(route, cx));
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws()), cx));
    cx.run_until_parked();
    let shell = root.read_with(cx, |r, _| r.shell().cloned().unwrap());
    shell.read_with(cx, |s, _| {
        assert_eq!(s.conversation(), Some(&domain::test_support::cid("c1")))
    });
}

#[gpui::test]
fn an_ended_session_says_so(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    let (root, cx) = root(cx, &kv, Err(ProviderError::SessionExpired));
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws()), cx));
    cx.run_until_parked();
    root.read_with(cx, |r, _| assert_eq!(r.notice(), Some("session-ended")));
}

#[gpui::test]
fn a_refusal_from_the_server_says_so(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    let (root, cx) = root(cx, &kv, Ok(fake()));
    root.update(cx, |r, cx| r.resume(Resume::Denied, cx));
    root.read_with(cx, |r, _| assert_eq!(r.notice(), Some("sign-in-denied")));
}

#[gpui::test]
fn signing_out_forgets_the_account_and_returns_to_sign_in(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_account(&kv);
    let (root, cx) = root(cx, &kv, Ok(fake()));
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws()), cx));
    cx.run_until_parked();
    let shell = root.read_with(cx, |r, _| r.shell().cloned().unwrap());
    shell.update(cx, |_, cx| cx.emit(parla_web::ShellEvent::SignOut));
    cx.run_until_parked();
    root.read_with(cx, |r, _| assert!(r.shell().is_none()));
    assert!(WebAccounts::new(kv).list().is_empty());
}
