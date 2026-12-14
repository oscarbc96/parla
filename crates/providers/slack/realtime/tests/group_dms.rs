//! Group DM events replayed from the 2026-12-14 capture (fixtures/group-dms
//! and fixtures/group-dm-add), see
//! docs/providers/slack/web-client/conversations.md "Group DMs".

use std::path::PathBuf;

use slack_realtime::event::{SlackEvent, parse_frame};

fn frame(dir: &str, name: &str) -> String {
    let text = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(dir)
            .join(name),
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    v["data"]["json"].to_string()
}

fn open_of(dir: &str, name: &str) -> (String, bool, bool) {
    match parse_frame(&frame(dir, name)).unwrap() {
        SlackEvent::ConversationOpen {
            channel,
            open,
            member,
        } => (channel, open, member),
        other => panic!("{name}: {other:?}"),
    }
}

#[test]
fn opens_and_closes_name_the_conversation() {
    assert_eq!(
        open_of("group-dms", "ws-0003-mpim_open.json"),
        ("C0000006".into(), true, false)
    );
    assert_eq!(
        open_of("group-dms", "ws-0004-mpim_close.json"),
        ("C0000006".into(), false, false)
    );
    assert_eq!(
        open_of("group-dms", "ws-0005-im_close.json"),
        ("D0000003".into(), false, false)
    );
    assert_eq!(
        open_of("group-dm-add", "ws-0010-mpim_open.json").1,
        true
    );
}

#[test]
fn mpim_joined_opens_and_makes_us_a_member() {
    assert_eq!(
        open_of("group-dm-add", "ws-0011-mpim_joined.json"),
        ("C0000006".into(), true, true)
    );
}

#[test]
fn im_open_is_an_open() {
    let text = r#"{"type":"im_open","channel":"D0000003","user":"U0000001"}"#;
    match parse_frame(text).unwrap() {
        SlackEvent::ConversationOpen { channel, open, .. } => {
            assert_eq!(channel, "D0000003");
            assert!(open);
        }
        other => panic!("{other:?}"),
    }
}
