//! The Settings window for assistive technology: every page is listed, and
//! every control the keyboard reaches has a role, a name and its state.

use gpui::{TestAppContext, VisualTestContext};
use i18n::LocalePref;
use parla::settings_window::{Page, SettingsView};
use serde_json::Value;
use settings::{ConfigPaths, SettingsStore};

fn open(cx: &mut TestAppContext, page: Page) -> (tempfile::TempDir, &mut VisualTestContext) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::at(dir.path());
    let p = paths.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            LocalePref::Code("en".parse().unwrap()),
        );
        cx.set_global(SettingsStore::load(p));
        parla::settings_window::install_host(cx);
    });
    let path = paths.settings.clone();
    let (_, vcx) = cx.add_window_view(move |_, _| -> SettingsView {
        parla::settings_window::view_on(path, "1.2.3".into(), page)
    });
    vcx.simulate_resize(gpui::size(gpui::px(900.0), gpui::px(3000.0)));
    vcx.simulate_accessibility_activation();
    redraw(vcx);
    (dir, vcx)
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
}

fn tree(vcx: &mut VisualTestContext) -> Value {
    let json = vcx
        .update(|w, _| w.debug_a11y_tree_json())
        .expect("accessibility is active");
    serde_json::from_str(&json).expect("tree dump is json")
}

/// The nodes' `aria` sections.
fn nodes(vcx: &mut VisualTestContext) -> Vec<Value> {
    tree(vcx)["nodes"]
        .as_object()
        .expect("nodes")
        .values()
        .map(|n| n["aria"].clone())
        .collect()
}

#[track_caller]
fn node(nodes: &[Value], role: &str, label: &str) -> Value {
    nodes
        .iter()
        .find(|n| n["role"] == role && n["label"] == label)
        .unwrap_or_else(|| panic!("no {role} {label:?} in {nodes:#?}"))
        .clone()
}

#[gpui::test]
fn the_page_list_and_the_header_are_named(cx: &mut TestAppContext) {
    let (_dir, vcx) = open(cx, Page::General);
    let nodes = nodes(vcx);
    for label in [
        "General",
        "Appearance",
        "Notifications",
        "Keymap",
        "Workspaces",
        "Privacy & storage",
        "Calls",
        "AI",
        "Plugins",
        "External AI integrations",
        "Advanced",
    ] {
        node(&nodes, "Tab", label);
    }
    assert_eq!(node(&nodes, "Tab", "General")["selected"], true);
    assert_eq!(node(&nodes, "Tab", "Appearance")["selected"], false);
    node(&nodes, "Button", "Open settings.json");
    assert!(
        nodes.iter().any(|n| n["role"] == "TextInput"),
        "no search field in {nodes:#?}"
    );
}

#[gpui::test]
fn a_toggle_says_its_name_and_state(cx: &mut TestAppContext) {
    let (_dir, vcx) = open(cx, Page::Appearance);
    let label = "Show Unreads section";
    let before = node(&nodes(vcx), "Switch", label)["toggled"].clone();
    let b = vcx
        .debug_bounds("settings-sidebar-unreads")
        .expect("switch is drawn");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    redraw(vcx);
    let after = node(&nodes(vcx), "Switch", label)["toggled"].clone();
    assert_ne!(before, after, "the state follows the switch");
}

/// Tabs through every page: whatever takes the keyboard focus is a node with
/// a name, so a screen reader says what it is on.
#[gpui::test]
fn every_focusable_control_has_a_name_on_every_page(cx: &mut TestAppContext) {
    let mut unnamed = Vec::new();
    for page in Page::ALL {
        let (_dir, vcx) = open(cx, page);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            vcx.simulate_keystrokes("tab");
            redraw(vcx);
            let focus =
                vcx.update(|w, cx| w.focused(cx).map(|f| format!("{f:?}")).unwrap_or_default());
            if !seen.insert(focus.clone()) {
                break;
            }
            let t = tree(vcx);
            let key = t["gpui_focus"].as_str().unwrap_or_default();
            let n = &t["nodes"][key];
            let named = n["aria"]["label"].as_str().is_some_and(|l| !l.is_empty());
            if !named {
                unnamed.push(format!("{}: stop {} {}", page.id(), seen.len(), n));
            }
        }
        assert!(seen.len() > 3, "{}: Tab moves nowhere", page.id());
    }
    assert!(
        unnamed.is_empty(),
        "{} unnamed controls:\n{}",
        unnamed.len(),
        unnamed.join("\n")
    );
}
