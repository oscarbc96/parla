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

/// Asserts the window asks for no more animation frames.
pub fn assert_no_frames(vcx: &mut gpui::VisualTestContext) {
    assert_eq!(frames_requested(vcx), 0, "frames still requested");
}

/// Moves the test clock on by `by` and draws the window again.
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

/// The top of the drawn element with debug selector `sel`.
pub fn top(vcx: &mut gpui::VisualTestContext, sel: &'static str) -> gpui::Pixels {
    vcx.debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel} is drawn"))
        .origin
        .y
}
