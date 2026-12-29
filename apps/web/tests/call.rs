//! LiveCalls and rings in the session: the ring banner, the live_call bar and the
//! call bar, driven through a fake `CallPort`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use domain::test_support::{Call, FakeProvider, cid, conv, member, msg, uid};
use domain::{
    Capabilities, ChatProvider, ConversationKind, LiveCall, LiveCallId, ProviderEvent,
    RelayCallJoin,
};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla_web::{
    CallId, CallPort, CallReport, CallReporter, CallState, GuestLink, Route, Shell, StageRect,
    VideoTile, WebSession,
};

/// One recorded `describe` call of the fake port.
type Described = (String, Vec<(String, String)>);

#[derive(Default)]
struct FakePort {
    joins: RefCell<Vec<(String, RelayCallJoin, CallId)>>,
    leaves: RefCell<Vec<String>>,
    mics: RefCell<Vec<bool>>,
    cameras: RefCell<Vec<bool>>,
    roles: RefCell<Vec<domain::CallRole>>,
    reporter: RefCell<Option<CallReporter>>,
    stages: RefCell<Vec<Option<StageRect>>>,
    described: RefCell<Vec<Described>>,
}

impl CallPort for FakePort {
    fn bind(&self, reporter: CallReporter) {
        *self.reporter.borrow_mut() = Some(reporter);
    }
    fn join(&self, conversation: &domain::ConversationId, join: RelayCallJoin, call: CallId) {
        self.joins
            .borrow_mut()
            .push((conversation.0.to_string(), join, call));
    }
    fn leave(&self, conversation: &domain::ConversationId) {
        self.leaves.borrow_mut().push(conversation.0.to_string());
    }
    fn set_mic(&self, on: bool) {
        self.mics.borrow_mut().push(on);
    }
    fn set_camera(&self, on: bool) {
        self.cameras.borrow_mut().push(on);
    }
    fn set_role(&self, role: domain::CallRole) {
        self.roles.borrow_mut().push(role);
    }
    fn place_stage(&self, rect: Option<StageRect>) {
        self.stages.borrow_mut().push(rect);
    }
    fn describe_stage(&self, stage: &str, tiles: &[(String, String)]) {
        self.described
            .borrow_mut()
            .push((stage.to_owned(), tiles.to_vec()));
    }
}

fn live_call(c: &str) -> LiveCall {
    LiveCall {
        id: LiveCallId("h1".into()),
        conversation: cid(c),
        participants: vec![uid("u2")].into(),
        started: 0,
        created_by: Some(uid("u2")),
        is_dm: c.starts_with('d'),
        webinar: None,
        thread: None,
        invited: Default::default(),
        declined: Default::default(),
    }
}

/// The provider has the call capabilities whether or not a port is installed:
/// only the port decides what the web client offers.
fn fake(webinars: bool, guests: bool) -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
        live_calls: true,
        relay_calls: true,
        call_e2ee: true,
        call_webinars: webinars,
        call_guests: guests,
        ..Capabilities::default()
    });
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Ben"));
    p.add_conversation(conv("c1", "general"));
    let mut private = conv("p1", "private");
    private.kind = ConversationKind::PrivateChannel;
    p.add_conversation(private);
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
    rig_with(cx, with_port, true)
}

fn rig_with(
    cx: &mut TestAppContext,
    with_port: bool,
    webinars: bool,
) -> (Rig, &mut VisualTestContext) {
    rig_caps(cx, with_port, webinars, webinars)
}

fn rig_caps(
    cx: &mut TestAppContext,
    with_port: bool,
    webinars: bool,
    guests: bool,
) -> (Rig, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let fake = fake(webinars, guests);
    let port = Rc::new(FakePort::default());
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let p: Option<Rc<dyn CallPort>> = with_port.then(|| port.clone() as Rc<dyn CallPort>);
    let session = cx.new(|cx| WebSession::start_with_port(provider, p, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let s = session.clone();
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, "w1".into(), window, cx));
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
        .push_event(ProviderEvent::LiveCallUpdated(live_call("d1")));
    rig.fake.push_event(ProviderEvent::LiveCallRing {
        conversation: cid("d1"),
        live_call: LiveCallId("h1".into()),
        from: uid("u2"),
    });
    cx.run_until_parked();
}

/// The id of the call the port was last handed.
fn last_call(rig: &Rig) -> CallId {
    rig.port.joins.borrow().last().expect("a join").2
}

fn report_for(rig: &Rig, cx: &mut VisualTestContext, call: CallId, r: CallReport) {
    let reporter = rig.port.reporter.borrow().clone().expect("bound");
    cx.update(|_, cx| reporter.report(call, r, cx));
    cx.run_until_parked();
}

fn report(rig: &Rig, cx: &mut VisualTestContext, r: CallReport) {
    report_for(rig, cx, last_call(rig), r);
}

fn live(rig: &Rig, cx: &mut VisualTestContext, c: &str) {
    rig.fake
        .push_event(ProviderEvent::LiveCallUpdated(live_call(c)));
    cx.run_until_parked();
}

fn open_c1(rig: &Rig, cx: &mut VisualTestContext) {
    rig.shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
}

fn join_c1(rig: &Rig, cx: &mut VisualTestContext) {
    live(rig, cx, "c1");
    rig.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    cx.run_until_parked();
}

fn left(rig: &Rig) -> Vec<String> {
    rig.port.leaves.borrow().clone()
}

fn provider_left(rig: &Rig) -> usize {
    rig.fake
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::LeaveLiveCall(_)))
        .count()
}

fn state(rig: &Rig, cx: &mut VisualTestContext) -> CallState {
    rig.session.read_with(cx, |s, _| s.call_state())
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
            .any(|c| matches!(c, Call::DeclineLiveCall { .. }))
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
    report(&rig, cx, CallReport::Connected);
    rig.session.read_with(cx, |s, _| {
        assert!(matches!(s.call_state(), CallState::InCall { .. }))
    });
    assert!(rig.shell.read_with(cx, |s, _| s.call_bar().is_some()));
}

#[gpui::test]
fn the_header_starts_a_call_where_none_runs(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    click(cx, "header-live-call");
    // The provider's relay join starts the call when none runs.
    assert!(
        rig.fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::RelayCallJoin(k) if *k == cid("c1")))
    );
    assert_eq!(rig.port.joins.borrow().len(), 1);
    report(&rig, cx, CallReport::Connected);
    assert!(rig.shell.read_with(cx, |s, _| s.call_bar().is_some()));
}

#[gpui::test]
fn without_a_port_the_header_offers_no_call(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, false);
    open_c1(&rig, cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("header-live-call").is_none());
    drop(rig);
}

#[gpui::test]
fn leave_tells_port_and_provider(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    ring(&rig, cx);
    click(cx, "ring-join");
    report(&rig, cx, CallReport::Connected);
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    assert_eq!(*rig.port.leaves.borrow(), vec!["d1".to_string()]);
    assert!(
        rig.fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::LeaveLiveCall(k) if *k == cid("d1")))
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
        .push_event(ProviderEvent::LiveCallUpdated(live_call("c1")));
    cx.run_until_parked();
    rig.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    cx.run_until_parked();
    report(&rig, cx, CallReport::Connected);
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
    // The provider has them (see `fake`); the port is what turns them on.
    assert!(rig.fake.capabilities().live_calls && rig.fake.capabilities().relay_calls);
    rig.session.read_with(cx, |s, _| {
        let c = &s.state().caps;
        assert!(!c.live_calls && !c.relay_calls && !c.call_e2ee && !c.call_surface);
    });
}

#[gpui::test]
fn without_a_port_nothing_of_a_call_is_drawn_or_armed(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, false);
    open_c1(&rig, cx);
    live(&rig, cx, "c1");
    ring(&rig, cx);
    assert!(cx.debug_bounds("ring-banner").is_none());
    assert!(cx.debug_bounds("live-call-bar").is_none());
    assert!(cx.debug_bounds("live-call-join").is_none());
    assert!(rig.shell.read_with(cx, |s, _| s.live_call_bar().is_none()));
    rig.session.read_with(cx, |s, _| {
        assert_eq!(s.call_state(), CallState::Idle);
        assert!(!s.ring_timer_armed());
        // The header's "LIVE CALL" pill still reads the live call, as on main.
        assert!(s.state().live_calls.contains_key(&cid("c1")));
        assert!(s.state().ring.is_none());
    });
    assert!(cx.debug_bounds("header-live-call-live").is_some());
}

#[gpui::test]
fn with_a_port_the_call_capabilities_are_on_but_not_the_surface(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    rig.session.read_with(cx, |s, _| {
        let c = &s.state().caps;
        assert!(c.live_calls && c.relay_calls && c.call_e2ee && !c.call_surface);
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

#[gpui::test]
fn the_live_call_bar_and_its_timer_exist_only_with_a_port(cx: &mut TestAppContext) {
    let (with, cx) = rig(cx, true);
    open_c1(&with, cx);
    assert!(with.shell.read_with(cx, |s, _| s.live_call_bar().is_some()));
    // No live call: nothing drawn and no timer.
    assert_eq!(
        with.shell.read_with(cx, |s, cx| s
            .live_call_bar()
            .map(|b| b.read(cx).timer_armed())),
        Some(false)
    );
    live(&with, cx, "c1");
    cx.run_until_parked();
    assert!(cx.debug_bounds("live-call-bar").is_some());
    assert_eq!(
        with.shell.read_with(cx, |s, cx| s
            .live_call_bar()
            .map(|b| b.read(cx).timer_armed())),
        Some(true)
    );
}

#[gpui::test]
fn a_live_call_ending_mid_call_tells_the_port_and_the_provider(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    rig.fake.push_event(ProviderEvent::LiveCallEnded {
        conversation: cid("c1"),
        id: LiveCallId("h1".into()),
        ended: 10,
    });
    cx.run_until_parked();
    assert_eq!(state(&rig, cx), CallState::Idle);
    assert_eq!(left(&rig), vec!["c1".to_string()]);
    assert_eq!(provider_left(&rig), 1);
}

#[gpui::test]
fn another_live_call_ending_does_not_end_the_call(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    rig.fake.push_event(ProviderEvent::LiveCallEnded {
        conversation: cid("c1"),
        id: LiveCallId("other".into()),
        ended: 10,
    });
    cx.run_until_parked();
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
    assert!(left(&rig).is_empty());
}

#[gpui::test]
fn teardown_leaves_the_call_for_the_port_and_the_provider(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    // Sign-out waits for the provider's leave before the tokens go.
    let done = rig.session.update(cx, |s, cx| s.teardown(cx));
    assert_eq!(left(&rig), vec!["c1".to_string()]);
    assert_eq!(state(&rig, cx), CallState::Idle);
    cx.foreground_executor().block_test(done);
    assert_eq!(provider_left(&rig), 1);
}

#[gpui::test]
fn an_ended_session_tells_only_the_port(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    drop(rig.session.update(cx, |s, cx| s.session_gone(cx)));
    cx.run_until_parked();
    assert_eq!(left(&rig), vec!["c1".to_string()]);
    assert_eq!(provider_left(&rig), 0);
    assert_eq!(state(&rig, cx), CallState::Idle);
}

#[gpui::test]
fn dropping_the_session_mid_call_still_tells_the_port(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let fake = fake(false, false);
    let port = Rc::new(FakePort::default());
    let (provider, p): (Arc<dyn ChatProvider>, Rc<dyn CallPort>) = (fake.clone(), port.clone());
    let session = cx.new(|cx| WebSession::start_with_port(provider, Some(p), cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    fake.push_event(ProviderEvent::LiveCallUpdated(live_call("c1")));
    cx.run_until_parked();
    session.update(cx, |s, cx| s.join(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(port.joins.borrow().len(), 1);
    drop(session);
    cx.update(|_| {});
    cx.run_until_parked();
    assert_eq!(*port.leaves.borrow(), vec!["c1".to_string()]);
}

#[gpui::test]
fn the_provider_listing_live_calls_on_connect_is_read(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    // A listed live_call shows; a reconnect with an empty list drops the ended one.
    rig.fake.set_live_calls(vec![live_call("c1")]);
    rig.fake
        .push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    rig.session.read_with(cx, |s, _| {
        assert!(s.state().live_calls.contains_key(&cid("c1")))
    });
    rig.fake.set_live_calls(Vec::new());
    rig.fake
        .push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    rig.session
        .read_with(cx, |s, _| assert!(s.state().live_calls.is_empty()));
}

#[gpui::test]
fn a_late_report_of_an_old_call_is_ignored(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    let old = last_call(&rig);
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    live(&rig, cx, "d1");
    rig.session.update(cx, |s, cx| s.join(cid("d1"), cx));
    cx.run_until_parked();
    assert_ne!(old, last_call(&rig));
    report_for(&rig, cx, old, CallReport::Connected);
    assert!(matches!(state(&rig, cx), CallState::Joining { .. }));
    report_for(&rig, cx, old, CallReport::Ended);
    assert!(matches!(state(&rig, cx), CallState::Joining { .. }));
    report(&rig, cx, CallReport::Connected);
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
}

#[gpui::test]
fn leave_and_rejoin_before_the_answer_joins_the_port_once(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    live(&rig, cx, "c1");
    // Join, leave and join again with no answer in between.
    rig.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    rig.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(rig.port.joins.borrow().len(), 1);
    // The port never got the first call, so it is not told to leave it.
    assert!(left(&rig).is_empty());
    assert!(matches!(state(&rig, cx), CallState::Joining { .. }));
}

#[gpui::test]
fn leaving_while_the_join_is_pending_does_not_reach_the_port(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    live(&rig, cx, "c1");
    rig.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    assert!(rig.port.joins.borrow().is_empty());
    assert!(left(&rig).is_empty());
    assert_eq!(state(&rig, cx), CallState::Idle);
}

#[gpui::test]
fn a_refused_join_fails_the_call_with_the_join_message(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    live(&rig, cx, "c1");
    rig.fake.fail_next(
        domain::test_support::Op::RelayCallJoin,
        domain::ProviderError::Network("no".into()),
    );
    open_c1(&rig, cx);
    rig.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(
        state(&rig, cx),
        CallState::Failed {
            conversation: cid("c1"),
            interrupted: false
        }
    );
    assert!(rig.port.joins.borrow().is_empty());
    assert!(cx.debug_bounds("call-failed").is_some());
    // Dismissing it never reaches the port, which never had the call.
    click(cx, "call-dismiss");
    assert_eq!(state(&rig, cx), CallState::Idle);
    assert!(left(&rig).is_empty());
}

#[gpui::test]
fn a_failure_mid_call_is_an_interruption_and_leaves_the_provider(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    report(&rig, cx, CallReport::Failed("boom".into()));
    assert_eq!(
        state(&rig, cx),
        CallState::Failed {
            conversation: cid("c1"),
            interrupted: true
        }
    );
    assert_eq!(provider_left(&rig), 1);
    // The failed module is torn down at once (mic, camera, stage), not when
    // the failure is dismissed.
    assert_eq!(left(&rig), vec!["c1".to_string()]);
    open_c1(&rig, cx);
    click(cx, "call-dismiss");
    // Dismissing does not tell the port again.
    assert_eq!(left(&rig), vec!["c1".to_string()]);
    assert_eq!(state(&rig, cx), CallState::Idle);
}

#[gpui::test]
fn the_port_ending_the_call_goes_idle_and_leaves_the_provider(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    report(&rig, cx, CallReport::Ended);
    assert_eq!(state(&rig, cx), CallState::Idle);
    assert_eq!(provider_left(&rig), 1);
    // The module ended it, but the mic and the stage live until the port
    // lets go: the port is told so it tears the module down.
    assert_eq!(left(&rig), vec!["c1".to_string()]);
}

#[gpui::test]
fn a_second_ring_during_a_call_does_not_replace_the_call(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    ring(&rig, cx);
    assert!(cx.debug_bounds("ring-banner").is_none());
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
    assert_eq!(rig.port.joins.borrow().len(), 1);
}

#[gpui::test]
fn the_call_bar_offers_a_camera_toggle_that_reaches_the_port(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    click(cx, "call-bar-camera-toggle");
    assert_eq!(*rig.port.cameras.borrow(), vec![true]);
}

#[gpui::test]
fn mic_and_camera_toggles_reach_the_port(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    // Not in the call yet: nothing to toggle.
    rig.session.update(cx, |s, cx| s.toggle_mic(cx));
    assert!(rig.port.mics.borrow().is_empty());
    report(&rig, cx, CallReport::Connected);
    rig.session.update(cx, |s, cx| {
        s.toggle_mic(cx);
        s.toggle_mic(cx);
        s.toggle_camera(cx);
    });
    assert_eq!(*rig.port.mics.borrow(), vec![false, true]);
    assert_eq!(*rig.port.cameras.borrow(), vec![true]);
}

#[gpui::test]
fn join_is_not_offered_on_other_live_calls_during_a_call(cx: &mut TestAppContext) {
    use components::{LiveCallAction, live_call_action};
    let (rig, cx) = rig(cx, true);
    live(&rig, cx, "d1");
    let offer = |rig: &Rig, cx: &mut VisualTestContext| {
        rig.session
            .read_with(cx, |s, cx| live_call_action(s, &cid("d1"), cx))
    };
    assert_eq!(offer(&rig, cx), Some(LiveCallAction::Join));
    join_c1(&rig, cx);
    assert_eq!(offer(&rig, cx), None);
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    assert_eq!(offer(&rig, cx), Some(LiveCallAction::Join));
}

#[gpui::test]
fn a_live_call_gone_while_offline_ends_the_call(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    rig.fake.set_live_calls(Vec::new());
    rig.fake
        .push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(state(&rig, cx), CallState::Idle);
    assert_eq!(left(&rig), vec!["c1".to_string()]);
}

#[gpui::test]
fn a_listed_live_call_keeps_the_call(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    rig.fake.set_live_calls(vec![live_call("c1")]);
    rig.fake
        .push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
}

#[gpui::test]
fn a_call_answered_from_a_ring_knows_its_live_call(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    // The ring comes before any update of the live_call itself.
    rig.fake.push_event(ProviderEvent::LiveCallRing {
        conversation: cid("d1"),
        live_call: LiveCallId("h1".into()),
        from: uid("u2"),
    });
    cx.run_until_parked();
    click(cx, "ring-join");
    report(&rig, cx, CallReport::Connected);
    rig.fake.push_event(ProviderEvent::LiveCallEnded {
        conversation: cid("d1"),
        id: LiveCallId("other".into()),
        ended: 10,
    });
    cx.run_until_parked();
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
    rig.fake.push_event(ProviderEvent::LiveCallEnded {
        conversation: cid("d1"),
        id: LiveCallId("h1".into()),
        ended: 11,
    });
    cx.run_until_parked();
    assert_eq!(state(&rig, cx), CallState::Idle);
}

#[gpui::test]
fn the_module_turning_media_off_by_itself_updates_the_call(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(
        &rig,
        cx,
        CallReport::Media {
            mic: false,
            camera: true,
        },
    );
    // Not in the call yet: nothing to change.
    assert!(matches!(state(&rig, cx), CallState::Joining { .. }));
    report(&rig, cx, CallReport::Connected);
    report(
        &rig,
        cx,
        CallReport::Media {
            mic: false,
            camera: true,
        },
    );
    assert!(matches!(
        state(&rig, cx),
        CallState::InCall {
            mic: false,
            camera: true,
            ..
        }
    ));
    // The port was not asked: it said it.
    assert!(rig.port.mics.borrow().is_empty() && rig.port.cameras.borrow().is_empty());
}

#[gpui::test]
fn an_unavailable_module_falls_back_to_the_live_call_page(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Unavailable);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://fake.example.test/live-call/c1")
    );
    assert_eq!(state(&rig, cx), CallState::Idle);
    assert_eq!(provider_left(&rig), 1);
    // The port had nothing running: it is not told to leave.
    assert!(left(&rig).is_empty());
}

#[gpui::test]
fn a_report_posted_from_a_callback_reaches_the_session(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    join_c1(&rig, cx);
    let call = last_call(&rig);
    let reporter = rig.port.reporter.borrow().clone().expect("bound");
    // No app handle: what a browser callback has.
    reporter.post(call, CallReport::Connected);
    cx.run_until_parked();
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
    // An old call's post is dropped like its report.
    reporter.post(CallId::new(999), CallReport::Ended);
    cx.run_until_parked();
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
}

// ------------------------------------------------------------- the video

fn tile(id: &str, user: Option<&str>) -> VideoTile {
    VideoTile {
        id: id.into(),
        user: user.map(Into::into),
    }
}

fn video(rig: &Rig, cx: &mut VisualTestContext, tiles: Vec<VideoTile>) {
    report(rig, cx, CallReport::Video(tiles));
}

/// The row the app reserves for the call's video, and the height the design
/// gives it: a tile and the space around it.
fn row_height(tile: gpui::Pixels) -> gpui::Pixels {
    tile + themes::metrics::SPACE_4 * 2.0
}

fn in_call_with_row(cx: &mut TestAppContext) -> (Rig, &mut VisualTestContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    (rig, cx)
}

#[gpui::test]
fn the_app_reserves_a_row_only_while_there_is_video(cx: &mut TestAppContext) {
    let (rig, cx) = in_call_with_row(cx);
    assert!(cx.debug_bounds("call-stage-row").is_none());
    assert!(rig.port.stages.borrow().is_empty());
    video(&rig, cx, vec![tile("self", None)]);
    let row = cx
        .debug_bounds("call-stage-row")
        .expect("a row for the video");
    assert_eq!(
        row.size.height,
        row_height(themes::metrics::LAYOUT_VIDEO_TILE)
    );
    // Between the timeline and the composer: it never overlaps either.
    let timeline = cx.debug_bounds("main-timeline").expect("timeline");
    let composer = cx.debug_bounds("main-composer").expect("composer");
    assert!(timeline.bottom() <= row.top() && row.bottom() <= composer.top());
    video(&rig, cx, vec![]);
    assert!(cx.debug_bounds("call-stage-row").is_none());
    assert_eq!(rig.port.stages.borrow().last(), Some(&None));
}

#[gpui::test]
fn closing_the_pane_mid_call_takes_the_stage_back_and_reopening_places_it(cx: &mut TestAppContext) {
    let (rig, cx) = in_call_with_row(cx);
    video(&rig, cx, vec![tile("self", None)]);
    cx.run_until_parked();
    assert!(matches!(rig.port.stages.borrow().last(), Some(Some(_))));
    rig.shell.update(cx, |s, cx| s.set_route(&Route::Home, cx));
    cx.run_until_parked();
    // The call goes on, the row is gone: the page must not keep the video
    // over the empty state.
    assert!(cx.debug_bounds("call-stage-row").is_none());
    assert_eq!(rig.port.stages.borrow().last(), Some(&None));
    // Told once, not on every frame.
    let n = rig.port.stages.borrow().len();
    rig.shell.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(rig.port.stages.borrow().len(), n);
    open_c1(&rig, cx);
    cx.run_until_parked();
    assert!(matches!(rig.port.stages.borrow().last(), Some(Some(_))));
}

#[gpui::test]
fn the_page_is_told_where_the_row_is(cx: &mut TestAppContext) {
    let (rig, cx) = in_call_with_row(cx);
    video(&rig, cx, vec![tile("self", None), tile("s1", Some("u2"))]);
    cx.run_until_parked();
    let slot = cx.debug_bounds("call-stage-slot").expect("the slot");
    let told = rig
        .port
        .stages
        .borrow()
        .last()
        .copied()
        .flatten()
        .expect("a rect");
    assert_eq!(
        told,
        StageRect {
            x: f32::from(slot.origin.x),
            y: f32::from(slot.origin.y),
            width: f32::from(slot.size.width),
            height: f32::from(slot.size.height),
        }
    );
    assert_eq!(slot.size.height, themes::metrics::LAYOUT_VIDEO_TILE);
    // Drawing again says nothing new.
    let n = rig.port.stages.borrow().len();
    rig.shell.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert_eq!(rig.port.stages.borrow().len(), n);
}

#[gpui::test]
fn a_narrow_window_gets_a_smaller_strip(cx: &mut TestAppContext) {
    let (rig, cx) = in_call_with_row(cx);
    cx.simulate_resize(gpui::size(gpui::px(620.0), gpui::px(700.0)));
    video(&rig, cx, vec![tile("self", None)]);
    let row = cx.debug_bounds("call-stage-row").expect("row");
    assert_eq!(
        row.size.height,
        row_height(themes::metrics::LAYOUT_VIDEO_STRIP_HEIGHT)
    );
    assert!(row.size.height > gpui::px(0.0));
    cx.simulate_resize(gpui::size(gpui::px(1100.0), gpui::px(700.0)));
    cx.run_until_parked();
    let row = cx.debug_bounds("call-stage-row").expect("row");
    assert_eq!(
        row.size.height,
        row_height(themes::metrics::LAYOUT_VIDEO_TILE)
    );
}

#[gpui::test]
fn the_stage_and_each_tile_are_named_for_assistive_technology(cx: &mut TestAppContext) {
    let (rig, cx) = in_call_with_row(cx);
    video(
        &rig,
        cx,
        vec![
            tile("self", None),
            tile("s1", Some("u2")),
            tile("s2", Some("u-gone")),
            tile("s3", None),
        ],
    );
    let (stage, tiles) = rig
        .port
        .described
        .borrow()
        .last()
        .cloned()
        .expect("described");
    assert_eq!(stage, "Call video");
    assert_eq!(
        tiles,
        vec![
            ("self".to_string(), "Your camera".to_string()),
            ("s1".to_string(), "Ben's camera".to_string()),
            ("s2".to_string(), "Participant's camera".to_string()),
            ("s3".to_string(), "Participant's camera".to_string()),
        ]
    );
}

#[gpui::test]
fn the_camera_control_says_what_it_will_do_and_screen_share_is_not_offered(
    cx: &mut TestAppContext,
) {
    let (rig, cx) = in_call_with_row(cx);
    let layout = |rig: &Rig, cx: &mut VisualTestContext| {
        let model = rig
            .session
            .read_with(cx, |s, _| s.call_bar_model())
            .expect("a bar");
        cx.update(|_, cx| components::call_bar_layout(&model, cx))
    };
    let off = layout(&rig, cx).video.expect("video buttons");
    assert_eq!(off.camera.label, "Start video");
    assert!(off.camera.enabled && !off.camera.on);
    // Not offered at all (hidden), so it has no control to press.
    assert!(off.screen.hidden && !off.screen.enabled);
    assert!(cx.debug_bounds("call-bar-screen-toggle").is_none());
    click(cx, "call-bar-camera-toggle");
    report(
        &rig,
        cx,
        CallReport::Media {
            mic: true,
            camera: true,
        },
    );
    let on = layout(&rig, cx).video.expect("video buttons");
    assert_eq!(on.camera.label, "Stop video");
    assert!(on.camera.on);
    assert!(cx.debug_bounds("call-bar-screen-toggle").is_none());
}

fn clipboard(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text()))
}

const LINK: &str = "https://chat.example.test/call/call-c1-guest";

fn guest_link(rig: &Rig, cx: &mut VisualTestContext) -> GuestLink {
    rig.session.read_with(cx, |s, _| s.guest_link())
}

fn guest_calls(rig: &Rig) -> usize {
    rig.fake
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::CallGuestLink(_)))
        .count()
}

fn webinar_calls(rig: &Rig) -> usize {
    rig.fake
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::StartWebinar { .. }))
        .count()
}

fn open(rig: &Rig, cx: &mut VisualTestContext, conv: &str) {
    rig.shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: conv.into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
}

/// A webinar the user started in `c1`, up.
fn hosting(cx: &mut TestAppContext) -> (Rig, &mut VisualTestContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    click(cx, "header-webinar");
    report(&rig, cx, CallReport::Connected);
    (rig, cx)
}

/// The user hosting, with a guest link made and held.
fn with_link(cx: &mut TestAppContext) -> (Rig, &mut VisualTestContext) {
    let (rig, cx) = hosting(cx);
    click(cx, "call-bar-guest-link");
    assert_eq!(guest_link(&rig, cx), GuestLink::Ready);
    (rig, cx)
}

fn bar_model(rig: &Rig, cx: &mut VisualTestContext) -> Option<components::GuestLinkControl> {
    rig.shell.read_with(cx, |s, cx| {
        s.call_bar().and_then(|b| b.read(cx).guest_link().cloned())
    })
}

#[gpui::test]
fn start_webinar_asks_the_provider_and_hands_the_host_join_to_the_port(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    click(cx, "header-webinar");
    let calls = rig.fake.calls();
    assert!(
        calls.iter().any(|c| matches!(
            c,
            Call::StartWebinar { conversation, .. } if *conversation == cid("c1")
        )),
        "{calls:?}"
    );
    assert!(!calls.iter().any(|c| matches!(c, Call::RelayCallJoin(_))));
    let joins = rig.port.joins.borrow();
    assert_eq!(joins.len(), 1);
    assert_eq!(joins[0].0, "c1");
    assert_eq!(joins[0].1.role, domain::CallRole::Host);
    drop(joins);
    assert!(matches!(state(&rig, cx), CallState::Joining { .. }));
    report(&rig, cx, CallReport::Connected);
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
    assert!(rig.shell.read_with(cx, |s, _| s.call_bar().is_some()));
    // One call at a time: no second start while it runs.
    assert!(cx.debug_bounds("header-webinar").is_none());
}

#[gpui::test]
fn the_webinar_entry_is_in_the_header_not_in_a_row_of_its_own(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    assert!(cx.debug_bounds("webinar-row").is_none());
    let live_call = cx.debug_bounds("header-live-call").expect("live call");
    let webinar = cx.debug_bounds("header-webinar").expect("webinar");
    assert!((live_call.center().y - webinar.center().y).abs() < gpui::px(2.0));
    let _ = rig;
}

#[gpui::test]
fn a_double_click_on_start_a_webinar_starts_one_call(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    rig.fake.hold(domain::test_support::Op::Webinar);
    click(cx, "header-webinar");
    // Asked and waiting: the entry is gone, so a second click has nothing to hit.
    assert!(matches!(state(&rig, cx), CallState::Joining { .. }));
    assert!(cx.debug_bounds("header-webinar").is_none());
    rig.session
        .update(cx, |s, cx| s.start_webinar(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(webinar_calls(&rig), 1);
    rig.fake.release();
    cx.run_until_parked();
    assert_eq!(rig.port.joins.borrow().len(), 1);
}

#[gpui::test]
fn a_refused_webinar_shows_the_failure_and_hands_nothing_to_the_port(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    rig.fake.fail_next(
        domain::test_support::Op::Webinar,
        domain::ProviderError::NotAllowed("no".into()),
    );
    click(cx, "header-webinar");
    assert_eq!(webinar_calls(&rig), 0);
    assert!(rig.port.joins.borrow().is_empty());
    assert!(matches!(
        state(&rig, cx),
        CallState::Failed {
            interrupted: false,
            ..
        }
    ));
    assert!(cx.debug_bounds("call-failed").is_some());
    click(cx, "call-dismiss");
    assert_eq!(state(&rig, cx), CallState::Idle);
    assert!(cx.debug_bounds("header-webinar").is_some());
}

#[gpui::test]
fn leaving_while_a_webinar_starts_ends_it_and_hands_nothing_to_the_port(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    rig.fake.hold(domain::test_support::Op::Webinar);
    click(cx, "header-webinar");
    assert_eq!(webinar_calls(&rig), 1);
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    assert_eq!(provider_left(&rig), 1);
    // The start answers after the user left: nobody is left to host it.
    rig.fake.release();
    cx.run_until_parked();
    assert!(rig.port.joins.borrow().is_empty());
    assert_eq!(
        provider_left(&rig),
        2,
        "the provider is told to leave again"
    );
    assert_eq!(state(&rig, cx), CallState::Idle);
}

#[gpui::test]
fn leaving_while_a_join_is_pending_leaves_the_call_again(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    live(&rig, cx, "c1");
    rig.fake.hold(domain::test_support::Op::RelayCallJoin);
    rig.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    cx.run_until_parked();
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    rig.fake.release();
    cx.run_until_parked();
    assert!(rig.port.joins.borrow().is_empty());
    assert_eq!(provider_left(&rig), 2);
}

#[gpui::test]
fn a_stale_answer_does_not_leave_a_newer_call_in_the_conversation(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    rig.fake.hold(domain::test_support::Op::Webinar);
    click(cx, "header-webinar");
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    // A new call in the same conversation, answered at once.
    live(&rig, cx, "c1");
    rig.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(rig.port.joins.borrow().len(), 1);
    rig.fake.release();
    cx.run_until_parked();
    assert_eq!(provider_left(&rig), 1, "only the first leave");
    assert!(matches!(state(&rig, cx), CallState::Joining { .. }));
    assert_eq!(rig.port.joins.borrow().len(), 1);
}

#[gpui::test]
fn without_the_webinar_capability_no_entry_is_offered(cx: &mut TestAppContext) {
    let (rig, cx) = rig_caps(cx, true, false, false);
    open_c1(&rig, cx);
    assert!(cx.debug_bounds("header-webinar").is_none());
    // The ordinary call is still there.
    assert!(cx.debug_bounds("header-live-call").is_some());
    click(cx, "header-live-call");
    report(&rig, cx, CallReport::Connected);
    assert!(rig.shell.read_with(cx, |s, _| s.call_bar().is_some()));
    assert!(cx.debug_bounds("call-bar").is_some());
    assert!(cx.debug_bounds("call-bar-guest-link").is_none());
    assert!(cx.debug_bounds("call-bar-guest-link-status").is_none());
    rig.session.update(cx, |s, cx| {
        s.start_webinar(cid("c1"), cx);
        s.create_guest_link(cx);
    });
    cx.run_until_parked();
    assert_eq!(webinar_calls(&rig), 0);
    assert_eq!(guest_calls(&rig), 0);
    assert_eq!(guest_link(&rig, cx), GuestLink::Idle);
    assert!(cx.debug_bounds("call-bar-guest-link-status").is_none());
}

#[gpui::test]
fn without_a_port_no_webinar_is_offered(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, false);
    open_c1(&rig, cx);
    assert!(cx.debug_bounds("header-webinar").is_none());
    rig.session
        .update(cx, |s, cx| s.start_webinar(cid("c1"), cx));
    cx.run_until_parked();
    assert_eq!(webinar_calls(&rig), 0);
}

#[gpui::test]
fn a_direct_message_offers_no_webinar(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open(&rig, cx, "d1");
    assert!(cx.debug_bounds("header-live-call").is_some());
    assert!(cx.debug_bounds("header-webinar").is_none());
}

#[gpui::test]
fn a_private_channel_offers_the_webinar(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open(&rig, cx, "p1");
    assert!(cx.debug_bounds("header-webinar").is_some());
    click(cx, "header-webinar");
    assert_eq!(webinar_calls(&rig), 1);
}

#[gpui::test]
fn a_running_call_in_the_conversation_is_joined_not_replaced_by_a_webinar(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    live(&rig, cx, "c1");
    assert!(cx.debug_bounds("header-webinar").is_none());
}

#[gpui::test]
fn the_guest_link_is_made_first_and_copied_by_a_second_click(cx: &mut TestAppContext) {
    let (rig, cx) = hosting(cx);
    assert_eq!(guest_link(&rig, cx), GuestLink::Idle);
    assert!(cx.debug_bounds("call-bar-guest-link-status").is_none());
    assert_eq!(
        bar_model(&rig, cx).expect("the control").label,
        "Create guest link"
    );
    // The first click only makes the link: nothing may reach the clipboard
    // after the network wait, where the browser would refuse it.
    click(cx, "call-bar-guest-link");
    assert_eq!(guest_calls(&rig), 1);
    assert_eq!(guest_link(&rig, cx), GuestLink::Ready);
    assert_eq!(clipboard(cx), None);
    assert_eq!(
        bar_model(&rig, cx).expect("the control").label,
        "Copy guest link"
    );
    assert!(cx.debug_bounds("call-bar-guest-link-status").is_some());
    // The second click copies it inside the click, with no request.
    click(cx, "call-bar-guest-link");
    assert_eq!(guest_calls(&rig), 1);
    assert_eq!(guest_link(&rig, cx), GuestLink::Copied);
    assert_eq!(clipboard(cx).as_deref(), Some(LINK));
}

#[gpui::test]
fn copied_stays_until_the_call_ends_and_a_second_press_copies_again(cx: &mut TestAppContext) {
    let (rig, cx) = with_link(cx);
    click(cx, "call-bar-guest-link");
    assert_eq!(guest_link(&rig, cx), GuestLink::Copied);
    // Using the call does not clear it.
    click(cx, "call-bar-mute");
    assert_eq!(guest_link(&rig, cx), GuestLink::Copied);
    assert_eq!(guest_calls(&rig), 1);
    // A second press writes the clipboard again and stays Copied.
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
    click(cx, "call-bar-guest-link");
    assert_eq!(guest_link(&rig, cx), GuestLink::Copied);
    assert_eq!(clipboard(cx).as_deref(), Some(LINK));
    assert_eq!(guest_calls(&rig), 1);
    // Leaving the call returns to Idle.
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    assert_eq!(guest_link(&rig, cx), GuestLink::Idle);
}

#[gpui::test]
fn a_double_click_on_the_guest_link_button_makes_one_link(cx: &mut TestAppContext) {
    let (rig, cx) = hosting(cx);
    rig.fake.hold(domain::test_support::Op::Webinar);
    click(cx, "call-bar-guest-link");
    assert_eq!(guest_link(&rig, cx), GuestLink::Creating);
    let control = bar_model(&rig, cx).expect("the control");
    assert!(!control.enabled, "the button is disabled while it waits");
    click(cx, "call-bar-guest-link");
    assert_eq!(guest_calls(&rig), 1);
    rig.fake.release();
    cx.run_until_parked();
    assert_eq!(guest_calls(&rig), 1);
    assert_eq!(guest_link(&rig, cx), GuestLink::Ready);
    assert!(bar_model(&rig, cx).expect("the control").enabled);
}

#[gpui::test]
fn a_guest_link_is_offered_only_in_a_call(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    assert!(cx.debug_bounds("call-bar").is_none());
    assert!(cx.debug_bounds("call-bar-guest-link").is_none());
    rig.session.update(cx, |s, cx| s.create_guest_link(cx));
    cx.run_until_parked();
    assert_eq!(guest_calls(&rig), 0);
    assert!(cx.debug_bounds("call-bar-guest-link-status").is_none());
    // Joining is not in it yet.
    click(cx, "header-webinar");
    assert!(matches!(state(&rig, cx), CallState::Joining { .. }));
    assert!(cx.debug_bounds("call-bar-guest-link").is_none());
}

#[gpui::test]
fn the_guest_link_shows_only_in_the_conversation_of_the_call(cx: &mut TestAppContext) {
    let (rig, cx) = hosting(cx);
    assert!(cx.debug_bounds("call-bar-guest-link").is_some());
    open(&rig, cx, "d1");
    assert!(
        cx.debug_bounds("call-bar").is_some(),
        "the bar follows the call"
    );
    assert!(cx.debug_bounds("call-bar-guest-link").is_none());
    assert!(bar_model(&rig, cx).is_none());
    open_c1(&rig, cx);
    assert!(cx.debug_bounds("call-bar-guest-link").is_some());
}

#[gpui::test]
fn a_refused_guest_link_says_so_and_holds_nothing(cx: &mut TestAppContext) {
    let (rig, cx) = hosting(cx);
    rig.fake.fail_next(
        domain::test_support::Op::Webinar,
        domain::ProviderError::NotAllowed("no".into()),
    );
    click(cx, "call-bar-guest-link");
    assert_eq!(guest_link(&rig, cx), GuestLink::Failed);
    assert_eq!(clipboard(cx), None);
    let note = bar_model(&rig, cx).and_then(|c| c.note).expect("a note");
    assert!(note.failed);
    assert_eq!(note.text, "The guest link could not be made.");
    assert!(cx.debug_bounds("call-bar-guest-link-status").is_some());
    // The call goes on, and a retry works.
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
    click(cx, "call-bar-guest-link");
    assert_eq!(guest_link(&rig, cx), GuestLink::Ready);
    click(cx, "call-bar-guest-link");
    assert_eq!(clipboard(cx).as_deref(), Some(LINK));
}

#[gpui::test]
fn a_guest_link_answered_after_the_call_ended_holds_nothing(cx: &mut TestAppContext) {
    let (rig, cx) = hosting(cx);
    rig.fake.hold(domain::test_support::Op::Webinar);
    click(cx, "call-bar-guest-link");
    assert_eq!(guest_link(&rig, cx), GuestLink::Creating);
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    rig.fake.release();
    cx.run_until_parked();
    assert_eq!(guest_link(&rig, cx), GuestLink::Idle);
    assert!(!rig.session.read_with(cx, |s, _| s.holds_guest_link()));
    assert!(cx.debug_bounds("call-bar-guest-link-status").is_none());
    assert_eq!(clipboard(cx), None);
}

fn assert_link_gone(rig: &Rig, cx: &mut VisualTestContext) {
    assert_eq!(guest_link(rig, cx), GuestLink::Idle);
    assert!(!rig.session.read_with(cx, |s, _| s.holds_guest_link()));
    assert!(cx.debug_bounds("call-bar-guest-link").is_none());
    assert!(cx.debug_bounds("call-bar-guest-link-status").is_none());
}

#[gpui::test]
fn leaving_the_call_forgets_the_guest_link(cx: &mut TestAppContext) {
    let (rig, cx) = with_link(cx);
    assert!(rig.session.read_with(cx, |s, _| s.holds_guest_link()));
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    assert_link_gone(&rig, cx);
}

#[gpui::test]
fn the_remote_live_call_ending_forgets_the_guest_link(cx: &mut TestAppContext) {
    let (rig, cx) = with_link(cx);
    rig.fake.push_event(ProviderEvent::LiveCallEnded {
        conversation: cid("c1"),
        id: LiveCallId("h1".into()),
        ended: 10,
    });
    cx.run_until_parked();
    assert_eq!(state(&rig, cx), CallState::Idle);
    assert_link_gone(&rig, cx);
}

#[gpui::test]
fn the_call_ending_on_the_port_forgets_the_guest_link(cx: &mut TestAppContext) {
    let (rig, cx) = with_link(cx);
    report(&rig, cx, CallReport::Ended);
    assert_link_gone(&rig, cx);
}

#[gpui::test]
fn a_failed_call_forgets_the_guest_link(cx: &mut TestAppContext) {
    let (rig, cx) = with_link(cx);
    report(&rig, cx, CallReport::Failed("boom".into()));
    assert!(matches!(state(&rig, cx), CallState::Failed { .. }));
    assert_link_gone(&rig, cx);
}

#[gpui::test]
fn teardown_forgets_the_guest_link(cx: &mut TestAppContext) {
    let (rig, cx) = with_link(cx);
    let done = rig.session.update(cx, |s, cx| s.teardown(cx));
    assert_link_gone(&rig, cx);
    cx.foreground_executor().block_test(done);
}

#[gpui::test]
fn a_gone_session_forgets_the_guest_link(cx: &mut TestAppContext) {
    let (rig, cx) = with_link(cx);
    drop(rig.session.update(cx, |s, cx| s.session_gone(cx)));
    cx.run_until_parked();
    assert_link_gone(&rig, cx);
}

#[gpui::test]
fn a_non_host_of_a_webinar_is_offered_no_guest_link(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    live(&rig, cx, "c1");
    // Joining a webinar as an attendee: the server leaves guests to the host.
    rig.fake.set_relay_role(domain::CallRole::Attendee);
    click(cx, "header-live-call");
    report(&rig, cx, CallReport::Connected);
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
    assert!(cx.debug_bounds("call-bar").is_some());
    assert!(cx.debug_bounds("call-bar-guest-link").is_none());
    assert!(!rig.session.read_with(cx, |s, _| s.can_share_guest_link()));
    rig.session.update(cx, |s, cx| s.create_guest_link(cx));
    cx.run_until_parked();
    assert_eq!(guest_calls(&rig), 0);
}

/// In c1's webinar as `role`, media flowing.
fn in_webinar(cx: &mut TestAppContext, role: domain::CallRole) -> (Rig, &mut VisualTestContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    live(&rig, cx, "c1");
    rig.fake.set_relay_role(role);
    click(cx, "header-live-call");
    report(&rig, cx, CallReport::Connected);
    (rig, cx)
}

fn give_role(rig: &Rig, cx: &mut VisualTestContext, user: &str, role: domain::CallRole) {
    rig.fake.push_call_signal(domain::CallSignal::Role {
        user: user.into(),
        role,
        by: Some("u2".into()),
    });
    cx.run_until_parked();
}

fn media(rig: &Rig, cx: &mut VisualTestContext) -> (bool, bool) {
    match state(rig, cx) {
        CallState::InCall { mic, camera, .. } => (mic, camera),
        s => panic!("not in the call: {s:?}"),
    }
}

#[gpui::test]
fn an_attendee_is_offered_no_microphone_or_camera(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    assert!(cx.debug_bounds("call-bar-role").is_some());
    assert!(cx.debug_bounds("call-bar-role-close").is_none());
    assert!(cx.debug_bounds("call-bar-leave").is_some());
    for gone in [
        "call-bar-mute",
        "call-bar-mute-hint",
        "call-bar-camera-toggle",
        "call-bar-screen-toggle",
    ] {
        assert!(cx.debug_bounds(gone).is_none(), "{gone}");
    }
    assert_eq!(media(&rig, cx), (false, false));
    // Nor does anything else turn them on.
    rig.session.update(cx, |s, cx| {
        s.toggle_mic(cx);
        s.toggle_camera(cx);
    });
    cx.run_until_parked();
    assert_eq!(media(&rig, cx), (false, false));
    assert!(rig.port.mics.borrow().is_empty());
    assert!(rig.port.cameras.borrow().is_empty());
}

#[gpui::test]
fn a_promoted_attendee_is_on_stage_muted_until_they_unmute(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    give_role(&rig, cx, "u1", domain::CallRole::Panelist);
    assert_eq!(*rig.port.roles.borrow(), [domain::CallRole::Panelist]);
    assert_eq!(media(&rig, cx), (false, false));
    assert!(cx.debug_bounds("call-bar-camera-toggle").is_some());
    // Only the host makes guest links.
    assert!(cx.debug_bounds("call-bar-guest-link").is_none());
    click(cx, "call-bar-mute");
    assert_eq!(*rig.port.mics.borrow(), [true]);
    // The line that says so goes when it is closed.
    click(cx, "call-bar-role-close");
    assert!(cx.debug_bounds("call-bar-role").is_none());
    assert_eq!(media(&rig, cx), (true, false));
}

#[gpui::test]
fn a_demoted_host_stops_sending_and_loses_the_guest_link(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Host);
    assert!(cx.debug_bounds("call-bar-role").is_none());
    click(cx, "call-bar-camera-toggle");
    click(cx, "call-bar-guest-link");
    assert_eq!(media(&rig, cx), (true, true));
    assert!(rig.session.read_with(cx, |s, _| s.holds_guest_link()));
    give_role(&rig, cx, "u1", domain::CallRole::Attendee);
    assert_eq!(*rig.port.roles.borrow(), [domain::CallRole::Attendee]);
    assert_eq!(media(&rig, cx), (false, false));
    assert!(cx.debug_bounds("call-bar-mute").is_none());
    assert!(cx.debug_bounds("call-bar-camera-toggle").is_none());
    assert!(cx.debug_bounds("call-bar-role").is_some());
    assert!(!rig.session.read_with(cx, |s, _| s.holds_guest_link()));
}

#[gpui::test]
fn a_host_who_becomes_a_panelist_keeps_sending(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Host);
    give_role(&rig, cx, "u1", domain::CallRole::Panelist);
    assert_eq!(media(&rig, cx), (true, false));
    assert!(cx.debug_bounds("call-bar-role").is_none());
    assert!(cx.debug_bounds("call-bar-guest-link").is_none());
}

#[gpui::test]
fn somebody_elses_role_changes_nothing(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    give_role(&rig, cx, "u2", domain::CallRole::Panelist);
    assert!(rig.port.roles.borrow().is_empty());
    assert!(cx.debug_bounds("call-bar-mute").is_none());
}

#[gpui::test]
fn a_promotion_while_connecting_starts_muted(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    live(&rig, cx, "c1");
    rig.fake.set_relay_role(domain::CallRole::Attendee);
    click(cx, "header-live-call");
    give_role(&rig, cx, "u1", domain::CallRole::Panelist);
    assert_eq!(*rig.port.roles.borrow(), [domain::CallRole::Panelist]);
    report(&rig, cx, CallReport::Connected);
    assert_eq!(media(&rig, cx), (false, false));
    assert!(cx.debug_bounds("call-bar-mute").is_some());
}

#[gpui::test]
fn a_role_the_socket_missed_comes_with_the_next_join(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    report(&rig, cx, CallReport::Role(domain::CallRole::Panelist));
    assert_eq!(*rig.port.roles.borrow(), [domain::CallRole::Panelist]);
    // Said again, it changes nothing.
    report(&rig, cx, CallReport::Role(domain::CallRole::Panelist));
    assert_eq!(rig.port.roles.borrow().len(), 1);
}

/// Two quick role changes can send the older role after the newer one; the
/// server then says the stored role again. The buttons follow the last frame.
#[gpui::test]
fn a_role_corrected_by_the_server_decides_the_buttons(cx: &mut TestAppContext) {
    use domain::CallRole::{Attendee, Panelist};
    let (rig, cx) = in_webinar(cx, Attendee);
    for r in [Panelist, Attendee, Panelist] {
        give_role(&rig, cx, "u1", r);
    }
    assert!(cx.debug_bounds("call-bar-mute").is_some());
    assert!(cx.debug_bounds("call-bar-camera-toggle").is_some());
    assert_eq!(media(&rig, cx), (false, false));
    for r in [Attendee, Panelist, Attendee] {
        give_role(&rig, cx, "u1", r);
    }
    assert!(cx.debug_bounds("call-bar-mute").is_none());
    assert!(cx.debug_bounds("call-bar-camera-toggle").is_none());
    assert_eq!(rig.port.roles.borrow().last(), Some(&Attendee));
}

/// What the provider says after the event socket came back: the role it read
/// from the call, with nobody named as having given it.
fn role_read_again(rig: &Rig, cx: &mut VisualTestContext, role: domain::CallRole) {
    rig.fake.push_call_signal(domain::CallSignal::Role {
        user: "u1".into(),
        role,
        by: None,
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_demotion_missed_by_the_event_socket_stops_the_microphone_and_camera(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Host);
    click(cx, "call-bar-camera-toggle");
    assert_eq!(media(&rig, cx), (true, true));
    // The media link never went down: no new join, the call goes on.
    role_read_again(&rig, cx, domain::CallRole::Attendee);
    assert_eq!(*rig.port.roles.borrow(), [domain::CallRole::Attendee]);
    assert_eq!(media(&rig, cx), (false, false));
    assert!(cx.debug_bounds("call-bar-mute").is_none());
    assert!(cx.debug_bounds("call-bar-camera-toggle").is_none());
    assert!(cx.debug_bounds("call-bar-role").is_some());
}

#[gpui::test]
fn a_promotion_missed_by_the_event_socket_shows_the_buttons_off(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    role_read_again(&rig, cx, domain::CallRole::Panelist);
    assert_eq!(*rig.port.roles.borrow(), [domain::CallRole::Panelist]);
    assert_eq!(media(&rig, cx), (false, false));
    assert!(cx.debug_bounds("call-bar-mute").is_some());
    assert!(cx.debug_bounds("call-bar-camera-toggle").is_some());
}

#[gpui::test]
fn the_same_role_read_again_leaves_the_microphone_on(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Host);
    role_read_again(&rig, cx, domain::CallRole::Host);
    assert!(rig.port.roles.borrow().is_empty());
    assert_eq!(media(&rig, cx), (true, false));
}

#[gpui::test]
fn the_webinars_signals_are_dropped_with_the_call(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    assert_eq!(rig.fake.call_signal_listeners(), 1);
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    assert_eq!(rig.fake.call_signal_listeners(), 0);
    rig.session
        .read_with(cx, |s, _| assert_eq!(s.call_role(), None));
}

#[gpui::test]
fn a_member_of_a_meeting_can_make_a_guest_link(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    live(&rig, cx, "c1");
    click(cx, "header-live-call");
    report(&rig, cx, CallReport::Connected);
    assert!(cx.debug_bounds("call-bar-guest-link").is_some());
}

#[gpui::test]
fn without_the_guest_capability_a_webinar_has_no_guest_link(cx: &mut TestAppContext) {
    let (rig, cx) = rig_caps(cx, true, true, false);
    open_c1(&rig, cx);
    click(cx, "header-webinar");
    report(&rig, cx, CallReport::Connected);
    assert!(matches!(state(&rig, cx), CallState::InCall { .. }));
    assert!(cx.debug_bounds("call-bar").is_some());
    assert!(cx.debug_bounds("call-bar-guest-link").is_none());
    assert!(!rig.session.read_with(cx, |s, _| s.can_share_guest_link()));
    rig.session.update(cx, |s, cx| s.create_guest_link(cx));
    cx.run_until_parked();
    assert_eq!(guest_calls(&rig), 0);
    assert!(cx.debug_bounds("call-bar-guest-link-status").is_none());
}

#[gpui::test]
fn in_a_narrow_window_the_call_bar_stays_while_a_thread_is_open(cx: &mut TestAppContext) {
    let c = Capabilities {
        live_calls: true,
        relay_calls: true,
        call_e2ee: true,
        ..crate::threads::caps(true, false)
    };
    let port = std::rc::Rc::new(crate::threads::QuietPort::default());
    let (r, cx) = crate::threads::rig_full(cx, c, None, Some(port.clone()));
    r.fake
        .push_event(ProviderEvent::LiveCallUpdated(domain::LiveCall {
            id: domain::LiveCallId("h1".into()),
            conversation: cid("c1"),
            participants: vec![uid("u2")].into(),
            started: 0,
            created_by: Some(uid("u2")),
            is_dm: false,
            webinar: None,
            thread: None,
            invited: Default::default(),
            declined: Default::default(),
        }));
    cx.run_until_parked();
    r.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    cx.run_until_parked();
    let reporter = port.reporter.borrow().clone().expect("bound");
    let call = port.call.get().expect("a join");
    cx.update(|_, cx| reporter.report(call, parla_web::CallReport::Connected, cx));
    cx.run_until_parked();
    crate::threads::open_thread(&r, cx);
    crate::threads::redraw(cx, 360.);
    assert!(
        cx.debug_bounds("main-timeline").is_none(),
        "timeline hidden"
    );
    assert!(
        cx.debug_bounds("main-composer").is_none(),
        "composer hidden"
    );
    assert!(cx.debug_bounds("thread-title").is_some(), "thread drawn");
    assert!(
        cx.debug_bounds("call-bar-title").is_some(),
        "call bar drawn"
    );
    assert!(
        cx.debug_bounds("live-call-bar").is_some(),
        "live call bar drawn"
    );
}

// ------------------------------------------------ hands and the attendee list

fn attendee(user: &str, hand: bool) -> domain::CallAttendee {
    domain::CallAttendee {
        user: user.into(),
        display_name: user.to_uppercase(),
        hand,
        hand_ts: hand.then_some(1),
        joined: 1,
        ..domain::CallAttendee::default()
    }
}

fn attendee_page(items: Vec<domain::CallAttendee>) -> domain::CallAttendeePage {
    domain::CallAttendeePage {
        items,
        next_cursor: None,
    }
}

fn webinar_ops(rig: &Rig) -> Vec<Call> {
    rig.fake
        .calls()
        .into_iter()
        .filter(|c| {
            matches!(
                c,
                Call::SetCallHand { .. }
                    | Call::SetCallRole { .. }
                    | Call::RemoveCallParticipant { .. }
            )
        })
        .collect()
}

fn role_set(user: &str, role: domain::CallRole) -> Call {
    Call::SetCallRole {
        call: "call-c1".into(),
        user: user.into(),
        role,
    }
}

/// The user hosting with `items` in the audience, the panel open.
fn moderating(
    cx: &mut TestAppContext,
    items: Vec<domain::CallAttendee>,
) -> (Rig, &mut VisualTestContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Host);
    rig.fake.set_call_attendees(vec![attendee_page(items)]);
    click(cx, "call-bar-attendees");
    (rig, cx)
}

#[gpui::test]
fn an_attendee_raises_and_lowers_a_hand(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    click(cx, "call-bar-hand");
    click(cx, "call-bar-hand");
    let up = |up| Call::SetCallHand {
        call: "call-c1".into(),
        up,
    };
    assert_eq!(webinar_ops(&rig), [up(true), up(false)]);
    assert!(cx.debug_bounds("call-bar-attendees").is_none());
}

#[gpui::test]
fn only_the_stage_is_offered_the_attendee_list(cx: &mut TestAppContext) {
    let (_rig, cx) = in_webinar(cx, domain::CallRole::Host);
    assert!(cx.debug_bounds("call-bar-attendees").is_some());
    assert!(cx.debug_bounds("call-bar-hand").is_none());
}

#[gpui::test]
fn the_host_invites_a_raised_hand_to_speak_and_moves_and_removes_people(cx: &mut TestAppContext) {
    let (rig, cx) = moderating(cx, vec![attendee("u3", true), attendee("u4", false)]);
    click(cx, "attendee-invite-u3");
    click(cx, "attendee-more-u4");
    click(cx, "attendee-promote-u4");
    click(cx, "attendee-more-u4");
    click(cx, "attendee-host-u4");
    click(cx, "attendee-more-u4");
    click(cx, "attendee-remove-u4");
    assert_eq!(
        webinar_ops(&rig),
        [
            role_set("u3", domain::CallRole::Panelist),
            role_set("u4", domain::CallRole::Panelist),
            role_set("u4", domain::CallRole::Host),
            Call::RemoveCallParticipant {
                call: "call-c1".into(),
                user: "u4".into(),
            },
        ]
    );
}

#[gpui::test]
fn the_host_moves_a_panelist_back_to_the_audience(cx: &mut TestAppContext) {
    // `live` puts u2 on the stage.
    let (rig, cx) = moderating(cx, Vec::new());
    click(cx, "attendee-more-u2");
    click(cx, "attendee-demote-u2");
    assert_eq!(
        webinar_ops(&rig),
        [role_set("u2", domain::CallRole::Attendee)]
    );
}

#[gpui::test]
fn a_panelist_sees_the_list_without_controls_and_may_leave_the_stage(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    give_role(&rig, cx, "u1", domain::CallRole::Panelist);
    rig.fake
        .set_call_attendees(vec![attendee_page(vec![attendee("u3", true)])]);
    click(cx, "call-bar-attendees");
    assert!(cx.debug_bounds("attendee-row-u3").is_some());
    assert!(cx.debug_bounds("attendee-invite-u3").is_none());
    assert!(cx.debug_bounds("attendee-more-u3").is_none());
    click(cx, "call-bar-step-down");
    assert_eq!(
        webinar_ops(&rig),
        [role_set("u1", domain::CallRole::Attendee)]
    );
}

#[gpui::test]
fn audience_and_hand_signals_update_the_open_panel(cx: &mut TestAppContext) {
    let (rig, cx) = moderating(cx, vec![attendee("u3", false)]);
    assert!(cx.debug_bounds("attendee-invite-u3").is_none());
    rig.fake
        .set_call_attendees(vec![attendee_page(vec![attendee("u3", true)])]);
    rig.fake.push_call_signal(domain::CallSignal::Hand {
        user: "u3".into(),
        up: true,
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("attendee-invite-u3").is_some());
    rig.fake.set_call_attendees(vec![attendee_page(vec![
        attendee("u3", true),
        attendee("u4", false),
    ])]);
    rig.fake.push_call_signal(domain::CallSignal::Audience {
        attendees: 2,
        hands: 1,
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("attendee-row-u4").is_some());
}

#[gpui::test]
fn losing_the_stage_closes_the_attendee_list(cx: &mut TestAppContext) {
    let (rig, cx) = moderating(cx, vec![attendee("u3", true)]);
    assert!(cx.debug_bounds("attendee-panel").is_some());
    give_role(&rig, cx, "u1", domain::CallRole::Attendee);
    cx.run_until_parked();
    assert!(cx.debug_bounds("attendee-panel").is_none());
    assert!(cx.debug_bounds("call-bar-attendees").is_none());
}

// The call card in the timeline.

/// Parses every message as a live call's card.
struct CardParser;

impl domain::ContentParser for CardParser {
    fn parse(&self, _: &domain::Message) -> domain::RichText {
        domain::RichText {
            blocks: Arc::from(vec![domain::Block::Call(domain::CallCard {
                kind: domain::CallKind::Live,
                title: None,
                join_url: None,
                started: Some(1),
                ended: None,
                participants: Arc::from(vec![uid("u2")]),
                created_by: Some(uid("u2")),
            })]),
        }
    }
}

fn here(rig: &Rig, cx: &mut VisualTestContext, c: &str) -> components::LiveCallHere {
    rig.session.read_with(cx, |s, _| {
        components::TimelineSource::live_call_here(s, &cid(c))
    })
}

fn card_join(rig: &Rig, cx: &mut VisualTestContext, c: &str) {
    rig.session.update(cx, |s, cx| {
        components::TimelineSource::join_live_call(s, cid(c), cx)
    });
    cx.run_until_parked();
}

fn relay_joins(rig: &Rig) -> usize {
    rig.fake
        .calls()
        .iter()
        .filter(|c| matches!(c, Call::RelayCallJoin(_)))
        .count()
}

fn bar_focused(rig: &Rig, cx: &mut VisualTestContext) -> bool {
    let bar = rig
        .shell
        .read_with(cx, |s, _| s.call_bar().cloned())
        .expect("a call bar");
    let handle = bar.read_with(cx, |b, _| b.focus_handle().clone());
    cx.update(|window, _| handle.is_focused(window))
}

#[gpui::test]
fn the_timeline_knows_the_call_you_are_in_and_forgets_it_on_leave(cx: &mut TestAppContext) {
    use components::LiveCallHere::{Out, Window};
    let (rig, cx) = rig(cx, true);
    live(&rig, cx, "c1");
    live(&rig, cx, "d1");
    assert!(
        rig.session
            .read_with(cx, |s, _| components::TimelineSource::has_live_call(
                s,
                &cid("c1")
            ))
    );
    assert_eq!(here(&rig, cx, "c1"), Out);
    card_join(&rig, cx, "c1");
    assert_eq!(here(&rig, cx, "c1"), Window, "while joining");
    report(&rig, cx, CallReport::Connected);
    assert_eq!(here(&rig, cx, "c1"), Window);
    assert_eq!(here(&rig, cx, "d1"), Out);
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    assert_eq!(here(&rig, cx, "c1"), Out);
}

#[gpui::test]
fn a_failed_join_gives_the_card_its_join_back(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    live(&rig, cx, "c1");
    rig.fake.fail_next(
        domain::test_support::Op::RelayCallJoin,
        domain::ProviderError::Unsupported,
    );
    card_join(&rig, cx, "c1");
    assert!(matches!(state(&rig, cx), CallState::Failed { .. }));
    assert_eq!(here(&rig, cx, "c1"), components::LiveCallHere::Out);
}

#[gpui::test]
fn without_a_call_port_the_card_offers_no_join(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, false);
    live(&rig, cx, "c1");
    assert!(
        !rig.session
            .read_with(cx, |s, _| components::TimelineSource::has_live_call(
                s,
                &cid("c1")
            ))
    );
}

#[gpui::test]
fn join_on_another_call_leaves_this_one_and_joins_it(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    live(&rig, cx, "d1");
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    card_join(&rig, cx, "d1");
    assert_eq!(left(&rig), vec!["c1".to_string()]);
    assert_eq!(provider_left(&rig), 1);
    assert_eq!(state(&rig, cx).active(), Some(&cid("d1")));
    assert_eq!(rig.port.joins.borrow().last().unwrap().0, "d1");
}

#[gpui::test]
fn open_on_the_card_moves_focus_to_the_call_bar(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    rig.session
        .update(cx, |s, _| s.set_parser(Arc::new(CardParser)));
    open_c1(&rig, cx);
    live(&rig, cx, "c1");
    // Still to join: who is there, and Join.
    assert!(cx.debug_bounds("call-card-people").is_some());
    click(cx, "call-card-join");
    report(&rig, cx, CallReport::Connected);
    cx.run_until_parked();
    // In it: no avatars, and the button opens the call bar.
    assert!(cx.debug_bounds("call-card-people").is_none());
    assert!(!bar_focused(&rig, cx));
    click(cx, "call-card-join");
    assert!(bar_focused(&rig, cx));
    assert_eq!(relay_joins(&rig), 1, "no second join");
    rig.session.update(cx, |s, cx| s.leave_call(cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("call-card-people").is_some(),
        "Join is back"
    );
}

#[gpui::test]
fn a_press_on_the_call_bar_keeps_the_composer_focus(cx: &mut TestAppContext) {
    let (rig, cx) = rig(cx, true);
    open_c1(&rig, cx);
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    let composer = rig
        .shell
        .read_with(cx, |s, _| s.composer().cloned().expect("a composer"));
    let handle = composer.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.run_until_parked();

    let bar = cx.debug_bounds("call-bar").expect("the call bar");
    let title = cx.debug_bounds("call-bar-title").expect("the title");
    let edge = gpui::point(bar.origin.x + gpui::px(1.), bar.center().y);
    for at in [edge, title.center()] {
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(cx.update(|window, _| handle.is_focused(window)), "{at:?}");
    }

    // A button still works, and takes the focus.
    click(cx, "call-bar-camera-toggle");
    assert_eq!(rig.port.cameras.borrow().len(), 1);
    assert!(!cx.update(|window, _| handle.is_focused(window)));
}

#[gpui::test]
fn a_failed_second_join_leaves_both_cards_with_join(cx: &mut TestAppContext) {
    use components::LiveCallHere::Out;
    let (rig, cx) = rig(cx, true);
    live(&rig, cx, "d1");
    join_c1(&rig, cx);
    report(&rig, cx, CallReport::Connected);
    rig.fake.fail_next(
        domain::test_support::Op::RelayCallJoin,
        domain::ProviderError::Unsupported,
    );
    card_join(&rig, cx, "d1");
    assert!(matches!(state(&rig, cx), CallState::Failed { .. }));
    assert_eq!(here(&rig, cx, "c1"), Out);
    assert_eq!(here(&rig, cx, "d1"), Out);
}

#[gpui::test]
fn opening_a_thread_closes_the_attendee_list(cx: &mut TestAppContext) {
    let c = Capabilities {
        live_calls: true,
        relay_calls: true,
        call_e2ee: true,
        call_webinars: true,
        ..crate::threads::caps(true, false)
    };
    let port = Rc::new(crate::threads::QuietPort::default());
    let (r, cx) = crate::threads::rig_full(cx, c, None, Some(port.clone()));
    r.fake
        .push_event(ProviderEvent::LiveCallUpdated(live_call("c1")));
    r.fake.set_relay_role(domain::CallRole::Host);
    cx.run_until_parked();
    r.session.update(cx, |s, cx| s.join(cid("c1"), cx));
    cx.run_until_parked();
    let reporter = port.reporter.borrow().clone().expect("bound");
    let call = port.call.get().expect("a join");
    cx.update(|_, cx| reporter.report(call, CallReport::Connected, cx));
    cx.run_until_parked();
    click(cx, "call-bar-attendees");
    assert!(cx.debug_bounds("attendee-panel").is_some());

    crate::threads::open_thread(&r, cx);
    r.shell
        .read_with(cx, |s, _| assert!(s.attendee_panel().is_none()));
    r.session.read_with(cx, |s, _| assert!(!s.attendees_open()));
    // Losing the stage no longer takes the thread down with the list.
    r.fake.push_call_signal(domain::CallSignal::Role {
        user: "u1".into(),
        role: domain::CallRole::Attendee,
        by: Some("u2".into()),
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("thread-title").is_some());
}

fn refuse_next_webinar_op(rig: &Rig) {
    rig.fake.fail_next(
        domain::test_support::Op::Webinar,
        domain::ProviderError::Unsupported,
    );
}

#[gpui::test]
fn a_refused_hand_is_said_on_the_call_bar(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    assert!(cx.debug_bounds("call-bar-webinar-failed").is_none());
    refuse_next_webinar_op(&rig);
    click(cx, "call-bar-hand");
    assert!(cx.debug_bounds("call-bar-webinar-failed").is_some());
    // The next try takes the message away.
    click(cx, "call-bar-hand");
    assert!(cx.debug_bounds("call-bar-webinar-failed").is_none());
}

#[gpui::test]
fn a_refused_leave_of_the_stage_is_said_on_the_call_bar(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    give_role(&rig, cx, "u1", domain::CallRole::Panelist);
    refuse_next_webinar_op(&rig);
    click(cx, "call-bar-step-down");
    assert!(cx.debug_bounds("attendee-panel").is_none());
    assert!(cx.debug_bounds("call-bar-webinar-failed").is_some());
}

#[gpui::test]
fn a_failed_list_read_is_not_an_empty_audience(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Host);
    refuse_next_webinar_op(&rig);
    click(cx, "call-bar-attendees");
    assert!(cx.debug_bounds("attendee-row-u2").is_some(), "the stage");
    assert!(cx.debug_bounds("attendee-error").is_some());
}

#[gpui::test]
fn an_empty_audience_says_so_beside_the_stage(cx: &mut TestAppContext) {
    let (_rig, cx) = moderating(cx, Vec::new());
    assert!(cx.debug_bounds("attendee-row-u2").is_some(), "the stage");
    assert!(cx.debug_bounds("attendee-empty").is_some());
}

#[gpui::test]
fn escape_closes_the_attendee_list(cx: &mut TestAppContext) {
    let (_rig, cx) = moderating(cx, vec![attendee("u3", false)]);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("attendee-panel").is_none());
}

fn composer_focused(rig: &Rig, cx: &mut VisualTestContext) -> bool {
    let composer = rig
        .shell
        .read_with(cx, |s, _| s.composer().cloned().unwrap());
    cx.update(|window, cx| gpui::Focusable::focus_handle(composer.read(cx), cx).is_focused(window))
}

#[gpui::test]
fn an_automatic_close_under_settings_leaves_the_keyboard_there(cx: &mut TestAppContext) {
    let (rig, cx) = moderating(cx, vec![attendee("u3", false)]);
    rig.shell
        .update_in(cx, |s, window, cx| s.open_settings(window, cx));
    cx.run_until_parked();
    give_role(&rig, cx, "u1", domain::CallRole::Attendee);
    assert!(cx.debug_bounds("attendee-panel").is_none());
    assert!(!composer_focused(&rig, cx));
}

#[gpui::test]
fn an_automatic_close_leaves_the_keyboard_where_it_was(cx: &mut TestAppContext) {
    let (rig, cx) = moderating(cx, vec![attendee("u3", false)]);
    let timeline = rig
        .shell
        .read_with(cx, |s, _| s.timeline().cloned().unwrap());
    let handle = timeline.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.run_until_parked();
    give_role(&rig, cx, "u1", domain::CallRole::Attendee);
    assert!(cx.debug_bounds("attendee-panel").is_none());
    assert!(cx.update(|window, _| handle.is_focused(window)));
}

/// The accessibility node of what holds the keyboard, as JSON.
fn focused_node(cx: &mut VisualTestContext) -> String {
    if !cx.update(|w, _| w.is_a11y_active()) {
        cx.simulate_accessibility_activation();
    }
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let json = cx
        .update(|w, _| w.debug_a11y_tree_json())
        .expect("accessibility is active");
    let tree: serde_json::Value = serde_json::from_str(&json).expect("tree dump is json");
    let focus = tree["gpui_focus"].as_str().unwrap_or_default();
    tree["nodes"][focus]["aria"].to_string()
}

/// Tabs until the button whose name holds every one of `words` has the
/// keyboard.
fn tab_to(cx: &mut VisualTestContext, words: &[&str]) {
    let mut seen = Vec::new();
    for _ in 0..12 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        let at = focused_node(cx);
        if words.iter().all(|w| at.contains(w)) {
            return;
        }
        seen.push(at);
    }
    panic!("Tab never reached {words:?}: {seen:?}");
}

fn escape_closes(cx: &mut VisualTestContext) -> bool {
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.debug_bounds("attendee-panel").is_none()
}

#[gpui::test]
fn escape_still_closes_the_list_after_an_action(cx: &mut TestAppContext) {
    let (rig, cx) = moderating(cx, vec![attendee("u3", false)]);
    tab_to(cx, &["More actions for", "U3"]);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("attendee-promote-u3").is_some());
    tab_to(cx, &["Move to stage"]);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        webinar_ops(&rig),
        [role_set("u3", domain::CallRole::Panelist)]
    );
    assert!(escape_closes(cx));
}

#[gpui::test]
fn escape_still_closes_the_list_when_an_invite_button_goes(cx: &mut TestAppContext) {
    let (rig, cx) = moderating(cx, vec![attendee("u3", true)]);
    tab_to(cx, &["Invite", "U3", "to speak"]);
    rig.fake
        .set_call_attendees(vec![attendee_page(vec![attendee("u3", false)])]);
    rig.fake.push_call_signal(domain::CallSignal::Hand {
        user: "u3".into(),
        up: false,
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("attendee-invite-u3").is_none());
    assert!(cx.debug_bounds("attendee-more-u3").is_some());
    assert!(escape_closes(cx));
}

/// A promotion is drawn before the audience is read again, so a person can be
/// in both for a while (or for good, when the read fails).
#[gpui::test]
fn a_person_on_stage_is_left_out_of_the_audience(cx: &mut TestAppContext) {
    let (rig, cx) = moderating(cx, vec![attendee("u2", false), attendee("u3", false)]);
    // Duplicate row ids panic here with the accessibility tree on.
    crate::support::a11y_nodes(cx);
    let panel = rig
        .shell
        .read_with(cx, |s, _| s.attendee_panel().cloned().unwrap());
    let audience: Vec<String> = panel.read_with(cx, |p, _| {
        p.model()
            .attendees
            .iter()
            .map(|a| a.user.to_string())
            .collect()
    });
    assert_eq!(audience, ["u3"]);
}

// ------------------------- the keyboard when a pressed button goes away

fn switcher_open(rig: &Rig, cx: &mut VisualTestContext) -> bool {
    rig.shell.read_with(cx, |s, _| s.switcher().is_some())
}

/// The keyboard is in the composer: typing lands there, and the window's own
/// shortcut works.
fn assert_keyboard_in_composer(rig: &Rig, cx: &mut VisualTestContext) {
    assert!(composer_focused(rig, cx), "the composer has the keyboard");
    cx.simulate_input("a");
    let composer = rig
        .shell
        .read_with(cx, |s, _| s.composer().cloned().unwrap());
    assert_eq!(composer.read_with(cx, |c, cx| c.text(cx).to_string()), "a");
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    assert!(switcher_open(rig, cx), "shortcuts work");
}

/// A panelist who came from the audience.
fn on_stage(cx: &mut TestAppContext) -> (Rig, &mut VisualTestContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    give_role(&rig, cx, "u1", domain::CallRole::Panelist);
    (rig, cx)
}

#[gpui::test]
fn leaving_the_stage_with_the_list_open_keeps_the_keyboard(cx: &mut TestAppContext) {
    let (rig, cx) = on_stage(cx);
    click(cx, "call-bar-attendees");
    assert!(cx.debug_bounds("attendee-panel").is_some());
    click(cx, "call-bar-step-down");
    give_role(&rig, cx, "u1", domain::CallRole::Attendee);
    assert!(cx.debug_bounds("attendee-panel").is_none());
    assert!(cx.debug_bounds("call-bar-step-down").is_none());
    assert_keyboard_in_composer(&rig, cx);
}

#[gpui::test]
fn leaving_the_stage_keeps_the_keyboard(cx: &mut TestAppContext) {
    let (rig, cx) = on_stage(cx);
    click(cx, "call-bar-step-down");
    give_role(&rig, cx, "u1", domain::CallRole::Attendee);
    assert!(cx.debug_bounds("call-bar-step-down").is_none());
    assert_keyboard_in_composer(&rig, cx);
}

#[gpui::test]
fn an_invitation_after_raising_a_hand_keeps_the_keyboard(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    click(cx, "call-bar-hand");
    give_role(&rig, cx, "u1", domain::CallRole::Panelist);
    assert!(cx.debug_bounds("call-bar-hand").is_none());
    assert_keyboard_in_composer(&rig, cx);
}

#[gpui::test]
fn leaving_the_call_with_the_list_open_keeps_the_keyboard(cx: &mut TestAppContext) {
    let (rig, cx) = moderating(cx, vec![attendee("u3", false)]);
    click(cx, "call-bar-leave");
    assert!(cx.debug_bounds("call-bar").is_none());
    assert!(cx.debug_bounds("attendee-panel").is_none());
    assert_keyboard_in_composer(&rig, cx);
}

#[gpui::test]
fn a_call_that_ends_after_a_press_on_its_bar_keeps_the_keyboard(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    click(cx, "call-bar-hand");
    report(&rig, cx, CallReport::Ended);
    assert!(cx.debug_bounds("call-bar").is_none());
    assert_keyboard_in_composer(&rig, cx);
}

/// In a narrow window the list takes the composer's place, so the composer
/// cannot have the keyboard: the list does.
#[gpui::test]
fn a_bar_button_that_goes_in_a_narrow_window_leaves_the_keyboard_in_the_list(
    cx: &mut TestAppContext,
) {
    let (rig, cx) = on_stage(cx);
    click(cx, "call-bar-attendees");
    click(cx, "call-bar-step-down");
    cx.simulate_resize(gpui::size(gpui::px(700.), gpui::px(800.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("main-composer").is_none());
    // A host makes this person a host instead: the list stays.
    give_role(&rig, cx, "u1", domain::CallRole::Host);
    assert!(cx.debug_bounds("call-bar-step-down").is_none());
    assert!(cx.debug_bounds("attendee-panel").is_some());
    assert!(escape_closes(cx));
}

#[gpui::test]
fn a_bar_button_that_goes_leaves_the_keyboard_in_an_open_dialog(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    click(cx, "call-bar-hand");
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    assert!(switcher_open(&rig, cx));
    give_role(&rig, cx, "u1", domain::CallRole::Panelist);
    assert!(cx.debug_bounds("call-bar-hand").is_none());
    assert!(!composer_focused(&rig, cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!switcher_open(&rig, cx));
    assert!(composer_focused(&rig, cx));
}

#[gpui::test]
fn a_bar_button_that_goes_leaves_the_keyboard_in_the_sidebar(cx: &mut TestAppContext) {
    let (rig, cx) = in_webinar(cx, domain::CallRole::Attendee);
    click(cx, "call-bar-hand");
    let button = rig.shell.read_with(cx, |s, _| s.settings_button().clone());
    cx.update(|window, cx| window.focus(&button, cx));
    cx.run_until_parked();
    give_role(&rig, cx, "u1", domain::CallRole::Panelist);
    assert!(cx.debug_bounds("call-bar-hand").is_none());
    assert!(cx.update(|window, _| button.is_focused(window)));
}
