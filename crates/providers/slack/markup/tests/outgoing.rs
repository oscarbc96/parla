use serde_json::{Value, json};
use slack_markup::{edit_text, outgoing};

const M: &str = domain::UNDERLINE_MARK;

fn blocks(wire: &str) -> Value {
    let o = outgoing(wire);
    serde_json::from_str(&o.blocks.unwrap_or_else(|| panic!("no blocks for {wire:?}"))).unwrap()
}

fn elements(wire: &str) -> Value {
    blocks(wire)[0]["elements"].clone()
}

fn section(els: Value) -> Value {
    json!({"type": "rich_text_section", "elements": els})
}

#[test]
fn plain_text_is_one_section() {
    let o = outgoing("hello world");
    assert_eq!(o.text, "hello world");
    assert_eq!(
        blocks("hello world"),
        json!([{"type": "rich_text", "elements": [section(json!([{"type": "text", "text": "hello world"}]))]}])
    );
}

#[test]
fn empty_text_has_no_blocks() {
    assert_eq!(outgoing("").blocks, None);
    assert_eq!(outgoing("  \n ").blocks, None);
    assert_eq!(outgoing(&format!("{M}{M}")).blocks, None);
}

#[test]
fn text_loses_the_underline_markers() {
    let o = outgoing(&format!("a {M}b{M} c"));
    assert_eq!(o.text, "a b c");
    assert!(!o.text.contains('\u{2}'));
    assert!(!o.blocks.unwrap().contains('\u{2}'));
}

#[test]
fn bold_italic_strike_code_are_styles() {
    assert_eq!(
        elements("*b* _i_ ~s~ `c`"),
        json!([section(json!([
            {"type": "text", "text": "b", "style": {"bold": true}},
            {"type": "text", "text": " "},
            {"type": "text", "text": "i", "style": {"italic": true}},
            {"type": "text", "text": " "},
            {"type": "text", "text": "s", "style": {"strike": true}},
            {"type": "text", "text": " "},
            {"type": "text", "text": "c", "style": {"code": true}},
        ]))])
    );
}

#[test]
fn underline_is_a_style_and_combines() {
    assert_eq!(
        elements(&format!("a {M}b{M} {M}*c*{M}")),
        json!([section(json!([
            {"type": "text", "text": "a "},
            {"type": "text", "text": "b", "style": {"underline": true}},
            {"type": "text", "text": " "},
            {"type": "text", "text": "c", "style": {"bold": true, "underline": true}},
        ]))])
    );
}

#[test]
fn entities_are_decoded_in_elements_and_kept_in_text() {
    let o = outgoing("a &amp; b &lt;c&gt;");
    assert_eq!(o.text, "a &amp; b &lt;c&gt;");
    assert_eq!(
        elements("a &amp; b &lt;c&gt;"),
        json!([section(json!([{"type": "text", "text": "a & b <c>"}]))])
    );
}

#[test]
fn bullet_list() {
    assert_eq!(
        elements("- one\n- two"),
        json!([{
            "type": "rich_text_list", "style": "bullet", "indent": 0, "border": 0,
            "elements": [
                section(json!([{"type": "text", "text": "one"}])),
                section(json!([{"type": "text", "text": "two"}])),
            ],
        }])
    );
}

#[test]
fn ordered_list_with_offset_and_nested_indent() {
    let e = elements("3. c\n4. d\n    - nested");
    assert_eq!(e[0]["style"], "ordered");
    assert_eq!(e[0]["offset"], 2);
    assert_eq!(e[0]["indent"], 0);
    assert_eq!(e[1]["style"], "bullet");
    assert_eq!(e[1]["indent"], 1);
    assert_eq!(elements("1. a\n2. b")[0].get("offset"), None);
}

#[test]
fn quote_and_fence() {
    assert_eq!(
        elements("> quoted *x*\n```\nlet a = 1;\n```"),
        json!([
            {"type": "rich_text_quote", "border": 0, "elements": [
                {"type": "text", "text": "quoted "},
                {"type": "text", "text": "x", "style": {"bold": true}},
            ]},
            {"type": "rich_text_preformatted", "border": 0,
             "elements": [{"type": "text", "text": "let a = 1;"}]},
        ])
    );
}

#[test]
fn mentions_channels_groups_broadcasts_emoji_links() {
    assert_eq!(
        elements(
            "<@U1> <#C1> <!subteam^S1> <!here> :tada: <https://x.test|site> https://y.test/a."
        ),
        json!([section(json!([
            {"type": "user", "user_id": "U1"},
            {"type": "text", "text": " "},
            {"type": "channel", "channel_id": "C1"},
            {"type": "text", "text": " "},
            {"type": "usergroup", "usergroup_id": "S1"},
            {"type": "text", "text": " "},
            {"type": "broadcast", "range": "here"},
            {"type": "text", "text": " "},
            {"type": "emoji", "name": "tada"},
            {"type": "text", "text": " "},
            {"type": "link", "url": "https://x.test", "text": "site"},
            {"type": "text", "text": " "},
            {"type": "link", "url": "https://y.test/a"},
            {"type": "text", "text": "."},
        ]))])
    );
}

#[test]
fn line_breaks_and_blank_lines_stay_in_one_section() {
    assert_eq!(
        elements("a\nb\n\nc"),
        json!([section(json!([
            {"type": "text", "text": "a"},
            {"type": "text", "text": "\n"},
            {"type": "text", "text": "b"},
            {"type": "text", "text": "\n\n"},
            {"type": "text", "text": "c"},
        ]))])
    );
}

#[test]
fn what_blocks_cannot_carry_goes_as_text_only() {
    for wire in [
        "see <!date^1700000000^{date}|Nov 14>",
        "<!everything|label> x",
        "hi :wave::skin-tone-3:",
        "- ",
    ] {
        let o = outgoing(wire);
        assert_eq!(o.blocks, None, "{wire:?}");
        assert_eq!(o.text, wire);
    }
}

#[test]
fn mixed_message_golden() {
    let wire = format!(
        "Hi <@U1>, *plan* and {M}notes{M}:\n- one\n- {M}two{M}\n2. x\n> q\n```\ncode\n```\nbye"
    );
    let want = json!([{"type": "rich_text", "elements": [
        section(json!([
            {"type": "text", "text": "Hi "},
            {"type": "user", "user_id": "U1"},
            {"type": "text", "text": ", "},
            {"type": "text", "text": "plan", "style": {"bold": true}},
            {"type": "text", "text": " and "},
            {"type": "text", "text": "notes", "style": {"underline": true}},
            {"type": "text", "text": ":"},
        ])),
        {"type": "rich_text_list", "style": "bullet", "indent": 0, "border": 0, "elements": [
            section(json!([{"type": "text", "text": "one"}])),
            section(json!([{"type": "text", "text": "two", "style": {"underline": true}}])),
        ]},
        {"type": "rich_text_list", "style": "ordered", "indent": 0, "offset": 1, "border": 0, "elements": [
            section(json!([{"type": "text", "text": "x"}])),
        ]},
        {"type": "rich_text_quote", "border": 0, "elements": [{"type": "text", "text": "q"}]},
        {"type": "rich_text_preformatted", "border": 0, "elements": [{"type": "text", "text": "code"}]},
        section(json!([{"type": "text", "text": "bye"}])),
    ]}]);
    assert_eq!(blocks(&wire), want);
}

fn round_trip(wire: &str) {
    let o = outgoing(wire);
    let raw = serde_json::value::RawValue::from_string(o.blocks.unwrap()).unwrap();
    assert_eq!(edit_text(Some(&raw)).as_deref(), Some(wire), "{wire:?}");
}

#[test]
fn edit_text_rebuilds_underline_from_blocks() {
    round_trip(&format!("a {M}b{M} c"));
    round_trip(&format!("{M}*bold under*{M} and _it_ and ~st~"));
    round_trip(&format!("Hi <@U1> {M}x{M} <#C1> <!here> :tada:"));
    round_trip(&format!("- one\n- {M}two{M}"));
    round_trip(&format!("3. {M}c{M}\n4. d"));
    round_trip(&format!("> {M}q{M}\nplain"));
    round_trip(&format!(
        "{M}a &amp; b &lt;c&gt;{M} `code` <https://x.test|site>"
    ));
    round_trip(&format!("```\nlet a = 1;\n```\n{M}after{M}"));
}

#[test]
fn edit_text_leaves_messages_without_underline_alone() {
    let o = outgoing("a *b* c");
    let raw = serde_json::value::RawValue::from_string(o.blocks.unwrap()).unwrap();
    assert_eq!(edit_text(Some(&raw)), None);
    assert_eq!(edit_text(None), None);
}
