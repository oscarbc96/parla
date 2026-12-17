//! A draft's blocks and its wire text: `blocks_to_wire` undoes `outgoing`.

use serde_json::value::RawValue;
use slack_markup::{blocks_to_wire, outgoing};

const M: &str = domain::UNDERLINE_MARK;

fn round(wire: &str) -> Option<String> {
    let blocks = outgoing(wire).blocks.unwrap_or_else(|| panic!("no blocks"));
    let raw = RawValue::from_string(blocks).unwrap();
    blocks_to_wire(&raw)
}

#[test]
fn every_kind_of_composed_text_survives_the_trip() {
    for wire in [
        "hello world".to_string(),
        "a *bold* word".into(),
        "an _italic_ and ~struck~ one".into(),
        "see <https://example.com|the docs> now".into(),
        "bare <https://example.com>".into(),
        "hi <@U0000001> there".into(),
        "in <#C0000002> please".into(),
        "ping <!here> now".into(),
        "nice :tada: work".into(),
        "run `cargo test` first".into(),
        "```\nlet x = 1;\n```".into(),
        format!("an {M}underlined{M} word"),
        format!("*{M}both{M}*"),
        "line one\nline two".into(),
        "a &amp; b &lt;c&gt;".into(),
        "> quoted text".into(),
        "• one\n• two".into(),
    ] {
        assert_eq!(round(&wire).as_deref(), Some(wire.as_str()), "{wire:?}");
    }
}

#[test]
fn server_blocks_with_ids_read_back() {
    let raw = RawValue::from_string(
        r#"[{"type":"rich_text","block_id":"iTi3H","elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"lorem ipsum dolor"}]}]}]"#.into(),
    )
    .unwrap();
    assert_eq!(blocks_to_wire(&raw).as_deref(), Some("lorem ipsum dolor"));
}

#[test]
fn blank_blocks_have_no_wire_text() {
    let raw = RawValue::from_string("[]".into()).unwrap();
    assert_eq!(blocks_to_wire(&raw), None);
}
