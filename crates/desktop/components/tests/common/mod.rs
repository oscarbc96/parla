//! Shared helpers of the components tests.
//!
//! Both test targets (`it` and `icon_alloc`) could declare `mod common` and
//! compile all of it, so a helper only one uses may sit unused in the other.
#![allow(dead_code)]

use i18n::{LocalePref, LocaleSet, Localizer, chain};

/// A localizer for `code` (falling back to English), with the components catalog.
#[allow(dead_code)]
pub fn localizer(code: &str) -> Localizer {
    let pref = LocalePref::Code(code.parse().expect("language tag"));
    Localizer::new(
        chain(&pref, &[], LocaleSet::embedded()),
        &[components::catalog()],
    )
    .expect("catalogs build")
}

#[allow(dead_code)]
pub fn en() -> Localizer {
    localizer("en")
}

/// Turns accessibility on for `vcx`'s window, draws it again and returns its
/// accessibility tree as `(role, label)` pairs, the role as AccessKit names
/// it (`"Button"`) and the label empty when the node has none.
pub fn a11y_nodes(vcx: &mut gpui::VisualTestContext) -> Vec<(String, String)> {
    if !vcx.update(|w, _| w.is_a11y_active()) {
        vcx.simulate_accessibility_activation();
    }
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
    let json = vcx
        .update(|w, _| w.debug_a11y_tree_json())
        .expect("accessibility is active");
    let tree: serde_json::Value = serde_json::from_str(&json).expect("tree dump is json");
    tree["nodes"]
        .as_object()
        .expect("nodes")
        .values()
        .map(|n| {
            let aria = &n["aria"];
            let s = |k: &str| aria[k].as_str().unwrap_or_default().to_string();
            (s("role"), s("label"))
        })
        .collect()
}

/// How many Tab, TabList and Button nodes the tree holds: what the emoji and
/// GIF pickers add to it.
pub fn picker_nodes(vcx: &mut gpui::VisualTestContext) -> [usize; 3] {
    let nodes = a11y_nodes(vcx);
    ["Tab", "TabList", "Button"].map(|role| nodes.iter().filter(|(r, _)| r == role).count())
}

/// Whether `nodes` holds a node with `role` named `label`.
pub fn has_node(nodes: &[(String, String)], role: &str, label: &str) -> bool {
    nodes.iter().any(|(r, l)| r == role && l == label)
}

/// The names of the menu items (plain, radio or checkbox) in `vcx`'s
/// accessibility tree, sorted. Panics if any has no name.
pub fn menu_item_names(vcx: &mut gpui::VisualTestContext) -> Vec<String> {
    let nodes = a11y_nodes(vcx);
    let mut names: Vec<String> = nodes
        .iter()
        .filter(|(role, _)| role.starts_with("MenuItem"))
        .map(|(_, name)| name.clone())
        .collect();
    assert!(
        names.iter().all(|n| !n.is_empty()),
        "unnamed menu items: {names:?}"
    );
    names.sort();
    names
}

/// The buttons in `vcx`'s accessibility tree as `(label, pressable)`,
/// `pressable` when assistive technology can press it.
pub fn a11y_buttons(vcx: &mut gpui::VisualTestContext) -> Vec<(String, bool)> {
    a11y_nodes(vcx);
    let json = vcx
        .update(|w, _| w.debug_a11y_tree_json())
        .expect("accessibility is active");
    let tree: serde_json::Value = serde_json::from_str(&json).expect("tree dump is json");
    tree["nodes"]
        .as_object()
        .expect("nodes")
        .values()
        .map(|n| &n["aria"])
        .filter(|a| a["role"].as_str() == Some("Button"))
        .map(|a| {
            let pressable = a["on_action"]
                .as_array()
                .is_some_and(|x| x.iter().any(|x| x.as_str() == Some("Click")));
            (
                a["label"].as_str().unwrap_or_default().to_string(),
                pressable,
            )
        })
        .collect()
}

/// Applies a dark theme whose `style` holds `style` and draws the windows
/// again.
pub fn apply_theme(cx: &mut gpui::App, style: &str) {
    let dir = tempfile::tempdir().expect("temp dir");
    let file = format!(
        r#"{{ "name": "Sized", "themes": [ {{ "name": "Sized", "appearance": "dark",
             "style": {{ {style} }} }} ] }}"#
    );
    std::fs::write(dir.path().join("sized.json"), file).expect("theme file");
    let mut settings = settings::Settings::default();
    themes::init(cx, &settings);
    let registry = themes::ThemeRegistry::global(cx);
    assert!(themes::load_user_themes(&registry, dir.path()).is_empty());
    settings.theme.mode = settings::ThemeMode::Dark;
    settings.theme.dark = "Sized".into();
    themes::apply(cx, &settings);
    cx.refresh_windows();
}

/// How many animation frames the window asks for now: the frame a real
/// platform would have delivered runs, the window is drawn again from scratch
/// and the next-frame requests are counted. A stepped animation (spinner,
/// typing dots) wakes on a timer instead, so count its renders for those.
pub fn frames_requested(vcx: &mut gpui::VisualTestContext) -> usize {
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.simulate_next_frame(cx);
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
    vcx.update(|w, cx| w.simulate_next_frame(cx))
}

/// Lets the pointer rest where it is: the hover bar's delay and fade pass and
/// the window is drawn again.
pub fn rest(vcx: &mut gpui::VisualTestContext) {
    for _ in 0..2 {
        vcx.run_until_parked();
        vcx.executor()
            .advance_clock(themes::metrics::DURATION_FAST * 2);
        vcx.run_until_parked();
        vcx.update(|w, cx| {
            w.refresh();
            w.draw(cx).clear(cx);
        });
    }
}

/// Whether a quad painted under `at` has exactly `colour` as its background.
pub fn painted_under(
    vcx: &mut gpui::VisualTestContext,
    at: gpui::Point<gpui::Pixels>,
    colour: gpui::Hsla,
) -> bool {
    vcx.update(|w, _| {
        let scale = w.scale_factor();
        let (x, y) = (f32::from(at.x) * scale, f32::from(at.y) * scale);
        let full = gpui::Background::from(colour);
        w.painted_quads().iter().any(|q| {
            let b = q.bounds;
            q.background == full
                && (b.origin.x.0..b.origin.x.0 + b.size.width.0).contains(&x)
                && (b.origin.y.0..b.origin.y.0 + b.size.height.0).contains(&y)
        })
    })
}

/// Asserts the window asks for no more animation frames.
pub fn assert_no_frames(vcx: &mut gpui::VisualTestContext) {
    assert_eq!(frames_requested(vcx), 0, "frames still requested");
}

/// How a test window moves: live, or one of the two ways it holds still.
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Live,
    Reduced,
    Frozen,
}

impl Mode {
    /// Call before the view is made.
    pub fn apply(self, cx: &mut gpui::TestAppContext) {
        match self {
            Mode::Live => {}
            Mode::Reduced => cx.update(|cx| cx.set_reduce_motion(true)),
            Mode::Frozen => cx.update(|cx| components::set_motion(cx, components::Motion::Frozen)),
        }
    }
}

/// Moves the test clock on by `by` and draws the window from scratch.
pub fn advance(vcx: &mut gpui::VisualTestContext, by: std::time::Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

/// Past every popup animation (`motion.duration.fast`).
pub fn settle(vcx: &mut gpui::VisualTestContext) {
    advance(
        vcx,
        themes::metrics::DURATION_FAST + std::time::Duration::from_millis(1),
    );
}

/// Past the end of a `base` animation.
pub fn past_base() -> std::time::Duration {
    themes::metrics::DURATION_BASE + std::time::Duration::from_millis(1)
}

pub fn top_of(vcx: &mut gpui::VisualTestContext, selector: &'static str) -> gpui::Pixels {
    vcx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
        .origin
        .y
}

/// Just opened, the card with a border around `selector` is painted at its full
/// size: it rises and does not grow.
pub fn assert_does_not_grow(vcx: &mut gpui::VisualTestContext, selector: &'static str) {
    advance(vcx, themes::metrics::DURATION_FAST / 8);
    let opening = painted_box(vcx, selector, None).size;
    settle(vcx);
    assert_eq!(painted_box(vcx, selector, None).size, opening);
}

/// What the last frame painted around the middle of the element `selector` in
/// `ground` (whatever its opacity) or, for `None`, with a border: where the
/// smallest such quad is, in layout pixels.
pub fn painted_box(
    vcx: &mut gpui::VisualTestContext,
    selector: &'static str,
    ground: Option<gpui::Hsla>,
) -> gpui::Bounds<gpui::Pixels> {
    let at = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
        .center();
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    quads
        .into_iter()
        .filter(|q| match ground {
            Some(want) => q
                .background
                .as_solid()
                .is_some_and(|c| (c.h, c.s, c.l) == (want.h, want.s, want.l)),
            None => q.border_widths.top.0 > 0.0,
        })
        .map(|q| q.bounds.map(|v| gpui::px(v.0 / scale)))
        .filter(|b| b.contains(&at))
        .min_by(|a, b| a.size.width.cmp(&b.size.width))
        .unwrap_or_else(|| panic!("{selector} is not painted at {at:?}"))
}

/// The hello of an empty view, drawn on its first frame just before the call:
/// `selector` rises 4 px into place over `base` (live) or is in place at once,
/// then asks for no frame, and drawing again (a theme change) does not replay.
pub fn assert_hello(vcx: &mut gpui::VisualTestContext, selector: &'static str, mode: Mode) {
    let first = top_of(vcx, selector);
    advance(vcx, past_base());
    let end = top_of(vcx, selector);
    let rise = match mode {
        Mode::Live => themes::metrics::SPACE_2,
        _ => themes::metrics::SPACE_0,
    };
    assert_eq!(first - end, rise, "{selector}");
    assert_no_frames(vcx);
    vcx.update(|_, cx| cx.refresh_windows());
    advance(vcx, std::time::Duration::ZERO);
    assert_eq!(top_of(vcx, selector), end, "{selector} replayed");
    assert_no_frames(vcx);
}

/// Half way through the fade that replaces a skeleton.
pub fn mid_fade() -> std::time::Duration {
    themes::metrics::DURATION_FAST / 2
}

/// Mid-fade, asserts that `pane`'s ground is painted over the still skeleton
/// at the content's opacity, so only the rest of the skeleton shows through.
pub fn assert_ground_covers_skeleton(
    vcx: &mut gpui::VisualTestContext,
    pane: &'static str,
    ground: impl FnOnce(&gpui::App) -> gpui::Hsla,
) {
    let pane = vcx.debug_bounds(pane).expect("the pane");
    let avatar = vcx.debug_bounds("skeleton-avatar").expect("the skeleton");
    let ground = vcx.update(|_, cx| ground(cx));
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    // Painted bounds are snapped to device pixels.
    let at = |q: &gpui::Quad, b: gpui::Bounds<gpui::Pixels>| {
        let b = b.scale(scale);
        let near =
            |a: gpui::ScaledPixels, b: gpui::ScaledPixels| (a.as_f32() - b.as_f32()).abs() <= 1.0;
        near(q.bounds.origin.x, b.origin.x)
            && near(q.bounds.origin.y, b.origin.y)
            && near(q.bounds.size.width, b.size.width)
            && near(q.bounds.size.height, b.size.height)
    };
    let skeleton = quads
        .iter()
        .filter(|q| at(q, avatar))
        .map(|q| q.order)
        .max()
        .expect("the skeleton is painted");
    let cover = quads
        .iter()
        .filter(|q| q.order > skeleton && at(q, pane))
        .filter_map(|q| q.background.as_solid())
        .find(|c| (c.h, c.s, c.l) == (ground.h, ground.s, ground.l) && c.a < 1.0)
        .expect("the ground is painted over the skeleton");
    let want = themes::metrics::cubic_bezier(themes::metrics::EASING_STANDARD, 0.5);
    assert!(
        (cover.a - want * ground.a).abs() < 0.05,
        "opacity {} mid-fade, want {want}",
        cover.a
    );
}

/// Binds Enter as every shipped keymap does: the selected message's actions,
/// in a context the menus and popovers inside the timeline sit in too.
pub fn bind_shipped_enter(vcx: &mut gpui::VisualTestContext) {
    const CONTEXT: &str = "Timeline && !TextInput";
    for (name, text) in [
        (
            "default-linux.json",
            include_str!("../../../../../assets/keymaps/default-linux.json"),
        ),
        (
            "default-macos.json",
            include_str!("../../../../../assets/keymaps/default-macos.json"),
        ),
        (
            "default-windows.json",
            include_str!("../../../../../assets/keymaps/default-windows.json"),
        ),
    ] {
        let blocks = settings::parse_keymap(std::path::Path::new(name), text).expect(name);
        assert!(
            blocks.iter().any(|b| b.context.as_deref() == Some(CONTEXT)
                && b.bindings.get("enter").map(String::as_str) == Some("timeline::OpenActions")),
            "{name} no longer binds Enter to the message's actions"
        );
    }
    vcx.update(|_, cx| {
        cx.bind_keys([gpui::KeyBinding::new(
            "enter",
            components::OpenActions,
            Some(CONTEXT),
        )]);
    });
}

/// Presses and releases Enter: a control with only `on_click` acts on the
/// release, and a second action on either half would show in the counts.
pub fn press_enter(vcx: &mut gpui::VisualTestContext) {
    vcx.simulate_keystrokes("enter");
    vcx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("enter parses"),
    });
    vcx.run_until_parked();
}

/// Holds `key` down for `repeats` auto-repeats, then releases it: GPUI clicks
/// a focused element on that release.
pub fn hold_key(vcx: &mut gpui::VisualTestContext, key: &'static str, repeats: usize) {
    let keystroke = gpui::Keystroke::parse(key).expect("key parses");
    for i in 0..=repeats {
        vcx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: i > 0,
            prefer_character_input: false,
        });
    }
    vcx.simulate_event(gpui::KeyUpEvent { keystroke });
    vcx.run_until_parked();
}

/// Walks the tab stops until the focused control's accessible name matches.
pub fn focus_named(vcx: &mut gpui::VisualTestContext, named: impl Fn(&str) -> bool) {
    a11y_nodes(vcx);
    for _ in 0..80 {
        vcx.update(|w, cx| {
            w.focus_next(cx);
            w.refresh();
        });
        vcx.run_until_parked();
        let json = vcx
            .update(|w, _| w.debug_a11y_tree_json())
            .expect("accessibility is active");
        let tree: serde_json::Value = serde_json::from_str(&json).expect("tree dump is json");
        let label = tree["gpui_focus"]
            .as_str()
            .and_then(|id| tree["nodes"][id]["aria"]["label"].as_str());
        if label.is_some_and(&named) {
            return;
        }
    }
    panic!("no tab stop with that name");
}
