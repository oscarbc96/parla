//! The title bar's search field sits in the middle of the window, whatever the
//! call pill does, and nothing in the bar overlaps. The bar is drawn here on
//! every platform, with the window controls at either end.

use std::rc::Rc;

use app_core::titlebar::{self, BarActions, WindowControls};
use components::{CallBarModel, CallBarPhase, CallPerson, CallPill, MediaState};
use gpui::{
    AppContext as _, Bounds, Entity, IntoElement, Pixels, TestAppContext, VisualTestContext, px,
    size,
};

const T: i64 = 1_800_000_000;

struct Clock;

impl domain::Now for Clock {
    fn now(&self) -> jiff::Timestamp {
        jiff::Timestamp::from_second(T).unwrap()
    }
}

struct Host {
    pill: Option<Entity<CallPill>>,
    controls: WindowControls,
    /// Back and forward have somewhere to go.
    history: bool,
}

impl gpui::Render for Host {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        let noop = || Rc::new(|_: &gpui::ClickEvent, _: &mut gpui::Window, _: &mut gpui::App| {});
        let actions = BarActions {
            back: noop(),
            forward: noop(),
            search: noop(),
            pause: noop(),
            help: noop(),
            can_back: self.history,
            can_forward: self.history,
            paused: false,
            search_label: "Search Example Workspace".into(),
            back_label: "Back".into(),
            forward_label: "Forward".into(),
            pause_label: "Pause".into(),
            help_label: "Help".into(),
            search_key: titlebar::search_key(cx),
        };
        titlebar::bar(
            actions,
            self.pill.clone(),
            self.controls,
            window.viewport_size().width,
            cx,
        )
    }
}

fn person(name: &str) -> CallPerson {
    CallPerson {
        id: name.to_string().into(),
        name: name.to_string().into(),
        speaking: false,
        muted: false,
    }
}

/// A call that started `seconds` ago with `people` others; `None` connects.
fn call(seconds: Option<i64>, people: usize) -> CallBarModel {
    CallBarModel {
        title: "general".into(),
        phase: match seconds {
            Some(_) => CallBarPhase::Live,
            None => CallBarPhase::Loading,
        },
        mic: MediaState::Active,
        camera: MediaState::Inactive,
        participants: people as u32 + 1,
        load_slow: false,
        screen_share_unavailable: false,
        show_window: true,
        people: (0..people).map(|i| person(&format!("Ada {i}"))).collect(),
        devices: None,
        video: None,
        started: seconds.map(|s| T - s),
        channel: true,
        in_window: false,
        mic_lost: None,
        speaker_lost: None,
    }
}

const MAC: WindowControls = WindowControls::MAC;
const RIGHT: WindowControls = WindowControls {
    left: px(0.0),
    right: px(138.0),
};

fn draw(width: f32, cx: &mut VisualTestContext) {
    cx.simulate_resize(size(px(width), px(480.0)));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn at(id: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    cx.debug_bounds(id).unwrap_or_else(|| panic!("{id}"))
}

/// The field is centred and the bar's parts follow each other from left to
/// right between the window controls.
fn check(controls: WindowControls, width: f32, what: &str, cx: &mut VisualTestContext) {
    draw(width, cx);
    let field = at("titlebar-search", cx);
    let off = (field.center().x - px(width / 2.0)).abs();
    assert!(off <= px(1.0), "{what} at {width}: {off:?} off the centre");
    let mut parts = vec!["titlebar-back", "titlebar-forward", "titlebar-search"];
    if cx.debug_bounds("call-pill").is_some() {
        parts.push("call-pill");
    }
    parts.extend(["titlebar-pause", "titlebar-help"]);
    let mut from = controls.left;
    for id in parts {
        let b = at(id, cx);
        assert!(
            b.left() >= from && b.size.width > px(0.0),
            "{what} at {width}: {id} {b:?} starts before {from:?}"
        );
        from = b.right();
    }
    assert!(
        from <= px(width) - controls.right,
        "{what} at {width}: the bar ends at {from:?}"
    );
    if let Some(pill) = cx.debug_bounds("call-pill") {
        // The call's words (whole or gone: what does not fit is clipped),
        // Mute and Leave are always inside it.
        let mut from = pill.left();
        for id in ["call-pill-words", "call-pill-mute", "call-pill-leave"] {
            let b = at(id, cx);
            assert!(
                b.left() >= from
                    && b.right() <= pill.right()
                    && (id == "call-pill-words" || b.size.width > px(0.0)),
                "{what} at {width}: {id} {b:?} in {pill:?}"
            );
            from = b.right();
        }
    }
}

fn sweep(controls: WindowControls, cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(components::NowGlobal(std::sync::Arc::new(Clock)));
    });
    let (host, cx) = cx.add_window_view(|_, _| Host {
        pill: None,
        controls,
        history: true,
    });
    let calls = [
        ("no call", None),
        ("two people", Some(call(Some(372), 1))),
        ("hours", Some(call(Some(3 * 3600 + 372), 14))),
        ("connecting", Some(call(None, 0))),
    ];
    for (what, model) in calls {
        host.update(cx, |h, cx| {
            h.pill = model.map(|m| cx.new(|cx| CallPill::new(m, Some(person("Me")), cx)));
            cx.notify();
        });
        // The minimum width, then up past the widest layout.
        for width in (800..=1500).step_by(12) {
            check(controls, width as f32, what, cx);
        }
    }
}

#[gpui::test]
fn the_search_field_is_centred_with_window_controls_at_the_left(cx: &mut TestAppContext) {
    sweep(MAC, cx);
}

#[gpui::test]
fn the_search_field_is_centred_with_window_controls_at_the_right(cx: &mut TestAppContext) {
    sweep(RIGHT, cx);
}

/// As the window narrows the field and the pill both get smaller; the pill
/// drops its avatars before the field becomes its icon.
#[gpui::test]
fn the_field_and_the_pill_both_shrink(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(components::NowGlobal(std::sync::Arc::new(Clock)));
    });
    let (host, cx) = cx.add_window_view(|_, cx| Host {
        pill: Some(cx.new(|cx| CallPill::new(call(Some(372), 3), Some(person("Me")), cx))),
        controls: MAC,
        history: true,
    });
    let widths = |width: f32, cx: &mut VisualTestContext| {
        draw(width, cx);
        (
            at("titlebar-search", cx).size.width,
            at("call-pill", cx).size.width,
        )
    };
    let wide = widths(1400.0, cx);
    assert_eq!(wide.0, themes::metrics::LAYOUT_TITLEBAR_SEARCH);
    assert!(cx.debug_bounds("call-pill-avatars").is_some());
    let medium = widths(1000.0, cx);
    let narrow = widths(800.0, cx);
    assert!(
        wide.0 > medium.0 && medium.0 > narrow.0,
        "{wide:?} {medium:?} {narrow:?}"
    );
    assert!(
        wide.1 > medium.1 && medium.1 > narrow.1,
        "{wide:?} {medium:?} {narrow:?}"
    );
    assert!(cx.debug_bounds("call-pill-avatars").is_none());
    assert!(
        cx.debug_bounds("titlebar-search-kbd").is_some(),
        "still a field at the minimum window width"
    );
    // Window controls at the right leave no room for the field: its icon stays.
    host.update(cx, |h, cx| {
        h.controls = RIGHT;
        cx.notify();
    });
    let icon = widths(800.0, cx);
    assert_eq!(icon.0, themes::metrics::LAYOUT_TITLEBAR_BUTTON);
    assert!(cx.debug_bounds("titlebar-search-icon").is_some());
    assert!(cx.debug_bounds("titlebar-search-kbd").is_none());
}

/// The pill's time, or the words of a call that is still connecting, are whole
/// at every width in every language.
fn no_cut_words(locale: &str, cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog()],
            i18n::LocalePref::Code(locale.parse().unwrap()),
        );
        cx.set_global(components::NowGlobal(std::sync::Arc::new(Clock)));
    });
    let (host, cx) = cx.add_window_view(|_, _| Host {
        pill: None,
        controls: MAC,
        history: true,
    });
    let mut bad = Vec::new();
    for (what, model) in [
        ("two people", call(Some(372), 1)),
        ("hours", call(Some(3 * 3600 + 372), 14)),
        ("connecting", call(None, 0)),
    ] {
        host.update(cx, |h, cx| {
            h.pill = Some(cx.new(|cx| CallPill::new(model, Some(person("Me")), cx)));
            cx.notify();
        });
        draw(1500.0, cx);
        let whole = at("call-pill-time", cx).size.width;
        for width in (800..=1500).step_by(12) {
            draw(width as f32, cx);
            let now = at("call-pill-time", cx).size.width;
            if now + px(0.5) < whole {
                bad.push(format!("{what} at {width}: {now:?} of {whole:?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{locale}: {bad:#?}");
}

#[gpui::test]
fn the_pill_words_are_whole_in_english(cx: &mut TestAppContext) {
    no_cut_words("en", cx);
}

#[gpui::test]
fn the_pill_words_are_whole_in_spanish(cx: &mut TestAppContext) {
    no_cut_words("es", cx);
}

#[gpui::test]
fn the_pill_words_are_whole_in_catalan(cx: &mut TestAppContext) {
    no_cut_words("ca", cx);
}

/// Assistive technology is told that back or forward has nowhere to go.
#[gpui::test]
fn back_and_forward_say_when_they_are_disabled(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (host, cx) = cx.add_window_view(|_, _| Host {
        pill: None,
        controls: MAC,
        history: false,
    });
    cx.simulate_accessibility_activation();
    let disabled = |label: &str, cx: &mut VisualTestContext| {
        cx.update(|w, _| w.refresh());
        cx.run_until_parked();
        let json = cx
            .update(|w, _| w.debug_a11y_tree_json())
            .expect("accessibility is active");
        let tree: serde_json::Value = serde_json::from_str(&json).unwrap();
        tree["nodes"]
            .as_object()
            .expect("nodes")
            .values()
            .map(|n| n["aria"].clone())
            .find(|n| n["role"] == "Button" && n["label"] == label)
            .unwrap_or_else(|| panic!("no button {label}: {tree:#}"))["disabled"]
            == true
    };
    assert!(disabled("Back", cx));
    assert!(disabled("Forward", cx));
    host.update(cx, |h, cx| {
        h.history = true;
        cx.notify();
    });
    assert!(!disabled("Back", cx));
    assert!(!disabled("Forward", cx));
}
