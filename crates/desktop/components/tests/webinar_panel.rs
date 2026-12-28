//! The attendee panel of a webinar's stage, on its own.

use std::cell::RefCell;
use std::rc::Rc;

use components::{
    AttendeeLoad, AttendeePanel, AttendeePanelEvent, AttendeePanelModel, WebinarPerson,
};
use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};

fn person(user: &str, on_stage: bool) -> WebinarPerson {
    WebinarPerson {
        user: user.to_string().into(),
        name: user.to_uppercase().into(),
        on_stage,
        ..WebinarPerson::default()
    }
}

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

#[gpui::test]
fn a_loading_audience_is_said_beside_the_stage(cx: &mut TestAppContext) {
    setup(cx);
    let model = AttendeePanelModel {
        load: AttendeeLoad::Loading,
        stage: vec![person("u1", true)],
        ..AttendeePanelModel::default()
    };
    let (_panel, cx) = cx.add_window_view(move |_, cx| AttendeePanel::new(model, cx));
    assert!(drawn(cx, "attendee-row-u1"));
    assert!(drawn(cx, "attendee-loading"));
}

#[gpui::test]
fn focus_stays_on_a_person_when_the_rows_shift(cx: &mut TestAppContext) {
    setup(cx);
    let model = AttendeePanelModel {
        load: AttendeeLoad::Ready,
        audience: 2,
        attendees: vec![person("u3", false), person("u4", false)],
        moderate: true,
        ..AttendeePanelModel::default()
    };
    let shifted = {
        let mut m = model.clone();
        m.attendees[0].hand = true;
        m
    };
    let (panel, cx) = cx.add_window_view(move |_, cx| AttendeePanel::new(model, cx));
    cx.run_until_parked();
    // Close, then More of u3, then More of u4.
    for _ in 0..3 {
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
    }
    cx.simulate_keystrokes("enter");
    assert!(drawn(cx, "attendee-promote-u4"));
    // u3 raises a hand: a heading appears above u4.
    panel.update(cx, |p, cx| p.set_model(shifted, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    assert!(!drawn(cx, "attendee-promote-u4"));
}

const MANY: usize = 60;

type Events = Rc<RefCell<Vec<AttendeePanelEvent>>>;

/// The panel with the keyboard and more people than fit; their hands are up,
/// so Enter on a person's button names them in an `Invite`.
fn crowd(
    cx: &mut TestAppContext,
    moderate: bool,
) -> (Entity<AttendeePanel>, Events, &mut VisualTestContext) {
    setup(cx);
    let model = AttendeePanelModel {
        load: AttendeeLoad::Ready,
        audience: MANY as u32,
        attendees: (1..=MANY)
            .map(|n| WebinarPerson {
                hand: true,
                ..person(&format!("p{n}"), false)
            })
            .collect(),
        moderate,
        ..AttendeePanelModel::default()
    };
    let (panel, cx) = cx.add_window_view(move |_, cx| AttendeePanel::new(model, cx));
    let events = Events::default();
    let seen = events.clone();
    cx.update(|window, cx| {
        cx.subscribe(&panel, move |_, ev: &AttendeePanelEvent, _| {
            seen.borrow_mut().push(ev.clone())
        })
        .detach();
        let handle = panel.focus_handle(cx);
        window.focus(&handle, cx);
    });
    assert!(drawn(cx, "attendee-row-p1"));
    assert!(!drawn(cx, "attendee-row-p60"), "more people than fit");
    (panel, events, cx)
}

fn press(cx: &mut VisualTestContext, key: &str, times: usize) {
    for _ in 0..times {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
    }
}

fn invited(events: &Events) -> Option<String> {
    match events.borrow().last() {
        Some(AttendeePanelEvent::Invite(u)) => Some(u.to_string()),
        _ => None,
    }
}

#[gpui::test]
fn tab_reaches_the_last_person_and_shift_tab_comes_back(cx: &mut TestAppContext) {
    let (_panel, events, cx) = crowd(cx, true);
    // Close, then a button for each person.
    press(cx, "tab", 1 + MANY);
    assert!(drawn(cx, "attendee-row-p60"), "the list scrolled");
    press(cx, "enter", 1);
    assert_eq!(invited(&events).as_deref(), Some("p60"));

    press(cx, "shift-tab", MANY - 1);
    assert!(drawn(cx, "attendee-row-p1"), "and back");
    press(cx, "enter", 1);
    assert_eq!(invited(&events).as_deref(), Some("p1"));

    press(cx, "shift-tab", 1);
    press(cx, "enter", 1);
    assert_eq!(events.borrow().last(), Some(&AttendeePanelEvent::Close));
}

#[gpui::test]
fn arrows_home_and_end_move_between_people(cx: &mut TestAppContext) {
    let (_panel, events, cx) = crowd(cx, true);
    press(cx, "down", 2);
    press(cx, "enter", 1);
    assert_eq!(invited(&events).as_deref(), Some("p2"));
    press(cx, "end", 1);
    assert!(drawn(cx, "attendee-row-p60"));
    press(cx, "enter", 1);
    assert_eq!(invited(&events).as_deref(), Some("p60"));
    press(cx, "up", 1);
    press(cx, "enter", 1);
    assert_eq!(invited(&events).as_deref(), Some("p59"));
    press(cx, "home", 1);
    press(cx, "enter", 1);
    assert_eq!(invited(&events).as_deref(), Some("p1"));
}

/// The actions "More" opens under the last person are below the edge too.
#[gpui::test]
fn tab_reaches_the_actions_of_the_last_person(cx: &mut TestAppContext) {
    let (panel, events, cx) = crowd(cx, true);
    panel.update(cx, |p, cx| {
        let mut m = p.model().clone();
        m.attendees.iter_mut().for_each(|a| a.hand = false);
        p.set_model(m, cx);
    });
    press(cx, "end", 1);
    press(cx, "enter", 1);
    press(cx, "tab", 1);
    assert!(drawn(cx, "attendee-promote-p60"));
    press(cx, "enter", 1);
    assert_eq!(invited(&events).as_deref(), Some("p60"));
}

/// A panelist's list has no buttons: the arrows scroll it.
#[gpui::test]
fn a_panelist_reads_the_whole_list_with_the_arrows(cx: &mut TestAppContext) {
    let (_panel, _events, cx) = crowd(cx, false);
    press(cx, "down", MANY);
    assert!(drawn(cx, "attendee-row-p60"));
    press(cx, "up", MANY);
    assert!(drawn(cx, "attendee-row-p1"));
    press(cx, "end", 1);
    assert!(drawn(cx, "attendee-row-p60"));
    press(cx, "home", 1);
    assert!(drawn(cx, "attendee-row-p1"));
}
