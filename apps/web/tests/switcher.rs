//! The quick switcher: a shortcut opens it, typing filters, a choice opens a
//! conversation (the address follows) or a person's direct message, which is
//! asked of the provider once when it does not exist yet.

use std::sync::{Arc, Mutex};

use components::DeleteMessage;
use components::{PickerDelegate as _, Toasts};
use domain::test_support::{Call, FakeProvider, Op, cid, conv, member, mid, uid};
use domain::{Capabilities, ChatProvider, ConversationKind, Message, ProviderError, ProviderEvent};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
use parla_web::{Route, Shell, ShellEvent, WebSession};

struct Rig {
    shell: Entity<Shell>,
    fake: Arc<FakeProvider>,
    seen: Arc<Mutex<Vec<ShellEvent>>>,
}

fn rig(cx: &mut TestAppContext, direct: bool) -> (Rig, &mut VisualTestContext) {
    rig_with(cx, direct, 0, true)
}

/// `extra` more channels; `route` opens the first one (else nothing is open).
fn rig_with(
    cx: &mut TestAppContext,
    direct: bool,
    extra: usize,
    route: bool,
) -> (Rig, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
        open_direct: direct,
        delete: true,
        ..Capabilities::default()
    });
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Bruno"));
    p.add_member(member("u3", "Carla"));
    p.add_member(member("u4", "Dani"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    let mut dm = conv("d2", "");
    dm.kind = ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    p.add_conversation(dm);
    for i in 0..extra {
        p.add_conversation(conv(&format!("x{i}"), &format!("extra{i}")));
    }
    p.add_messages(
        &cid("c1"),
        vec![Message::new(
            mid("c1", "1.000001"),
            Some(uid("u1")),
            Arc::from("hello"),
        )],
    );
    let fake = Arc::new(p);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let session = cx.new(|cx| WebSession::start(provider, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(session, "w1".into(), window, cx));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&shell, move |_, ev: &ShellEvent, _| {
            log.lock().unwrap().push(ev.clone())
        })
        .detach();
    });
    if route {
        // The first conversation is open with the keyboard in its composer.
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
    }
    cx.draw(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        gpui::size(gpui::px(1200.), gpui::px(800.)),
        |_, _| gpui::div(),
    );
    if route {
        // The initial route leaves the keyboard in the composer.
        assert!(composer_focused(&shell, cx));
    }
    seen.lock().unwrap().clear();
    (Rig { shell, fake, seen }, cx)
}

fn composer_focused(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    let composer = shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    cx.update(|window, cx| gpui::Focusable::focus_handle(composer.read(cx), cx).is_focused(window))
}

fn open_switcher(r: &Rig, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_some()));
}

fn shown(r: &Rig, cx: &mut VisualTestContext) -> Vec<String> {
    let picker = r.shell.read_with(cx, |s, _| s.switcher().cloned().unwrap());
    picker.read_with(cx, |p, _| {
        p.delegate()
            .matches()
            .iter()
            .map(|i| i.label.to_string())
            .collect()
    })
}

fn opens(f: &FakeProvider) -> usize {
    f.calls()
        .iter()
        .filter(|c| matches!(c, Call::OpenDirect(_)))
        .count()
}

fn toasts(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| {
        Toasts::target(cx)
            .map(|t| {
                t.read(cx)
                    .visible()
                    .iter()
                    .map(|s| s.title.to_string())
                    .collect()
            })
            .unwrap_or_default()
    })
}

#[gpui::test]
fn the_shortcut_opens_it_and_escape_gives_the_composer_the_keyboard(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
    open_switcher(&r, cx);
    assert!(!composer_focused(&r.shell, cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
    assert!(composer_focused(&r.shell, cx));
}

#[gpui::test]
fn the_shortcut_again_closes_it(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    open_switcher(&r, cx);
    cx.simulate_keystrokes("secondary-k");
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
}

#[gpui::test]
fn typing_filters(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    open_switcher(&r, cx);
    assert_eq!(shown(&r, cx).len(), 5);
    cx.simulate_input("rand");
    assert_eq!(shown(&r, cx), ["random"]);
}

#[gpui::test]
fn enter_on_a_channel_opens_it_and_moves_the_address(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    open_switcher(&r, cx);
    cx.simulate_input("rand");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
    assert_eq!(
        r.shell.read_with(cx, |s, _| s.conversation().cloned()),
        Some(cid("c2"))
    );
    assert_eq!(
        *r.seen.lock().unwrap(),
        [ShellEvent::Navigated(Route::Conversation {
            ws: "w1".into(),
            conv: "c2".into()
        })]
    );
    assert!(composer_focused(&r.shell, cx));
}

#[gpui::test]
fn a_person_with_a_direct_message_opens_it_without_a_call(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    open_switcher(&r, cx);
    cx.simulate_input("Bruno");
    assert_eq!(shown(&r, cx), ["Bruno"]);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        r.shell.read_with(cx, |s, _| s.conversation().cloned()),
        Some(cid("d2"))
    );
    assert_eq!(opens(&r.fake), 0);
}

#[gpui::test]
fn a_person_without_one_makes_one_call_and_opens_it_when_it_arrives(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    open_switcher(&r, cx);
    cx.simulate_input("Carla");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(opens(&r.fake), 1);
    assert!(r.fake.calls().contains(&Call::OpenDirect(uid("u3"))));
    assert_eq!(
        r.shell.read_with(cx, |s, _| s.conversation().cloned()),
        Some(cid("dm-u3"))
    );
    assert_eq!(
        *r.seen.lock().unwrap(),
        [ShellEvent::Navigated(Route::Conversation {
            ws: "w1".into(),
            conv: "dm-u3".into()
        })]
    );
}

#[gpui::test]
fn a_failed_direct_message_says_so_and_stays_put(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake
        .fail_next(Op::OpenDirect, ProviderError::Other("no".into()));
    open_switcher(&r, cx);
    let before = r.fake.request_count();
    cx.simulate_input("Carla");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    // A failed call is not logged as a call, but it was one request.
    assert_eq!(r.fake.request_count(), before + 1);
    assert_eq!(
        r.shell.read_with(cx, |s, _| s.conversation().cloned()),
        Some(cid("c1"))
    );
    assert_eq!(toasts(cx).len(), 1);
    assert!(r.seen.lock().unwrap().is_empty());
}

#[gpui::test]
fn without_the_capability_people_without_a_direct_message_are_hidden(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, false);
    open_switcher(&r, cx);
    cx.simulate_input("Carla");
    assert!(shown(&r, cx).is_empty());
    cx.simulate_keystrokes("backspace backspace backspace backspace backspace");
    cx.simulate_input("Bruno");
    assert_eq!(shown(&r, cx), ["Bruno"]);
}

fn blur(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.blur(cx));
}

fn conversation(r: &Rig, cx: &mut VisualTestContext) -> Option<domain::ConversationId> {
    r.shell.read_with(cx, |s, _| s.conversation().cloned())
}

fn pick_person(r: &Rig, cx: &mut VisualTestContext, name: &str) {
    open_switcher(r, cx);
    cx.simulate_input(name);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

#[gpui::test]
fn the_search_field_opens_it(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    blur(cx);
    let b = cx.debug_bounds("sidebar-search").expect("search field");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(composer_focused(&r.shell, cx));
}

#[gpui::test]
fn the_shortcut_works_before_anything_is_open(cx: &mut TestAppContext) {
    let (r, cx) = rig_with(cx, true, 0, false);
    assert!(r.shell.read_with(cx, |s, _| s.conversation().is_none()));
    open_switcher(&r, cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
}

#[gpui::test]
fn the_shortcut_works_after_the_conversation_changed(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let session = r.shell.read_with(cx, |s, _| s.session().clone());
    session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    assert!(composer_focused(&r.shell, cx));
    open_switcher(&r, cx);
}

#[gpui::test]
fn a_second_pick_while_one_is_pending_wins(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake.hold(Op::OpenDirect);
    pick_person(&r, cx, "Carla");
    pick_person(&r, cx, "Dani");
    assert_eq!(opens(&r.fake), 2);
    r.fake.release();
    cx.run_until_parked();
    assert_eq!(conversation(&r, cx), Some(cid("dm-u4")));
    assert_eq!(
        *r.seen.lock().unwrap(),
        [ShellEvent::Navigated(Route::Conversation {
            ws: "w1".into(),
            conv: "dm-u4".into()
        })]
    );
    assert!(composer_focused(&r.shell, cx));
}

#[gpui::test]
fn a_stale_answer_adds_the_conversation_but_does_not_navigate(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake.hold(Op::OpenDirect);
    pick_person(&r, cx, "Carla");
    pick_person(&r, cx, "Dani");
    r.fake.release_newest();
    cx.run_until_parked();
    assert_eq!(conversation(&r, cx), Some(cid("dm-u4")));
    r.fake.release();
    cx.run_until_parked();
    assert_eq!(conversation(&r, cx), Some(cid("dm-u4")));
    assert_eq!(r.seen.lock().unwrap().len(), 1);
    let session = r.shell.read_with(cx, |s, _| s.session().clone());
    assert_eq!(
        session.read_with(cx, |s, _| s.direct_with(&uid("u3"))),
        Some(cid("dm-u3"))
    );
}

#[gpui::test]
fn an_answer_after_going_elsewhere_does_not_pull_you_back(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake.hold(Op::OpenDirect);
    pick_person(&r, cx, "Carla");
    let session = r.shell.read_with(cx, |s, _| s.session().clone());
    session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    r.seen.lock().unwrap().clear();
    r.fake.release();
    cx.run_until_parked();
    assert_eq!(conversation(&r, cx), Some(cid("c2")));
    assert!(r.seen.lock().unwrap().is_empty());
    assert_eq!(
        session.read_with(cx, |s, _| s.direct_with(&uid("u3"))),
        Some(cid("dm-u3"))
    );
}

#[gpui::test]
fn an_answer_under_the_settings_panel_leaves_the_keyboard_there(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake.hold(Op::OpenDirect);
    pick_person(&r, cx, "Carla");
    r.shell
        .update_in(cx, |s, window, cx| s.open_settings(window, cx));
    cx.run_until_parked();
    r.fake.release();
    cx.run_until_parked();
    assert_eq!(conversation(&r, cx), Some(cid("dm-u3")));
    assert!(!composer_focused(&r.shell, cx));
}

#[gpui::test]
fn a_failed_pick_does_not_grab_the_keyboard_later(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake
        .fail_next(Op::OpenDirect, ProviderError::Other("no".into()));
    pick_person(&r, cx, "Carla");
    // The keyboard goes to the timeline; an unrelated notify must not take it.
    let t = r.shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
    let h = t.read_with(cx, |t, cx| t.focus_handle(cx));
    cx.update(|w, cx| w.focus(&h, cx));
    let session = r.shell.read_with(cx, |s, _| s.session().clone());
    session.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    assert!(cx.update(|w, _| h.is_focused(w)));
    assert!(!composer_focused(&r.shell, cx));
}

#[gpui::test]
fn going_home_drops_a_direct_message_still_on_its_way(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake.hold(Op::OpenDirect);
    pick_person(&r, cx, "Carla");
    r.shell.update(cx, |s, cx| s.set_route(&Route::Home, cx));
    cx.run_until_parked();
    r.seen.lock().unwrap().clear();
    r.fake.release();
    cx.run_until_parked();
    assert_eq!(conversation(&r, cx), None);
    assert!(r.seen.lock().unwrap().is_empty());
}

#[gpui::test]
fn going_home_with_settings_open_leaves_the_keyboard_in_the_panel(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.shell
        .update_in(cx, |s, window, cx| s.open_settings(window, cx));
    cx.run_until_parked();
    let panel = r
        .shell
        .read_with(cx, |s, _| s.settings_panel().cloned().unwrap());
    let h = panel.read_with(cx, |p, _| p.focus_handle().clone());
    assert!(cx.update(|w, _| h.is_focused(w)));
    r.shell.update(cx, |s, cx| s.set_route(&Route::Home, cx));
    cx.run_until_parked();
    assert_eq!(conversation(&r, cx), None);
    assert!(cx.update(|w, _| h.is_focused(w)));
}

#[gpui::test]
fn a_press_of_any_button_on_blank_space_keeps_the_composer_focus(cx: &mut TestAppContext) {
    for button in [
        gpui::MouseButton::Left,
        gpui::MouseButton::Right,
        gpui::MouseButton::Middle,
    ] {
        let (r, cx) = rig(cx, true);
        // The corner of the sidebar's footer: no view there takes focus.
        let at = gpui::point(gpui::px(2.0), gpui::px(1078.0));
        cx.simulate_mouse_down(at, button, gpui::Modifiers::none());
        cx.simulate_mouse_up(at, button, gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(composer_focused(&r.shell, cx), "{button:?}");
    }
}

#[gpui::test]
fn the_shortcut_does_nothing_with_settings_open(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.shell
        .update_in(cx, |s, window, cx| s.open_settings(window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
}

#[gpui::test]
fn the_shortcut_does_nothing_with_the_delete_confirm_open(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let t = r.shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
    let h = t.read_with(cx, |t, cx| t.focus_handle(cx));
    cx.update(|w, cx| w.focus(&h, cx));
    t.update(cx, |t, cx| t.select(Some(mid("c1", "1.000001")), cx));
    cx.dispatch_action(DeleteMessage);
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.delete_dialog().is_some()));
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
    assert!(r.shell.read_with(cx, |s, _| s.delete_dialog().is_some()));
}

#[gpui::test]
fn the_pane_changing_under_it_closes_it(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    open_switcher(&r, cx);
    let session = r.shell.read_with(cx, |s, _| s.session().clone());
    session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
    assert!(composer_focused(&r.shell, cx));
}

#[gpui::test]
fn recents_are_listed_newest_first(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let session = r.shell.read_with(cx, |s, _| s.session().clone());
    for c in ["c2", "d2", "c1"] {
        session.update(cx, |s, cx| s.open(cid(c), cx));
        cx.run_until_parked();
    }
    open_switcher(&r, cx);
    // Sections: channels, people, then what was opened lately.
    let mut all = shown(&r, cx);
    // The people without a direct message come in no set order.
    all[..2].sort();
    assert_eq!(all, ["Carla", "Dani", "general", "Bruno", "random"]);
}

#[gpui::test]
fn recents_keep_the_newest_twenty(cx: &mut TestAppContext) {
    let (r, cx) = rig_with(cx, true, 22, true);
    let session = r.shell.read_with(cx, |s, _| s.session().clone());
    for i in 0..22 {
        session.update(cx, |s, cx| s.open(cid(&format!("x{i}")), cx));
        cx.run_until_parked();
    }
    open_switcher(&r, cx);
    let picker = r.shell.read_with(cx, |s, _| s.switcher().cloned().unwrap());
    let recent: Vec<String> = picker.read_with(cx, |p, _| {
        p.delegate()
            .matches()
            .iter()
            .filter(|i| i.group == components::SwitchGroup::Recent)
            .map(|i| i.label.to_string())
            .collect()
    });
    assert_eq!(recent.len(), 20);
    assert_eq!(recent[0], "extra21");
    assert_eq!(recent[19], "extra2");
}
