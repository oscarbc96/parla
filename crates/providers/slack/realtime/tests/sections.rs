//! Section frames from the 2026-12-11 capture (fixtures/sections).

use slack_realtime::event::{SlackEvent, parse_frame};

fn frame(name: &str) -> SlackEvent {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/sections/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    parse_frame(&v["data"]["json"].to_string()).unwrap()
}

#[test]
fn an_upsert_carries_name_type_and_next() {
    match frame("ws-0001-channel_section_upserted.json") {
        SlackEvent::SectionUpserted {
            id,
            name,
            emoji,
            kind,
            next,
        } => {
            assert_eq!(emoji, "");
            assert_eq!(id, "L0000002");
            assert_eq!(name, "Name 1");
            assert_eq!(kind, "standard");
            assert_eq!(next.as_deref(), Some("L0000001"));
        }
        e => panic!("{e:?}"),
    }
}

#[test]
fn a_move_is_an_upsert_with_another_next() {
    assert!(matches!(
        frame("ws-0004-channel_section_upserted.json"),
        SlackEvent::SectionUpserted { next: Some(n), .. } if n == "L0000003"
    ));
}

#[test]
fn channels_added_and_removed_name_the_section() {
    assert!(matches!(
        frame("ws-0002-channel_sections_channels_upserted.json"),
        SlackEvent::SectionChannelsAdded { id, channels }
            if id == "L0000002" && channels == ["C0000001"]
    ));
    assert!(matches!(
        frame("ws-0005-channel_sections_channels_removed.json"),
        SlackEvent::SectionChannelsRemoved { id, channels }
            if id == "L0000002" && channels == ["C0000001"]
    ));
}

#[test]
fn a_delete_names_the_section() {
    assert!(matches!(
        frame("ws-0006-channel_section_deleted.json"),
        SlackEvent::SectionDeleted { id } if id == "L0000002"
    ));
}

#[test]
fn an_empty_next_means_last() {
    let e = parse_frame(
        r#"{"type":"channel_section_upserted","channel_section_id":"L1","channel_section_type":"standard","name":"A","emoji":"","next_channel_section_id":""}"#,
    )
    .unwrap();
    assert!(matches!(e, SlackEvent::SectionUpserted { next: None, .. }));
}

#[test]
fn a_move_to_the_end_still_names_the_hidden_section_below() {
    // 2026-12-12 capture: dragged below Direct messages, next is not empty.
    assert!(matches!(
        frame("ws-0007-channel_section_upserted.json"),
        SlackEvent::SectionUpserted { id, next: Some(n), .. }
            if id == "L0000001" && n == "L0000004"
    ));
}
