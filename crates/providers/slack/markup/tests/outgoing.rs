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
fn edit_text_rebuilds_the_composers_canonical_form_from_blocks() {
    round_trip(&format!("a {M}b{M} c"));
    round_trip(&format!("*{M}bold under{M}*"));
    round_trip(&format!("*{M}bold under{M}* and _it_ and ~st~"));
    round_trip(&format!("Hi <@U1> {M}x{M} <#C1> <!here> :tada:"));
    round_trip(&format!("• one\n• {M}two{M}"));
    round_trip(&format!("3. {M}c{M}\n4. d"));
    round_trip(&format!("> {M}q{M}\nplain"));
    round_trip(&format!(
        "{M}a &amp; b &lt;c&gt;{M} `code` <https://x.test|site>"
    ));
    round_trip(&format!("```\nlet a = 1;\n```\n{M}after{M}"));
    round_trip("*_bi_*");
    round_trip(&format!("*_{M}~x~{M}_*"));
    round_trip("*<https://x.test|lab>* after");
    round_trip("• a\n    • nested\n1. first\n2. second");
    round_trip("> quoted *q*\nplain");
    round_trip("```\nline one\nline two\n```");
    round_trip("*a* `x` *b*");
}

fn from_blocks(json: &str) -> Option<String> {
    let raw = serde_json::value::RawValue::from_string(json.to_string()).unwrap();
    edit_text(Some(&raw))
}

#[test]
fn edit_text_renders_bold_italic_from_blocks_whose_fallback_is_not_canonical() {
    let blocks = r#"[{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[
{"type":"text","text":"bi","style":{"bold":true,"italic":true}}]}]}]"#;
    assert_eq!(from_blocks(blocks).as_deref(), Some("*_bi_*"));
}

#[test]
fn edit_text_reads_the_shapes_the_web_client_sends() {
    let section = |els: &str| {
        format!(
            r#"[{{"type":"rich_text","elements":[{{"type":"rich_text_section","elements":[{els}]}}]}}]"#
        )
    };
    // Bold link.
    assert_eq!(
        from_blocks(&section(
            r#"{"type":"link","url":"https://x.test","text":"lab","style":{"bold":true}}"#
        ))
        .as_deref(),
        Some("*<https://x.test|lab>*")
    );
    // Underline survives, and nests inside bold.
    assert_eq!(
        from_blocks(&section(
            r#"{"type":"text","text":"u","style":{"underline":true,"bold":true}}"#
        ))
        .as_deref(),
        Some(format!("*{M}u{M}*").as_str())
    );
    // Quote with a bold run.
    let quote = r#"[{"type":"rich_text","elements":[{"type":"rich_text_quote","elements":[
{"type":"text","text":"quoted "},{"type":"text","text":"q","style":{"bold":true}}]}]}]"#;
    assert_eq!(from_blocks(quote).as_deref(), Some("> quoted *q*"));
    // A nested bullet list and an ordered list.
    let lists = r#"[{"type":"rich_text","elements":[
{"type":"rich_text_list","style":"bullet","indent":0,"elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"a"}]}]},
{"type":"rich_text_list","style":"bullet","indent":1,"elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"nested"}]}]},
{"type":"rich_text_list","style":"ordered","indent":0,"elements":[
{"type":"rich_text_section","elements":[{"type":"text","text":"first"}]},
{"type":"rich_text_section","elements":[{"type":"text","text":"second"}]}]}]}]"#;
    assert_eq!(
        from_blocks(lists).as_deref(),
        Some("• a\n    • nested\n1. first\n2. second")
    );
    // A code block on its own lines.
    let code = r#"[{"type":"rich_text","elements":[{"type":"rich_text_preformatted","elements":[
{"type":"text","text":"let x = 1;\nlet y = 2;"}]}]}]"#;
    assert_eq!(
        from_blocks(code).as_deref(),
        Some("```\nlet x = 1;\nlet y = 2;\n```")
    );
    // Inline code between bold words.
    assert_eq!(
        from_blocks(&section(
            r#"{"type":"text","text":"a ","style":{"bold":true}},{"type":"text","text":"x","style":{"code":true}},{"type":"text","text":" b","style":{"bold":true}}"#
        ))
        .as_deref(),
        Some("*a* `x` *b*")
    );
}

#[test]
fn edit_text_gives_way_to_the_fallback_text_for_what_it_cannot_write() {
    let section = |els: &str| {
        format!(
            r#"[{{"type":"rich_text","elements":[{{"type":"rich_text_section","elements":[{els}]}}]}}]"#
        )
    };
    assert_eq!(
        from_blocks(&section(
            r#"{"type":"date","timestamp":1700000000,"fallback":"today"}"#
        )),
        None
    );
    assert_eq!(
        from_blocks(&section(r##"{"type":"color","value":"#fff"}"##)),
        None
    );
    assert_eq!(
        from_blocks(r#"[{"type":"section","text":{"type":"mrkdwn","text":"x"}}]"#),
        None
    );
    assert_eq!(edit_text(None), None);
}

#[test]
fn edit_text_keeps_every_style_through_an_outgoing_round_trip() {
    for wire in [
        format!("*_{M}~all~{M}_*"),
        format!("*bold {M}and under{M}* tail"),
        "_it *both* it_".to_string(),
        "• *b*\n• _i_".to_string(),
    ] {
        let first = outgoing(&wire).blocks.unwrap();
        let raw = serde_json::value::RawValue::from_string(first.clone()).unwrap();
        let text = edit_text(Some(&raw)).unwrap();
        let again = outgoing(&text).blocks.unwrap();
        let a: serde_json::Value = serde_json::from_str(&first).unwrap();
        let b: serde_json::Value = serde_json::from_str(&again).unwrap();
        assert_eq!(a, b, "{wire:?} -> {text:?}");
    }
}

#[test]
fn a_fence_tag_is_sent_as_the_code_block_language() {
    assert_eq!(
        elements("```json\n{}\n```"),
        json!([{"type": "rich_text_preformatted", "language": "json",
            "elements": [{"type": "text", "text": "{}"}], "border": 0}])
    );
}

#[test]
fn edit_text_keeps_the_code_block_language() {
    let code = r#"[{"type":"rich_text","elements":[{"type":"rich_text_preformatted","language":"json","elements":[{"type":"text","text":"{}"}]}]}]"#;
    assert_eq!(from_blocks(code).as_deref(), Some("```json\n{}\n```"));
}

#[test]
fn editing_a_code_block_keeps_its_links() {
    let message = r#"[{"type":"rich_text","elements":[{"type":"rich_text_preformatted","elements":[
{"type":"text","text":"<b> "},
{"type":"link","url":"https://example.test/menu","text":"the menu"},
{"type":"text","text":" "},
{"type":"link","url":"https://example.test/o"}]}]}]"#;
    let wire = from_blocks(message).expect("editable");
    assert_eq!(
        wire,
        "```\n&lt;b&gt; <https://example.test/menu|the menu> <https://example.test/o|https://example.test/o>\n```"
    );
    assert_eq!(
        elements(&wire),
        json!([{"type": "rich_text_preformatted", "border": 0, "elements": [
            {"type": "text", "text": "<b> "},
            {"type": "link", "url": "https://example.test/menu", "text": "the menu"},
            {"type": "text", "text": " "},
            {"type": "link", "url": "https://example.test/o"},
        ]}])
    );
}

/// What the user types into a code block is not read as a link: only the
/// `<address|label>` an edit writes is.
#[test]
fn a_typed_address_in_angle_brackets_stays_in_composed_code() {
    let wire = "```\n<https://example.test/ns> <soap:Envelope|x>\n```";
    assert_eq!(
        elements(wire),
        json!([{"type": "rich_text_preformatted", "border": 0, "elements": [
            {"type": "text", "text": "<https://example.test/ns> <soap:Envelope|x>"},
        ]}])
    );
}
