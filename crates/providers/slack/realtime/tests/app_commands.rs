//! App command frames from the 2026-12-15 capture (fixtures/app-commands).

use slack_realtime::event::{SlackEvent, parse_frame};

fn frame(name: &str) -> SlackEvent {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/app-commands/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    parse_frame(&v["data"]["json"].to_string()).unwrap()
}

#[test]
fn app_list_changes_mean_the_command_list_is_stale() {
    for name in [
        "ws-0003-apps_changed.json",
        "ws-0004-app_actions_updated.json",
        "ws-0005-apps_installed.json",
    ] {
        assert!(matches!(frame(name), SlackEvent::AppsChanged), "{name}");
    }
    let f = serde_json::json!({"type": "apps_uninstalled", "event_ts": "1.0"});
    assert!(matches!(
        parse_frame(&f.to_string()).unwrap(),
        SlackEvent::AppsChanged
    ));
}

#[test]
fn an_ephemeral_bot_reply_parses_as_a_message_without_a_user() {
    let SlackEvent::Message { channel, message } = frame("ws-0001-ephemeral-reply.json") else {
        panic!("not a message");
    };
    assert_eq!(channel, "C0000002");
    assert_eq!(message.subtype.as_deref(), Some("bot_message"));
    assert_eq!(message.bot_id.as_deref(), Some("B0000002"));
    assert!(message.user.is_none());
    assert_eq!(message.text, "lorem ipsum dolor");
}

#[test]
fn an_in_channel_reply_parses_as_a_message() {
    let SlackEvent::Message { message, .. } = frame("ws-0002-in-channel-reply.json") else {
        panic!("not a message");
    };
    assert_eq!(message.bot_id.as_deref(), Some("B0000002"));
    assert_eq!(message.ts, "1797339582.152649");
}
