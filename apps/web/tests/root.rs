//! The root's phases: sign-in, starting, the shell, a notice, and sign-out.

use std::sync::Arc;

use domain::ProviderError;
use gpui::{Entity, TestAppContext, VisualTestContext};
use native_web::{MemoryKeyValue, WebAccounts};
use parla_web::{BootConfig, Resume, Route, WebRoot};
use settings::WorkspaceKey;

use crate::support::{
    fake, flow, has_pending, keep_account, keep_pending, mock_server, no_eraser, starter,
    starter_seq, wait_for,
};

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
    cx.add_window_view(|window, cx| WebRoot::new(config, flow, starter, no_eraser(), window, cx))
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

const DENIED: &str =
    "https://chat.example.com/app/callback/?error=access_denied&error_description=No.";

#[gpui::test]
fn a_refusal_that_carries_our_state_says_so(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_pending(&kv, "the-state", "http://127.0.0.1:9");
    let (root, cx) = root(cx, &kv, Ok(fake()));
    let url = format!("{DENIED}&state=the-state&iss=http%3A%2F%2F127.0.0.1%3A9");
    root.update(cx, |r, cx| r.resume(Resume::Denied(url), cx));
    cx.run_until_parked();
    root.read_with(cx, |r, _| assert_eq!(r.notice(), Some("sign-in-denied")));
    assert!(!has_pending(&kv), "the verifier is gone");
}

#[gpui::test]
fn a_refusal_that_is_not_ours_shows_nothing_and_burns_the_verifier(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_pending(&kv, "the-state", "http://127.0.0.1:9");
    let (root, cx) = root(cx, &kv, Ok(fake()));
    let url = format!("{DENIED}&state=forged&iss=http%3A%2F%2F127.0.0.1%3A9");
    root.update(cx, |r, cx| r.resume(Resume::Denied(url), cx));
    cx.run_until_parked();
    root.read_with(cx, |r, _| {
        assert_eq!(r.notice(), None);
        assert!(!r.is_starting());
    });
    assert!(!has_pending(&kv));
}

#[test]
fn a_kept_session_wins_over_an_unverified_refusal() {
    let denied = parla_web::Callback::parse("error=access_denied&state=x");
    let kept = vec!["w1".to_string(), "w2".to_string()];
    let url = "https://chat.example.com/app/callback/";
    // Nothing kept: the refusal goes to be checked.
    assert!(matches!(
        Resume::from_boot(denied.clone(), url, &[], &Route::Home),
        Resume::Denied(_)
    ));
    assert_eq!(
        Resume::from_boot(denied, url, &kept, &Route::Home),
        Resume::Kept(WorkspaceKey::new("native", "w1"))
    );
}

#[test]
fn the_address_picks_which_kept_workspace_resumes() {
    let kept = vec!["w1".to_string(), "w2".to_string()];
    let url = "https://chat.example.com/app/callback/";
    let r = |route: Route| Resume::from_boot(None, url, &kept, &route);
    let key = |id: &str| Resume::Kept(WorkspaceKey::new("native", id));
    assert_eq!(r(Route::Workspace { ws: "w2".into() }), key("w2"));
    assert_eq!(
        r(Route::Conversation {
            ws: "w2".into(),
            conv: "c".into()
        }),
        key("w2")
    );
    assert_eq!(r(Route::Workspace { ws: "gone".into() }), key("w1"));
    assert_eq!(r(Route::Home), key("w1"));
    assert_eq!(
        Resume::from_boot(None, url, &[], &Route::Home),
        Resume::SignIn
    );
    let code = parla_web::Callback::parse("code=c&state=s");
    assert!(matches!(
        Resume::from_boot(code, url, &kept, &Route::Home),
        Resume::Callback(u, Some(_)) if u.starts_with(url) && u.contains("code=c")
    ));
}

#[gpui::test]
fn an_answer_without_a_sign_in_of_ours_says_it_did_not_finish(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    let (root, cx) = root(cx, &kv, Ok(fake()));
    let url = "https://chat.example.com/app/callback/?code=the-code&state=s".to_string();
    root.update(cx, |r, cx| r.resume(Resume::Callback(url, None), cx));
    assert!(root.read_with(cx, |r, _| r.is_starting()));
    cx.run_until_parked();
    root.read_with(cx, |r, _| assert_eq!(r.notice(), Some("sign-in-failed")));
}

#[gpui::test]
fn a_good_answer_signs_in_keeps_the_account_and_opens_the_shell(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _in = rt.enter();
    let server = rt.block_on(mock_server());
    let kv = Arc::new(MemoryKeyValue::default());
    keep_pending(&kv, "the-state", &server.uri());
    let (root, cx) = root(cx, &kv, Ok(fake()));
    let iss = server.uri().replace(':', "%3A").replace('/', "%2F");
    let url =
        format!("https://chat.example.com/app/callback/?code=the-code&state=the-state&iss={iss}");
    root.update(cx, |r, cx| r.resume(Resume::Callback(url, None), cx));
    wait_for(cx, |cx| root.read_with(cx, |r, _| r.shell().is_some()));
    assert_eq!(WebAccounts::new(kv.clone()).list().len(), 1);
    assert!(!has_pending(&kv));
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

#[gpui::test]
fn an_ended_session_drops_the_account_and_its_tokens(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_account(&kv);
    kv_secret(&kv);
    let (root, cx) = root(cx, &kv, Err(ProviderError::SessionExpired));
    root.update(cx, |r, cx| {
        r.resume(Resume::Kept(WorkspaceKey::new("native", "w1")), cx)
    });
    cx.run_until_parked();
    root.read_with(cx, |r, _| assert_eq!(r.notice(), Some("session-ended")));
    assert!(WebAccounts::new(kv.clone()).list().is_empty());
    assert!(!native_web::KeyValue::get(&*kv, "parla.native.secret.native.w1").is_some());
}

#[gpui::test]
fn a_network_failure_keeps_the_session_and_offers_a_retry(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_account(&kv);
    kv_secret(&kv);
    let ws = WorkspaceKey::new("native", "w1");
    let (flow, starter) = (
        flow(kv.clone()),
        starter_seq(vec![Err(ProviderError::Network("down".into())), Ok(fake())]),
    );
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
    let (root, cx) = cx
        .add_window_view(|window, cx| WebRoot::new(config, flow, starter, no_eraser(), window, cx));
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws), cx));
    cx.run_until_parked();
    root.read_with(cx, |r, _| {
        assert_eq!(r.notice(), Some("start-failed"));
        assert!(r.can_retry());
    });
    assert_eq!(
        WebAccounts::new(kv.clone()).list().len(),
        1,
        "still signed in"
    );
    assert!(native_web::KeyValue::get(&*kv, "parla.native.secret.native.w1").is_some());
    root.update(cx, |r, cx| r.retry(cx));
    cx.run_until_parked();
    root.read_with(cx, |r, _| assert!(r.shell().is_some()));
}

#[gpui::test]
fn signing_out_works_when_the_server_cannot_revoke(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _in = rt.enter();
    let kv = Arc::new(MemoryKeyValue::default());
    // The issuer's revocation endpoint is a closed port.
    native_web::WebAccounts::new(kv.clone())
        .upsert(native_web::WebAccount {
            workspace: "w1".into(),
            name: "Acme".into(),
            address: "https://chat.example.com".into(),
            user_id: "u1".into(),
            revocation_endpoint: Some("http://127.0.0.1:9/oauth/revoke".into()),
            client_id: None,
        })
        .unwrap();
    kv_secret(&kv);
    let (root, cx) = root(cx, &kv, Ok(fake()));
    root.update(cx, |r, cx| {
        r.resume(Resume::Kept(WorkspaceKey::new("native", "w1")), cx)
    });
    cx.run_until_parked();
    let shell = root.read_with(cx, |r, _| r.shell().cloned().unwrap());
    shell.update(cx, |_, cx| cx.emit(parla_web::ShellEvent::SignOut));
    wait_for(cx, |cx| {
        root.read_with(cx, |r, _| r.shell().is_none() && !r.is_starting())
    });
    assert!(WebAccounts::new(kv.clone()).list().is_empty());
    assert!(native_web::KeyValue::get(&*kv, "parla.native.secret.native.w1").is_none());
}

#[gpui::test]
fn the_providers_encoder_reaches_the_composer(cx: &mut TestAppContext) {
    struct Bracket;
    impl domain::ContentEncoder for Bracket {
        fn encode(&self, t: &domain::ComposedText) -> String {
            format!("[{}]", t.text)
        }
    }
    let kv = Arc::new(MemoryKeyValue::default());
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
    let starter: parla_web::Starter = std::rc::Rc::new(|_, _| {
        gpui::Task::ready(Ok(parla_web::Started {
            provider: fake(),
            encoder: Arc::new(Bracket),
            parser: Arc::new(domain::PlainParser),
            port: None,
            store: Arc::new(store::MemoryStore::default()),
            durable: true,
        }))
    });
    let (root, cx) = cx.add_window_view(|window, cx| {
        WebRoot::new(config, flow(kv), starter, no_eraser(), window, cx)
    });
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws()), cx));
    cx.run_until_parked();
    let shell = root.read_with(cx, |r, _| r.shell().cloned().unwrap());
    let session = shell.read_with(cx, |s, _| s.session().clone());
    session.read_with(cx, |s, _| {
        assert_eq!(
            components::ComposerSource::encode(s, &domain::ComposedText::plain("hi")),
            "[hi]"
        );
    });
}

/// A refresh token kept for `w1`, as the tab stores it.
fn kv_secret(kv: &Arc<MemoryKeyValue>) {
    native_web::KeyValue::set(
        &**kv,
        "parla.native.secret.native.w1",
        &serde_json::json!({"v": 1, "access": "", "refresh": "r".repeat(32)}).to_string(),
    )
    .unwrap();
}

#[gpui::test]
fn a_forged_answer_in_a_tab_with_a_kept_session_resumes_the_session(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_account(&kv);
    let (root, cx) = root(cx, &kv, Ok(fake()));
    let url = "https://chat.example.com/app/callback/?code=x&state=forged".to_string();
    root.update(cx, |r, cx| r.resume(Resume::Callback(url, Some(ws())), cx));
    cx.run_until_parked();
    root.read_with(cx, |r, _| {
        assert!(r.shell().is_some(), "{:?}", r.notice());
    });
    assert_eq!(WebAccounts::new(kv).list().len(), 1);
}

#[gpui::test]
fn a_session_that_ends_while_running_drops_the_account_and_its_tokens(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_account(&kv);
    kv_secret(&kv);
    let p = fake();
    p.push_event(domain::ProviderEvent::SessionExpired);
    let (root, cx) = root(cx, &kv, Ok(p));
    root.update(cx, |r, cx| {
        r.resume(Resume::Kept(WorkspaceKey::new("native", "w1")), cx)
    });
    cx.run_until_parked();
    root.read_with(cx, |r, _| {
        assert!(r.shell().is_none());
        assert_eq!(r.notice(), Some("session-ended"));
    });
    assert!(WebAccounts::new(kv.clone()).list().is_empty());
    assert!(native_web::KeyValue::get(&*kv, "parla.native.secret.native.w1").is_none());
}

#[gpui::test]
fn an_address_naming_another_workspace_is_rewritten_to_the_resumed_one(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    let (root, cx) = root(cx, &kv, Ok(fake()));
    let other = Route::Conversation {
        ws: "elsewhere".into(),
        conv: "c9".into(),
    };
    root.update(cx, |r, cx| r.set_route(other, cx));
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws()), cx));
    cx.run_until_parked();
    root.read_with(cx, |r, _| {
        assert_eq!(r.route(), &Route::Workspace { ws: "w1".into() })
    });
}

#[gpui::test]
fn the_root_has_exactly_one_main_in_every_phase(cx: &mut TestAppContext) {
    // The test platform builds no accessibility tree (`TestAppContext` turns
    // accessibility off), so this checks the landmark roles the root hands
    // each phase and that the wrapper is drawn only where the root owns the
    // main landmark.
    let mains = |roles: &[gpui::Role]| roles.iter().filter(|r| **r == gpui::Role::Main).count();
    let kv = Arc::new(MemoryKeyValue::default());
    let (root, cx) = root(cx, &kv, Ok(fake()));
    // Sign-in.
    cx.run_until_parked();
    let roles = root.read_with(cx, |r, cx| r.landmarks(cx));
    assert_eq!(roles, [gpui::Role::Main]);
    assert!(cx.debug_bounds("landmark-phase-main").is_some());
    // Starting.
    root.update(cx, |r, cx| r.resume(Resume::Kept(ws()), cx));
    root.read_with(cx, |r, cx| {
        assert!(r.is_starting());
        assert_eq!(mains(&r.landmarks(cx)), 1);
    });
    // The shell draws its own main and the root adds none.
    cx.run_until_parked();
    let roles = root.read_with(cx, |r, cx| r.landmarks(cx));
    assert_eq!(roles, [gpui::Role::Navigation, gpui::Role::Main]);
    assert!(cx.debug_bounds("landmark-phase-main").is_none());
    assert!(cx.debug_bounds("landmark-main").is_some());
}

#[gpui::test]
fn a_notice_is_the_main_landmark(cx: &mut TestAppContext) {
    let kv = Arc::new(MemoryKeyValue::default());
    keep_account(&kv);
    kv_secret(&kv);
    let (root, cx) = root(cx, &kv, Err(ProviderError::SessionExpired));
    root.update(cx, |r, cx| {
        r.resume(Resume::Kept(WorkspaceKey::new("native", "w1")), cx)
    });
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        assert!(r.notice().is_some());
        assert_eq!(r.landmarks(cx), [gpui::Role::Main]);
    });
    assert!(cx.debug_bounds("landmark-phase-main").is_some());
}
