//! Star frames from the 2026-12-13 capture (fixtures/stars-web): a starred
//! conversation is a channel item; message items stay saved-for-later.

use slack_realtime::event::{SlackEvent, parse_frame};

fn frame(name: &str) -> SlackEvent {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/stars-web/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    parse_frame(&v["data"]["json"].to_string()).unwrap()
}

#[test]
fn channel_star_frames_name_the_conversation() {
    assert!(matches!(
        frame("ws-0012-star_added.json"),
        SlackEvent::ConversationStarred { channel, starred: true } if channel == "C0000002"
    ));
    assert!(matches!(
        frame("ws-0015-star_removed.json"),
        SlackEvent::ConversationStarred { channel, starred: false } if channel == "C0000002"
    ));
}

#[test]
fn message_star_frames_stay_saved_changes() {
    for kind in ["star_added", "star_removed"] {
        let f = serde_json::json!({
            "type": kind,
            "user": "U0000001",
            "item": {"type": "message", "channel": "C0000002",
                     "message": {"ts": "1797175347.642239"}},
        });
        assert!(matches!(
            parse_frame(&f.to_string()).unwrap(),
            SlackEvent::SavedChanged
        ));
    }
}

#[test]
fn other_star_items_stay_unknown() {
    let f = serde_json::json!({"type": "star_added", "item": {"type": "file", "file": "F1"}});
    assert!(matches!(
        parse_frame(&f.to_string()).unwrap(),
        SlackEvent::Unknown { .. }
    ));
}
