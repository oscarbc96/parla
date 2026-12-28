//! The attendee panel of a webinar's stage, on its own.

use components::{AttendeeLoad, AttendeePanel, AttendeePanelModel, WebinarPerson};
use gpui::{TestAppContext, VisualTestContext};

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
