//! Draft frames from the 2026-12-15 capture (fixtures/drafts).

use slack_realtime::event::{SlackEvent, parse_frame};

fn frame(name: &str) -> SlackEvent {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/drafts/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    parse_frame(&v["data"]["json"].to_string()).unwrap()
}

#[test]
fn a_create_carries_the_whole_channel_draft() {
    match frame("ws-0001-draft_create.json") {
        SlackEvent::DraftUpserted { draft, event_ts } => {
            assert_eq!(draft.id, "Dr0000001");
            assert_eq!(draft.destinations[0].channel_id, "C0000002");
            assert_eq!(draft.destinations[0].thread_ts, None);
            assert_eq!(draft.blocks.len(), 1);
            assert!(!event_ts.is_empty());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_thread_create_carries_the_parent() {
    match frame("ws-0004-draft_create.json") {
        SlackEvent::DraftUpserted { draft, .. } => {
            assert_eq!(draft.id, "Dr0000002");
            assert_eq!(
                draft.destinations[0].thread_ts.as_deref(),
                Some("1797175347.642239")
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_update_carries_the_new_content() {
    match frame("ws-0002-draft_update.json") {
        SlackEvent::DraftUpserted { draft, .. } => {
            assert_eq!(draft.id, "Dr0000001");
            assert!(draft.last_updated_ts.starts_with("1797302662"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_delete_carries_only_the_id() {
    match frame("ws-0003-draft_delete.json") {
        SlackEvent::DraftDeleted { id, event_ts } => {
            assert_eq!(id, "Dr0000001");
            assert_eq!(event_ts, "1797302685.012300");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_send_carries_only_the_id() {
    for (name, want) in [
        ("ws-0005-draft_send.json", "Dr0000002"),
        ("ws-0007-draft_send.json", "Dr0000003"),
    ] {
        match frame(name) {
            SlackEvent::DraftSent { id, .. } => assert_eq!(id, want),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_create_without_a_draft_is_a_frame_error() {
    assert!(parse_frame(r#"{"type":"draft_create","event_ts":"1.0"}"#).is_err());
}
