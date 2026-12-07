//! Huddles and rings in the session: the ring banner, the huddle bar and the
//! call bar, driven through a fake `CallPort`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use domain::test_support::{Call, FakeProvider, cid, conv, member, msg, uid};
use domain::{
    Capabilities, ChatProvider, ConversationKind, Huddle, HuddleId, ProviderEvent, RelayCallJoin,
};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla_web::{CallPort, CallReport, CallReporter, CallState, Shell, WebSession};

#[derive(Default)]
struct FakePort {
    joins: RefCell<Vec<(String, RelayCallJoin)>>,
    leaves: RefCell<Vec<String>>,
    reporter: RefCell<Option<CallReporter>>,
}

impl CallPort for FakePort {
    fn bind(&self, reporter: CallReporter) {
        *self.reporter.borrow_mut() = Some(reporter);
    }
    fn join(&self, conversation: &domain::ConversationId, join: RelayCallJoin) {
        self.joins
            .borrow_mut()
            .push((conversation.0.to_string(), join));
    }
    fn leave(&self, conversation: &domain::ConversationId) {
        self.leaves.borrow_mut().push(conversation.0.to_string());
    }
    fn set_mic(&self, _: bool) {}
    fn set_camera(&self, _: bool) {}
}

fn huddle(c: &str) -> Huddle {
    Huddle {
        id: HuddleId("h1".into()),
        conversation: cid(c),
        participants: vec![uid("u2")].into(),
        started: 0,
        created_by: Some(uid("u2")),
        is_dm: c.starts_with('d'),
        webinar: None,
    }
}

fn fake(with_caps: bool) -> Arc<FakeProvider> {
    let mut p = FakeProvider::new("w1", uid("u1"));
    if with_caps {
        p = p.with_capabilities(Capabilities {
            huddles: true,
            relay_calls: true,
            call_e2ee: true,
            ..Capabilities::default()
        });
    }
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Ben"));
    p.add_conversation(conv("c1", "general"));
    let mut d = conv("d1", "Ben");
    d.kind = ConversationKind::Direct;
    d.peer = Some(uid("u2"));
    p.add_conversation(d);
    p.add_messages(&cid("c1"), vec![msg("c1", "1.000001", "hello")]);
    Arc::new(p)
}

struct Rig {
    shell: Entity<Shell>,
    session: Entity<WebSession>,
    fake: Arc<FakeProvider>,
    port: Rc<FakePort>,
}

fn rig(cx: &mut TestAppContext, with_port: bool) -> (Rig, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let fake = fake(with_port);
    let port = Rc::new(FakePort::default());
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let p: Option<Rc<dyn CallPort>> = with_port.then(|| port.clone() as Rc<dyn CallPort>);
    let session = cx.new(|cx| WebSession::start_with_port(provider, p, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let s = session.clone();
    let (shell, cx) = cx.add_window_view(|_, cx| Shell::new(s, "w1".into(), cx));
    (
        Rig {
            shell,
            session,
            fake,
            port,
        },
        cx,
    )
}

fn ring(rig: &Rig, cx: &mut VisualTestContext) {
    rig.fake
        .push_event(ProviderEvent::HuddleUpdated(huddle("d1")));
    rig.fake.push_event(ProviderEvent::HuddleRing {
        conversation: cid("d1"),
        huddle: HuddleId("h1".into()),
        from: uid("u2"),
    });
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    cx.run_until_parked();
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"));
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn a_ring_shows_and_decline_stops_it(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    assert!(cx.debug_bounds("ring-banner").is_none());
    ring(&rig, cx);
    assert!(cx.debug_bounds("ring-banner").is_some());
    rig.session.read_with(cx, |s, _| {
        assert!(matches!(s.call_state(), CallState::Ringing { .. }))
    });
    click(cx, "ring-decline");
    assert!(cx.debug_bounds("ring-banner").is_none());
    rig.session
        .read_with(cx, |s, _| assert_eq!(s.call_state(), CallState::Idle));
    assert!(
        rig.fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::DeclineHuddle { .. }))
    );
    assert!(rig.port.joins.borrow().is_empty());
}

#[gpui::test]
fn join_asks_the_provider_and_hands_the_join_to_the_port(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    ring(&rig, cx);
    click(cx, "ring-join");
    assert!(
        rig.fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::RelayCallJoin(k) if *k == cid("d1")))
    );
    let joins = rig.port.joins.borrow();
    assert_eq!(joins.len(), 1);
    assert_eq!(joins[0].0, "d1");
    assert_eq!(joins[0].1.call_id.as_ref(), "call-d1");
    drop(joins);
    rig.session.read_with(cx, |s, _| {
        assert!(matches!(s.call_state(), CallState::Joining { .. }))
    });
    // The port reports the call is up.
    let r = rig.port.reporter.borrow().clone().expect("bound");
    cx.update(|_, cx| r.report(CallReport::Connected, cx));
    cx.run_until_parked();
    rig.session.read_with(cx, |s, _| {
        assert!(matches!(s.call_state(), CallState::InCall { .. }))
    });
    assert!(rig.shell.read_with(cx, |s, _| s.call_bar().is_some()));
}

#[gpui::test]
fn leave_tells_port_and_provider(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    ring(&rig, cx);
    click(cx, "ring-join");
    let r = rig.port.reporter.borrow().clone().expect("bound");
    cx.update(|_, cx| r.report(CallReport::Connected, cx));
    cx.run_until_parked();
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    assert_eq!(*rig.port.leaves.borrow(), vec!["d1".to_string()]);
    assert!(
        rig.fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::LeaveHuddle(k) if *k == cid("d1")))
    );
    rig.session
        .read_with(cx, |s, _| assert_eq!(s.call_state(), CallState::Idle));
    assert!(rig.shell.read_with(cx, |s, _| s.call_bar().is_none()));
}

#[gpui::test]
fn no_timer_while_idle(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    let armed = |rig: &Rig, cx: &mut VisualTestContext| {
        rig.session.read_with(cx, |s, _| s.ring_timer_armed())
    };
    let bar = |rig: &Rig, cx: &mut VisualTestContext| {
        rig.shell
            .read_with(cx, |s, cx| s.call_bar().map(|b| b.read(cx).timer_armed()))
    };
    // Idle: no ring timer and no call bar.
    assert!(!armed(&rig, cx));
    assert_eq!(bar(&rig, cx), None);
    // Ringing: one one-shot for the ring, no call bar.
    ring(&rig, cx);
    assert!(armed(&rig, cx));
    assert_eq!(bar(&rig, cx), None);
    // Declined: both gone again.
    click(cx, "ring-decline");
    assert!(!armed(&rig, cx));
    assert_eq!(bar(&rig, cx), None);
    // In a call: the bar counts seconds.
    rig.fake
        .push_event(ProviderEvent::HuddleUpdated(huddle("c1")));
    cx.run_until_parked();
    rig.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    cx.run_until_parked();
    let r = rig.port.reporter.borrow().clone().expect("bound");
    cx.update(|_, cx| r.report(CallReport::Connected, cx));
    cx.run_until_parked();
    cx.update(|_, _| {});
    assert_eq!(bar(&rig, cx), Some(true));
    // Left: nothing runs.
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    assert!(!armed(&rig, cx));
    assert_eq!(bar(&rig, cx), None);
}

#[gpui::test]
fn without_a_port_call_capabilities_stay_off(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, false);
    rig.session.read_with(cx, |s, _| {
        let c = &s.state().caps;
        assert!(!c.huddles && !c.relay_calls && !c.call_e2ee && !c.call_surface);
    });
    ring(&rig, cx);
    assert!(cx.debug_bounds("ring-banner").is_none());
    rig.session
        .read_with(cx, |s, _| assert_eq!(s.call_state(), CallState::Idle));
}

#[gpui::test]
fn with_a_port_the_call_capabilities_are_on_but_not_the_surface(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    rig.session.read_with(cx, |s, _| {
        let c = &s.state().caps;
        assert!(c.huddles && c.relay_calls && c.call_e2ee && !c.call_surface);
    });
}

#[gpui::test]
fn an_unanswered_ring_times_out(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    ring(&rig, cx);
    assert!(rig.session.read_with(cx, |s, _| s.ring_timer_armed()));
    cx.executor()
        .advance_clock(domain::RING_TIMEOUT + std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert!(cx.debug_bounds("ring-banner").is_none());
    assert!(!rig.session.read_with(cx, |s, _| s.ring_timer_armed()));
}
