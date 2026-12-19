//! Pin and bookmark frames from the 2026-12-13 capture (fixtures/pins-web).

use slack_realtime::event::{SlackEvent, parse_frame};

fn frame(name: &str) -> SlackEvent {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/pins-web/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    parse_frame(&v["data"]["json"].to_string()).unwrap()
}

#[test]
fn pin_added_names_the_channel_and_the_pinned_message() {
    match frame("ws-0004-pin_added.json") {
        SlackEvent::PinAdded { channel, ts } => {
            assert_eq!(channel, "C0000002");
            assert_eq!(ts, "1797175347.642239");
        }
        e => panic!("{e:?}"),
    }
}

#[test]
fn pin_removed_names_the_channel_and_the_unpinned_message() {
    match frame("ws-0018-pin_removed.json") {
        SlackEvent::PinRemoved { channel, ts } => {
            assert_eq!(channel, "C0000002");
            assert_eq!(ts, "1797175347.642239");
        }
        e => panic!("{e:?}"),
    }
}

#[test]
fn the_bookmark_frames_that_ride_along_change_the_bookmarks() {
    for name in [
        "ws-0007-bookmark_added.json",
        "ws-0019-bookmark_removed.json",
    ] {
        assert!(
            matches!(frame(name), SlackEvent::BookmarksChanged { channel } if channel == "C0000002"),
            "{name}"
        );
    }
}
