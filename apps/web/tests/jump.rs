//! Jumping to a message: the window around it, the way back to the live end
//! and message links that open in the app.

use std::sync::Arc;

use components::{Timeline, TimelineSource};
use domain::test_support::Op;
use domain::test_support::{FakeProvider, cid, conv, member, msg, uid};
use domain::{ChatProvider, MessageId, MessageTs, ProviderError, ProviderEvent};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla_web::{Route, Shell, WebSession};

fn mid(c: &str, ts: &str) -> MessageId {
    MessageId {
        conversation: cid(c),
        ts: MessageTs(ts.into()),
    }
}

/// 150 messages, so the newest page does not hold the first ones.
fn setup(cx: &mut TestAppContext) -> (Entity<Shell>, &mut VisualTestContext, Arc<FakeProvider>) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    p.add_messages(
        &cid("c1"),
        (1..=150)
            .map(|i| msg("c1", &format!("{i}.000001"), &format!("m{i}")))
            .collect(),
    );
    let fake = Arc::new(p);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let session = cx.new(|cx| WebSession::start(provider, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let (shell, cx) = cx.add_window_view(|w, cx| Shell::new(session, "w1".into(), w, cx));
    shell.update(cx, |s, cx| {
        s.set_app_url("https://chat.example.com/app/");
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    (shell, cx, fake)
}

fn session_of(shell: &Entity<Shell>, cx: &VisualTestContext) -> Entity<WebSession> {
    shell.read_with(cx, |s, _| s.session().clone())
}

fn held(s: &Entity<WebSession>, cx: &VisualTestContext) -> Vec<String> {
    s.read_with(cx, |s, _| {
        s.state()
            .windows
            .get(&cid("c1"))
            .map(|w| w.messages().iter().map(|m| m.text.to_string()).collect())
            .unwrap_or_default()
    })
}

#[gpui::test]
fn jumping_far_back_loads_the_window_around_the_message(cx: &mut TestAppContext) {
    let (shell, cx, _) = setup(cx);
    let s = session_of(&shell, cx);
    assert!(!held(&s, cx).contains(&"m10".to_owned()));
    s.update(cx, |s, cx| s.jump(mid("c1", "10.000001"), cx));
    cx.run_until_parked();
    assert!(held(&s, cx).contains(&"m10".to_owned()));
    s.read_with(cx, |s, _| {
        assert_eq!(TimelineSource::jump(s), Some(&mid("c1", "10.000001")));
        assert!(!s.state().windows[&cid("c1")].is_live(), "detached");
    });
}

#[gpui::test]
fn jump_to_latest_goes_back_to_the_live_end(cx: &mut TestAppContext) {
    let (shell, cx, _) = setup(cx);
    let s = session_of(&shell, cx);
    s.update(cx, |s, cx| s.jump(mid("c1", "10.000001"), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| s.jump_to_latest(cid("c1"), cx));
    cx.run_until_parked();
    assert!(held(&s, cx).contains(&"m150".to_owned()));
    s.read_with(cx, |s, _| {
        assert!(s.state().windows[&cid("c1")].is_live());
        assert_eq!(TimelineSource::jump(s), None);
    });
}

#[gpui::test]
fn a_message_route_opens_the_conversation_at_the_message(cx: &mut TestAppContext) {
    let (shell, cx, _) = setup(cx);
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Message {
                ws: "w1".into(),
                conv: "c2".into(),
                ts: "1.000001".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Message {
                ws: "w1".into(),
                conv: "c1".into(),
                ts: "10.000001".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    let s = session_of(&shell, cx);
    shell.read_with(cx, |sh, _| assert_eq!(sh.conversation(), Some(&cid("c1"))));
    assert!(held(&s, cx).contains(&"m10".to_owned()));
    s.read_with(cx, |s, _| {
        assert_eq!(TimelineSource::jump(s), Some(&mid("c1", "10.000001")))
    });
}

#[gpui::test]
fn the_timeline_is_detached_after_a_jump_and_leaves_it(cx: &mut TestAppContext) {
    let (shell, cx, _) = setup(cx);
    let s = session_of(&shell, cx);
    s.update(cx, |s, cx| s.jump(mid("c1", "10.000001"), cx));
    cx.run_until_parked();
    let t: Entity<Timeline<WebSession>> = shell.read_with(cx, |s, _| s.timeline().unwrap().clone());
    cx.read(|cx| assert!(t.read(cx).is_detached(cx)));
    assert_eq!(
        cx.read(|cx| t.read(cx).highlighted().cloned()),
        Some(mid("c1", "10.000001"))
    );
    t.update(cx, |t, cx| t.jump_to_latest(cx));
    cx.run_until_parked();
    cx.read(|cx| assert!(!t.read(cx).is_detached(cx)));
}

#[gpui::test]
fn a_link_to_this_app_opens_in_the_app(cx: &mut TestAppContext) {
    let (shell, cx, _) = setup(cx);
    let handled = shell.update(cx, |s, cx| {
        s.open_link("https://chat.example.com/app/#/w/w1/c/c1/m/10.000001", cx)
    });
    assert!(handled);
    cx.run_until_parked();
    let s = session_of(&shell, cx);
    assert!(held(&s, cx).contains(&"m10".to_owned()));
}

#[gpui::test]
fn other_links_are_left_to_the_browser(cx: &mut TestAppContext) {
    let (shell, cx, _) = setup(cx);
    for l in [
        "https://example.org/",
        "https://chat.example.com/app/#/w/other/c/c1/m/10.000001",
        "https://user:pw@chat.example.com/app/#/w/w1/c/c1",
        "https://chat.example.com/app/?x=1#/w/w1/c/c1",
        "https://chat.example.com/other/#/w/w1/c/c1",
        "HTTPS://CHAT.EXAMPLE.COM/app/#/w/w1/c/c1",
        "https://chat.example.com/app/#/w/w1/c/c1%2Fm%2F5",
        "https://chat.example.com/app/#/w/w1/c/nope",
        "https://chat.example.com/app/#/w/w1/c/nope/m/1.000001",
    ] {
        assert!(!shell.update(cx, |s, cx| s.open_link(l, cx)), "{l}");
    }
}

#[gpui::test]
fn a_link_to_an_unknown_conversation_leaves_the_open_one_open(cx: &mut TestAppContext) {
    let (shell, cx, _) = setup(cx);
    for l in [
        "https://chat.example.com/app/#/w/w1/c/nope",
        "https://chat.example.com/app/#/w/w1/c/c1%2Fm%2F5",
    ] {
        assert!(!shell.update(cx, |s, cx| s.open_link(l, cx)), "{l}");
        cx.run_until_parked();
        shell.read_with(cx, |sh, _| {
            assert_eq!(sh.conversation(), Some(&cid("c1")), "{l}");
        });
        assert!(!held(&session_of(&shell, cx), cx).is_empty(), "{l}");
    }
}

fn message_route(conv: &str, ts: &str) -> Route {
    Route::Message {
        ws: "w1".into(),
        conv: conv.into(),
        ts: ts.into(),
    }
}

fn texts_of(s: &Entity<WebSession>, cx: &VisualTestContext, c: &str) -> Vec<String> {
    s.read_with(cx, |s, _| {
        s.state()
            .windows
            .get(&cid(c))
            .map(|w| w.messages().iter().map(|m| m.text.to_string()).collect())
            .unwrap_or_default()
    })
}

fn add_c2(fake: &FakeProvider) {
    fake.add_messages(
        &cid("c2"),
        (1..=5)
            .map(|i| msg("c2", &format!("{i}.000001"), &format!("r{i}")))
            .collect(),
    );
}

fn assert_at_newest_of_c2(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    let s = session_of(shell, cx);
    shell.read_with(cx, |sh, _| assert_eq!(sh.conversation(), Some(&cid("c2"))));
    assert_eq!(
        texts_of(&s, cx, "c2").last().map(String::as_str),
        Some("r5")
    );
    s.read_with(cx, |s, _| {
        assert!(!s.loading(&cid("c2")));
        assert!(s.state().windows[&cid("c2")].is_live());
    });
}

#[gpui::test]
fn a_failed_jump_lands_on_the_newest_messages(cx: &mut TestAppContext) {
    let (shell, cx, fake) = setup(cx);
    add_c2(&fake);
    fake.fail_next(Op::History, ProviderError::Network("down".into()));
    shell.update(cx, |s, cx| {
        s.set_route(&message_route("c2", "3.000001"), cx)
    });
    cx.run_until_parked();
    assert_at_newest_of_c2(&shell, cx);
}

#[gpui::test]
fn a_jump_to_a_message_that_does_not_exist_lands_on_the_newest_messages(cx: &mut TestAppContext) {
    let (shell, cx, fake) = setup(cx);
    add_c2(&fake);
    shell.update(cx, |s, cx| {
        s.set_route(&message_route("c2", "999.000001"), cx)
    });
    cx.run_until_parked();
    assert_at_newest_of_c2(&shell, cx);
}

#[gpui::test]
fn a_jump_failure_with_a_window_keeps_it(cx: &mut TestAppContext) {
    let (shell, cx, fake) = setup(cx);
    let s = session_of(&shell, cx);
    let before = held(&s, cx);
    fake.fail_next(Op::History, ProviderError::Network("down".into()));
    s.update(cx, |s, cx| s.jump(mid("c1", "10.000001"), cx));
    cx.run_until_parked();
    assert_eq!(held(&s, cx), before);
}

#[gpui::test]
fn opening_at_a_message_is_the_opened_conversation_a_reconnect_refetches(cx: &mut TestAppContext) {
    let (shell, cx, fake) = setup(cx);
    add_c2(&fake);
    shell.update(cx, |s, cx| {
        s.set_route(&message_route("c2", "999.000001"), cx)
    });
    cx.run_until_parked();
    let s = session_of(&shell, cx);
    s.read_with(cx, |s, _| assert_eq!(s.state().opened, Some(cid("c2"))));
    fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    fake.add_messages(&cid("c2"), vec![msg("c2", "6.000001", "r6")]);
    fake.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(
        texts_of(&s, cx, "c2").last().map(String::as_str),
        Some("r6")
    );
}

fn navigations(
    shell: &Entity<Shell>,
    cx: &mut VisualTestContext,
) -> (
    std::rc::Rc<std::cell::RefCell<Vec<Route>>>,
    gpui::Subscription,
) {
    use parla_web::ShellEvent;
    let seen: std::rc::Rc<std::cell::RefCell<Vec<Route>>> = Default::default();
    let log = seen.clone();
    let sub = cx.update(|_, cx| {
        cx.subscribe(shell, move |_, ev: &ShellEvent, _| {
            if let ShellEvent::Navigated(r) = ev {
                log.borrow_mut().push(r.clone());
            }
        })
    });
    (seen, sub)
}

#[gpui::test]
fn the_address_goes_back_to_the_conversation_after_jump_to_latest(cx: &mut TestAppContext) {
    let (shell, cx, _) = setup(cx);
    let (seen, _sub) = navigations(&shell, cx);
    shell.update(cx, |s, cx| {
        s.set_route(&message_route("c1", "10.000001"), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        seen.borrow().last(),
        Some(&message_route("c1", "10.000001"))
    );
    let s = session_of(&shell, cx);
    s.update(cx, |s, cx| s.jump_to_latest(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(
        seen.borrow().last(),
        Some(&Route::Conversation {
            ws: "w1".into(),
            conv: "c1".into()
        })
    );
}

#[gpui::test]
fn the_plain_address_of_a_detached_conversation_returns_to_the_newest_messages(
    cx: &mut TestAppContext,
) {
    let (shell, cx, _) = setup(cx);
    shell.update(cx, |s, cx| {
        s.set_route(&message_route("c1", "10.000001"), cx)
    });
    cx.run_until_parked();
    let s = session_of(&shell, cx);
    s.read_with(cx, |s, _| assert!(!s.state().windows[&cid("c1")].is_live()));
    let (seen, _sub) = navigations(&shell, cx);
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
    s.read_with(cx, |s, _| assert!(s.state().windows[&cid("c1")].is_live()));
    assert!(held(&s, cx).contains(&"m150".to_owned()));
    assert!(
        seen.borrow()
            .iter()
            .all(|r| !matches!(r, Route::Message { .. })),
        "{:?}",
        seen.borrow()
    );
}

#[gpui::test]
fn the_address_bar_keeps_the_message(cx: &mut TestAppContext) {
    use parla_web::ShellEvent;
    use std::{cell::RefCell, rc::Rc};
    let (shell, cx, fake) = setup(cx);
    add_c2(&fake);
    let seen: Rc<RefCell<Vec<Route>>> = Rc::default();
    let log = seen.clone();
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&shell, move |_, ev: &ShellEvent, _| {
            if let ShellEvent::Navigated(r) = ev {
                log.borrow_mut().push(r.clone());
            }
        })
    });
    let route = Route::Message {
        ws: "w1".into(),
        conv: "c2".into(),
        ts: "1.000001".into(),
    };
    shell.update(cx, |s, cx| s.set_route(&route, cx));
    cx.run_until_parked();
    assert_eq!(seen.borrow().last(), Some(&route));
}

/// The timeline reached the bottom of the (detached) window of c1.
fn scrolled_to_bottom(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    let s = session_of(shell, cx);
    s.update(cx, |s, cx| {
        TimelineSource::focus(s, cid("c1"), true, true, cx)
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_bottom_of_a_detached_window_loads_the_next_page(cx: &mut TestAppContext) {
    let (shell, cx, _) = setup(cx);
    let s = session_of(&shell, cx);
    s.update(cx, |s, cx| s.jump(mid("c1", "10.000001"), cx));
    cx.run_until_parked();
    assert!(!held(&s, cx).contains(&"m60".to_owned()));
    scrolled_to_bottom(&shell, cx);
    assert!(held(&s, cx).contains(&"m60".to_owned()));
}

#[gpui::test]
fn a_failed_newer_page_leaves_the_window_and_allows_another_try(cx: &mut TestAppContext) {
    let (shell, cx, fake) = setup(cx);
    let s = session_of(&shell, cx);
    s.update(cx, |s, cx| s.jump(mid("c1", "10.000001"), cx));
    cx.run_until_parked();
    let before = held(&s, cx);
    fake.fail_next(Op::HistoryBetween, ProviderError::Network("down".into()));
    scrolled_to_bottom(&shell, cx);
    assert_eq!(held(&s, cx), before);
    s.read_with(cx, |s, _| {
        assert!(!s.state().windows[&cid("c1")].is_live());
    });
    // The next trigger may ask again.
    scrolled_to_bottom(&shell, cx);
    assert!(held(&s, cx).len() > before.len());
}

#[gpui::test]
fn a_bottom_out_of_reach_goes_back_to_the_newest_messages(cx: &mut TestAppContext) {
    let (shell, cx, fake) = setup(cx);
    fake.add_messages(
        &cid("c2"),
        (1..=60)
            .map(|i| msg("c2", &format!("{i}.000001"), &format!("r{i}")))
            .collect(),
    );
    shell.update(cx, |s, cx| {
        s.set_route(&message_route("c2", "10.000001"), cx)
    });
    cx.run_until_parked();
    let s = session_of(&shell, cx);
    s.read_with(cx, |s, _| assert!(!s.state().windows[&cid("c2")].is_live()));
    // More than the provider's paging reaches from the window's bottom.
    fake.add_messages(
        &cid("c2"),
        (61..=700)
            .map(|i| msg("c2", &format!("{i}.000001"), &format!("r{i}")))
            .collect(),
    );
    s.update(cx, |s, cx| {
        TimelineSource::focus(s, cid("c2"), true, true, cx)
    });
    cx.run_until_parked();
    s.read_with(cx, |s, _| {
        assert!(s.state().windows[&cid("c2")].is_live());
        assert_eq!(TimelineSource::jump(s), None);
    });
    assert_eq!(
        texts_of(&s, cx, "c2").last().map(String::as_str),
        Some("r700")
    );
}
