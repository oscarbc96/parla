//! Buttons and menus of old-style message attachments (`attachments[].actions`,
//! from before Block Kit). Every body here is hand-written, not captured.

use domain::{Block, Control, ControlKind, ControlStyle, RichText};
use serde_json::{Value, json};
use slack_markup::parse_message_from;

fn parse(attachments: &Value, bot: Option<&str>) -> RichText {
    let raw = serde_json::value::RawValue::from_string(attachments.to_string()).unwrap();
    parse_message_from("", None, Some(&raw), None, bot, Some("T0000001"))
}

fn controls(rt: &RichText) -> Vec<Control> {
    rt.blocks
        .iter()
        .flat_map(|b| match b {
            Block::Actions(c) => c.clone(),
            _ => Vec::new(),
        })
        .collect()
}

fn one(action: Value) -> Control {
    let a = json!([{"id": 1, "callback_id": "cb", "fallback": "f", "actions": [action]}]);
    controls(&parse(&a, Some("B0000001"))).remove(0)
}

#[test]
fn buttons_draw_in_order_with_style_and_emoji() {
    let a = json!([{"id": 1, "callback_id": "cb", "text": "Lunch?", "actions": [
        {"type": "button", "name": "yes", "text": "Yes :rice:", "style": "primary"},
        {"type": "button", "name": "no", "text": "No", "style": "danger"},
        {"type": "button", "name": "later", "text": "Later"},
    ]}]);
    let c = controls(&parse(&a, Some("B0000001")));
    let got: Vec<_> = c.iter().map(|c| (&*c.label, c.kind, c.style)).collect();
    assert_eq!(
        got,
        [
            ("Yes \u{1f35a}", ControlKind::Button, ControlStyle::Primary),
            ("No", ControlKind::Button, ControlStyle::Danger),
            ("Later", ControlKind::Button, ControlStyle::Default),
        ]
    );
    let r = c[0].action.as_ref().expect("pressable");
    assert_eq!((&*r.action_id, &*r.block_id), ("yes", "1"));
    let container: Value = serde_json::from_str(&r.container).unwrap();
    assert_eq!(container["type"], "legacy_attachment");
    assert_eq!(container["attachment_id"], 1);
    assert_eq!(container["callback_id"], "cb");
    assert_eq!(container["bot_id"], "B0000001");
}

#[test]
fn an_attachment_of_only_buttons_still_draws_them() {
    let a = json!([{"id": 2, "actions": [{"type": "button", "name": "go", "text": "Go"}]}]);
    assert_eq!(controls(&parse(&a, Some("B0000001"))).len(), 1);
}

#[test]
fn a_confirmation_is_kept() {
    let c = one(
        json!({"type": "button", "name": "drop", "text": "Drop", "confirm": {
        "title": "Drop it?", "text": "This cannot be undone.",
        "ok_text": "Drop", "dismiss_text": "Keep"}}),
    );
    let q = c.confirm.expect("asks first");
    assert_eq!(
        (&*q.title, &*q.text, q.ok.as_deref(), q.dismiss.as_deref()),
        (
            "Drop it?",
            "This cannot be undone.",
            Some("Drop"),
            Some("Keep")
        )
    );
}

#[test]
fn a_link_button_keeps_its_address() {
    let c = one(json!({"type": "button", "text": "Open", "url": "https://example.test/x"}));
    assert_eq!(c.url.as_deref(), Some("https://example.test/x"));
    assert!(c.action.is_none());
}

#[test]
fn a_static_menu_has_its_options_and_selection() {
    let c = one(json!({"type": "select", "name": "drink", "text": "Drink",
        "options": [{"text": "Tea", "value": "t"}, {"text": "Coffee", "value": "c"}],
        "selected_options": [{"text": "Coffee", "value": "c"}]}));
    assert_eq!(c.kind, ControlKind::Select);
    let values: Vec<_> = c.options.iter().map(|o| &*o.value).collect();
    assert_eq!(values, ["t", "c"]);
    assert_eq!(c.initial.as_deref(), Some("c"));
    assert!(c.action.is_some());
}

#[test]
fn option_groups_keep_their_headings() {
    let c = one(
        json!({"type": "select", "name": "food", "text": "Food", "option_groups": [
        {"text": "Hot", "options": [{"text": "Soup", "value": "s"}, {"text": "Rice", "value": "r"}]},
        {"text": "Cold", "options": [{"text": "Salad", "value": "l"}]}]}),
    );
    let values: Vec<_> = c.options.iter().map(|o| &*o.value).collect();
    assert_eq!(values, ["s", "r", "l"]);
    let headings: Vec<_> = c.headings.iter().map(|(i, h)| (*i, &**h)).collect();
    assert_eq!(headings, [(0, "Hot"), (2, "Cold")]);
}

/// Menus whose choices come from elsewhere are drawn and cannot be used here,
/// so the message offers the official client instead.
#[test]
fn menus_without_options_here_are_drawn_disabled() {
    for source in ["users", "channels", "conversations", "external"] {
        let c = one(
            json!({"type": "select", "name": "who", "text": "Who", "data_source": source,
            "options": [{"text": "Stale", "value": "x"}]}),
        );
        assert_eq!(c.kind, ControlKind::Select, "{source}");
        assert!(c.action.is_none(), "{source}");
    }
}

#[test]
fn without_a_bot_the_buttons_are_drawn_disabled() {
    let a = json!([{"id": 1, "actions": [{"type": "button", "name": "go", "text": "Go"}]}]);
    let c = controls(&parse(&a, None));
    assert_eq!(c.len(), 1);
    assert!(c[0].action.is_none());
}

#[test]
fn option_group_headings_are_entity_decoded() {
    let c = one(
        json!({"type": "select", "name": "pick", "text": "Pick", "option_groups": [
        {"text": "Food &amp; drink", "options": [{"text": "Tea", "value": "tea"}]}]}),
    );
    assert_eq!(c.headings.len(), 1);
    assert_eq!(&*c.headings[0].1, "Food & drink");
}

fn paragraphs(rt: &RichText) -> usize {
    rt.blocks
        .iter()
        .filter(|b| matches!(b, Block::Paragraph(_) | Block::Card(_)))
        .count()
}

/// `fallback` is for clients that cannot show the buttons.
#[test]
fn the_fallback_text_is_left_out_when_the_buttons_draw() {
    let a = json!([{"id": 1, "fallback": "You cannot choose here",
        "actions": [{"type": "button", "name": "go", "text": "Go"}]}]);
    let rt = parse(&a, Some("B0000001"));
    assert_eq!(controls(&rt).len(), 1);
    assert_eq!(paragraphs(&rt), 0, "{:?}", rt.blocks);
}

#[test]
fn the_fallback_text_stays_when_no_button_draws() {
    let a = json!([{"id": 1, "fallback": "Use the app to choose",
        "actions": [{"type": "unknown", "name": "go", "text": "Go"}]}]);
    let rt = parse(&a, Some("B0000001"));
    assert_eq!(paragraphs(&rt), 1, "{:?}", rt.blocks);
}
