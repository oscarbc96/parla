use domain::{
    Block, Broadcast, ContextItem, ControlKind, ControlStyle, ImageRef, Inline, ListStyle,
    RemoteUrl, Style,
};
use serde_json::value::RawValue;
use slack_markup::{parse_attachments, parse_blocks, parse_message};

fn raw(s: &str) -> Box<RawValue> {
    RawValue::from_string(s.to_string()).unwrap()
}

fn fixture(name: &str) -> Box<RawValue> {
    let p = format!(
        "{}/tests/fixtures/blocks/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    raw(&std::fs::read_to_string(p).unwrap())
}

fn txt(s: &str) -> Inline {
    Inline::Text {
        text: s.into(),
        style: Style::default(),
    }
}

#[test]
fn section_with_fields_and_accessory() {
    let b = parse_blocks(&fixture("section_fields.json"));
    assert_eq!(b.len(), 3);
    let Block::Section {
        text,
        fields,
        accessory,
    } = &b[0]
    else {
        panic!("{:?}", b[0])
    };
    assert!(
        matches!(&text[0], Block::Paragraph(i) if matches!(&i[0], Inline::Text{style,..} if style.bold))
    );
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[1], vec![txt("ok")]);
    assert!(matches!(accessory.as_deref(), Some(Block::Image { alt, .. }) if &**alt == "logo"));
    assert_eq!(b[1], Block::Heading(vec![txt("Release")]));
    assert_eq!(b[2], Block::Divider);
}

#[test]
fn rich_text_styles_lists_and_quotes() {
    let b = parse_blocks(&fixture("rich_text.json"));
    let Block::Paragraph(i) = &b[0] else { panic!() };
    assert!(matches!(&i[0], Inline::Text{style,..} if style.bold));
    assert!(matches!(&i[1], Inline::Text{style,..} if style.italic && style.strike));
    assert_eq!(i[2], Inline::Code("x".into()));
    assert!(
        matches!(&i[3], Inline::Link{url,label,..} if &**url=="https://example.test" && label.as_deref()==Some("site"))
    );
    assert!(matches!(&i[4], Inline::User{id,..} if &*id.0=="U0000001"));
    assert!(matches!(&i[5], Inline::Conversation{id,..} if &*id.0=="C0000001"));
    assert!(matches!(&i[6], Inline::Group{id,..} if &**id=="S0000001"));
    assert_eq!(i[7], Inline::Broadcast(Broadcast::Here));
    assert!(matches!(&i[8], Inline::Date{unix:1700000000,fallback} if &**fallback=="Nov 14"));
    assert_eq!(
        b[1],
        Block::List {
            style: ListStyle::Ordered { start: 3 },
            indent: 1,
            items: vec![vec![txt("one")], vec![txt("two")]]
        }
    );
    assert!(matches!(
        &b[2],
        Block::List {
            style: ListStyle::Bullet,
            indent: 0,
            ..
        }
    ));
    assert_eq!(
        b[3],
        Block::Code {
            lang: None,
            text: "let a = 1;".into(),
            links: Default::default()
        }
    );
    assert_eq!(
        b[4],
        Block::Quote(vec![Block::Paragraph(vec![txt("quoted")])])
    );
}

#[test]
fn rich_text_emoji_uses_unicode_hex() {
    let j = r#"[{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[
        {"type":"emoji","name":"smile","unicode":"1f642"},
        {"type":"emoji","name":"family","unicode":"1f468-200d-1f469"},
        {"type":"emoji","name":"partyparrot"}]}]}]"#;
    let b = parse_blocks(&raw(j));
    let Block::Paragraph(i) = &b[0] else { panic!() };
    let u = |n: usize| match &i[n] {
        Inline::Emoji(e) => e.unicode.as_deref().map(str::to_owned),
        o => panic!("{o:?}"),
    };
    assert_eq!(u(0).as_deref(), Some("\u{1f642}"));
    assert_eq!(u(1).as_deref(), Some("\u{1f468}\u{200d}\u{1f469}"));
    assert_eq!(u(2), None);
}

#[test]
fn actions_and_inputs_render_disabled_controls() {
    let j = r#"[
      {"type":"actions","elements":[
        {"type":"button","text":{"type":"plain_text","text":"Go"}},
        {"type":"static_select","placeholder":{"type":"plain_text","text":"Pick"}},
        {"type":"datepicker"}]},
      {"type":"input","label":{"type":"plain_text","text":"Name"},"element":{"type":"plain_text_input"}}]"#;
    let b = parse_blocks(&raw(j));
    let Block::Actions(c) = &b[0] else { panic!() };
    assert_eq!((&*c[0].label, c[0].kind), ("Go", ControlKind::Button));
    assert_eq!((&*c[1].label, c[1].kind), ("Pick", ControlKind::Select));
    assert_eq!(c[2].kind, ControlKind::DatePicker);
    assert!(c.iter().all(|c| c.action.is_none()));
    let Block::Actions(c) = &b[1] else { panic!() };
    assert_eq!((&*c[0].label, c[0].kind), ("Name", ControlKind::Other));
}

#[test]
fn image_block_web_and_provider_file() {
    let j = r#"[
      {"type":"image","image_url":"https://img.example.test/a.png","alt_text":"a","title":{"type":"plain_text","text":"T"}},
      {"type":"image","slack_file":{"url":"https://files.example.test/f"},"alt_text":"b"},
      {"type":"context","elements":[{"type":"image","image_url":"https://img.example.test/c.png","alt_text":"c"},{"type":"mrkdwn","text":"ctx"}]}]"#;
    let b = parse_blocks(&raw(j));
    assert!(
        matches!(&b[0], Block::Image{source:ImageRef::Web(u),title:Some(t),..} if &**u=="https://img.example.test/a.png" && &**t=="T")
    );
    assert!(
        matches!(&b[1], Block::Image{source:ImageRef::Provider(u),..} if *u==RemoteUrl("https://files.example.test/f".into()))
    );
    let Block::Context(items) = &b[2] else {
        panic!()
    };
    assert!(matches!(&items[0], ContextItem::Image { .. }));
    assert_eq!(items[1], ContextItem::Text(vec![txt("ctx")]));
}

#[test]
fn table_block() {
    let j = r#"[{"type":"table","header":true,"rows":[
      [{"type":"raw_text","text":"A"},{"type":"raw_text","text":"B"}],
      [{"type":"raw_text","text":"1"},{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"2"}]}]}]]}]"#;
    let b = parse_blocks(&raw(j));
    assert_eq!(
        b[0],
        Block::Table {
            controls: Vec::new(),
            header: true,
            rows: vec![
                vec![vec![txt("A")], vec![txt("B")]],
                vec![vec![txt("1")], vec![txt("2")]]
            ]
        }
    );
}

#[test]
fn unknown_block_falls_back_to_text() {
    let b = parse_blocks(&fixture("mixed.json"));
    assert!(matches!(&b[2], Block::Unsupported{fallback} if fallback.is_empty()));
    assert!(matches!(&b[3], Block::Unsupported{fallback} if &**fallback=="Clip"));
    let b = parse_blocks(&raw(
        r#"[{"type":"hologram","text":{"type":"plain_text","text":"fb"}}]"#,
    ));
    assert!(matches!(&b[0], Block::Unsupported{fallback} if &**fallback=="fb"));
}

#[test]
fn malformed_block_keeps_neighbours() {
    let b = parse_blocks(&fixture("mixed.json"));
    assert_eq!(b.len(), 5);
    assert_eq!(b[0], Block::Divider);
    assert!(matches!(&b[1], Block::Unsupported { .. }));
    assert_eq!(b[4], Block::Heading(vec![txt("After")]));
    assert!(parse_blocks(&raw("{}")).is_empty());
    assert!(parse_blocks(&raw("null")).is_empty());
    let b = parse_blocks(&raw(r#"[{"type":"section","text":7,"fields":"x"}]"#));
    assert_eq!(b.len(), 1);
}

#[test]
fn attachment_unfurl_card() {
    let b = parse_attachments(&fixture("attachment_unfurl.json"));
    assert_eq!(b[0], Block::Paragraph(vec![txt("before")]));
    let Block::Card(c) = &b[1] else {
        panic!("{:?}", b[1])
    };
    assert_eq!(c.color, Some(0x36a64f));
    assert!(
        matches!(c.author.as_deref(), Some([Inline::Link{label,..}]) if label.as_deref()==Some("lorem"))
    );
    assert!(matches!(&c.title, Some(Inline::Link{url,..}) if &**url=="https://example.test/t"));
    assert!(
        matches!(&c.body[0], Block::Paragraph(i) if matches!(&i[0], Inline::Text{style,..} if style.bold))
    );
    assert_eq!(c.fields.len(), 1);
    assert_eq!(&*c.fields[0].0, "Open");
    assert!(matches!(&c.image, Some(ImageRef::Web(_))));
    assert!(matches!(&c.thumb, Some(ImageRef::Web(_))));
    assert!(
        matches!(c.footer.as_deref(), Some([Inline::Link{label,..}]) if label.as_deref()==Some("lorem"))
    );
}

#[test]
fn redacted_history_fixture_parses() {
    let p = format!(
        "{}/../api/tests/fixtures/spike/conversations.history.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    let msgs = v["response"]["body"]["json"]["messages"]
        .as_array()
        .unwrap();
    let mut cards = 0;
    for m in msgs {
        let blocks = m.get("blocks").map(|b| raw(&b.to_string()));
        let atts = m
            .get("attachments")
            .filter(|a| !a.is_null())
            .map(|b| raw(&b.to_string()));
        let rt = parse_message(
            m["text"].as_str().unwrap_or(""),
            blocks.as_deref(),
            atts.as_deref(),
            None,
        );
        assert!(!rt.is_empty());
        cards += rt
            .blocks
            .iter()
            .filter(|b| matches!(b, Block::Card(_)))
            .count();
    }
    assert!(cards >= 2);
}

#[test]
fn rich_text_blocks_replace_fallback_text() {
    let blocks = fixture("rich_text.json");
    let rt = parse_message("FALLBACK TEXT", Some(&blocks), None, None);
    assert!(!rt.plain_text().contains("FALLBACK"));
    assert!(rt.plain_text().contains("hi there"));
}

#[test]
fn text_is_dropped_when_blocks_render() {
    let blocks = raw(
        r#"[{"type":"section","text":{"type":"mrkdwn","text":"Alert body"}},{"type":"divider"}]"#,
    );
    let atts = fixture("attachment_unfurl.json");
    let rt = parse_message(
        "Alert: 1 test needs attention",
        Some(&blocks),
        Some(&atts),
        None,
    );
    assert!(!rt.plain_text().contains("Alert: 1 test"));
    assert!(rt.plain_text().contains("Alert body"));
    assert!(matches!(rt.blocks.last(), Some(Block::Card(_))));
}

#[test]
fn text_renders_when_blocks_are_all_unsupported() {
    let blocks = raw(r#"[{"type":"video","title":{"type":"plain_text","text":"clip"}}]"#);
    let rt = parse_message("fallback *words*", Some(&blocks), None, None);
    assert!(rt.plain_text().contains("fallback"));
}

#[test]
fn text_renders_when_blocks_are_empty() {
    let blocks = raw("[]");
    let rt = parse_message("only text", Some(&blocks), None, None);
    assert!(rt.plain_text().contains("only text"));
}

fn has_emoji(i: &[Inline]) -> bool {
    i.iter().any(|x| matches!(x, Inline::Emoji(_)))
}

#[test]
fn attachment_text_fields_and_pretext_render_emoji_by_default() {
    let atts = raw(
        r#"[{"pretext":":tada: Done","text":":robot_face: Generated with a tool",
            "fields":[{"title":"Status","value":":white_check_mark: ok"}],"footer":":gear: bot"}]"#,
    );
    let b = parse_attachments(&atts);
    let Block::Paragraph(p) = &b[0] else {
        panic!("{:?}", b[0])
    };
    assert!(has_emoji(p));
    let Block::Card(c) = &b[1] else {
        panic!("{:?}", b[1])
    };
    let Block::Paragraph(body) = &c.body[0] else {
        panic!("{:?}", c.body)
    };
    assert!(has_emoji(body));
    assert!(has_emoji(&c.fields[0].1));
    assert!(has_emoji(c.footer.as_deref().unwrap()));
}

#[test]
fn attachment_mrkdwn_in_present_limits_parsing() {
    let atts = raw(r#"[{"text":":robot_face: raw","mrkdwn_in":["pretext"]}]"#);
    let b = parse_attachments(&atts);
    let Block::Card(c) = &b[0] else {
        panic!("{:?}", b[0])
    };
    let Block::Paragraph(body) = &c.body[0] else {
        panic!("{:?}", c.body)
    };
    assert!(!has_emoji(body));
}

fn text_of(i: &[Inline]) -> String {
    i.iter()
        .map(|x| match x {
            Inline::Text { text, .. } => text.to_string(),
            Inline::LineBreak => "\n".into(),
            _ => String::new(),
        })
        .collect()
}

#[test]
fn bot_attachment_collapses_blank_lines() {
    let atts = raw(
        r#"[{"pretext":"\n\nAlert fired\n\n\n","color":"danger","text":"\n\nCPU high\n\n\n\nDisk ok  \n \n\n\nLast\n\n",
            "fields":[{"title":"Host","value":"web-1\n\n\n\nweb-2\n"},{"title":"Env","value":"prod"}]}]"#,
    );
    let b = parse_attachments(&atts);
    let Block::Paragraph(p) = &b[0] else {
        panic!("{:?}", b[0])
    };
    assert_eq!(text_of(p), "Alert fired");
    let Block::Card(c) = &b[1] else {
        panic!("{:?}", b[1])
    };
    let body: Vec<String> = c
        .body
        .iter()
        .map(|b| match b {
            Block::Paragraph(p) => text_of(p),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(body, ["CPU high", "Disk ok", "Last"]);
    assert_eq!(text_of(&c.fields[0].1), "web-1\nweb-2");
}

#[test]
fn placeholder_only_attachment_is_hidden() {
    let atts = serde_json::value::RawValue::from_string(
        r#"[{"fallback":"[no preview available]","id":1},
            {"fallback":" [No preview available] ","color":"36a64f"},
            {"fallback":"[no preview available]","title":"Release notes","title_link":"https://example.com/r"},
            {"fallback":"Plain fallback","id":2}]"#
            .into(),
    )
    .unwrap();
    let b = parse_attachments(&atts);
    // The two placeholder-only attachments vanish; the titled one keeps its
    // title without the placeholder body; real fallbacks still show.
    assert_eq!(b.len(), 2, "{b:?}");
    let Block::Card(c) = &b[0] else {
        panic!("{b:?}")
    };
    assert!(c.title.is_some() && c.body.is_empty());
    let Block::Card(c) = &b[1] else {
        panic!("{b:?}")
    };
    assert!(!c.body.is_empty());
}

#[test]
fn ordered_list_offset_at_u32_max_does_not_overflow() {
    let j = r#"[{"type":"rich_text","elements":[{"type":"rich_text_list","style":"ordered","offset":4294967295,"elements":[
        {"type":"rich_text_section","elements":[{"type":"text","text":"x"}]}]}]}]"#;
    assert!(!parse_blocks(&raw(j)).is_empty());
}

#[test]
fn ordered_list_offset_past_u32_saturates_instead_of_wrapping() {
    // 2^32 used to truncate to 0 and number the list from 1.
    let j = r#"[{"type":"rich_text","elements":[{"type":"rich_text_list","style":"ordered","offset":4294967296,"elements":[
        {"type":"rich_text_section","elements":[{"type":"text","text":"x"}]}]}]}]"#;
    let b = parse_blocks(&raw(j));
    let Block::List { style, .. } = &b[0] else {
        panic!("{b:?}")
    };
    assert_eq!(*style, ListStyle::Ordered { start: u32::MAX });
}

fn preformatted_text(elements: &str) -> String {
    let j = format!(
        r#"[{{"type":"rich_text","elements":[{{"type":"rich_text_preformatted","elements":[{elements}]}}]}}]"#
    );
    let b = parse_blocks(&raw(&j));
    let Block::Code { text, .. } = &b[0] else {
        panic!("{:?}", b[0])
    };
    text.to_string()
}

#[test]
fn preformatted_keeps_link_without_text() {
    let t = preformatted_text(
        r#"{"type":"text","text":"see "},{"type":"link","url":"https://example.com"}"#,
    );
    assert_eq!(t, "see https://example.com");
}

#[test]
fn preformatted_keeps_link_text_over_url() {
    let t = preformatted_text(r#"{"type":"link","url":"https://example.com","text":"ex"}"#);
    assert_eq!(t, "ex");
}

#[test]
fn preformatted_keeps_mentions() {
    let t = preformatted_text(
        r##"{"type":"user","user_id":"U0FAKE"},{"type":"text","text":" "},{"type":"channel","channel_id":"C0FAKE"},{"type":"text","text":" "},{"type":"usergroup","usergroup_id":"S0FAKE"},{"type":"text","text":" "},{"type":"broadcast","range":"here"}"##,
    );
    assert_eq!(t, "@U0FAKE #C0FAKE @S0FAKE @here");
}

#[test]
fn preformatted_keeps_emoji() {
    let t = preformatted_text(r#"{"type":"emoji","name":"smile","unicode":"1f642"}"#);
    assert_eq!(t, ":smile:");
}

#[test]
fn rich_text_underline_style_is_read() {
    let src = r#"[{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"u","style":{"underline":true}},{"type":"link","url":"https://example.test","text":"l","style":{"underline":true,"bold":true}}]}]}]"#;
    let b = parse_blocks(&raw(src));
    let Block::Paragraph(i) = &b[0] else { panic!() };
    assert!(matches!(&i[0], Inline::Text{style,..} if style.underline && !style.bold));
    assert!(matches!(&i[1], Inline::Link{style,..} if style.underline && style.bold));
}

/// The attachment of the 2026-12-15 forward captures (`conversations.history`).
fn forwarded_attachments(name: &str) -> Box<RawValue> {
    let p = format!(
        "{}/../api/tests/fixtures/forward/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    raw(&v["response"]["body"]["json"]["messages"][0]["attachments"].to_string())
}

#[test]
fn forwarded_message_card_shows_the_original_rich_text() {
    let b = parse_attachments(&forwarded_attachments("history_shared_text.json"));
    // The card is the whole forward: nothing repeats the original below it.
    let [Block::Card(c)] = &b[..] else {
        panic!("{:?}", b)
    };
    assert!(
        matches!(c.author.as_deref(), Some([Inline::Link{label,..}]) if label.as_deref()==Some("lorem ipsum"))
    );
    assert!(c.footer.is_some());
    assert_eq!(c.body, vec![Block::Paragraph(vec![txt("lorem ipsum")])]);
}

#[test]
fn forwarded_card_prefers_blocks_over_text() {
    let atts = raw(
        r#"[{"is_share":true,"author_name":"a","text":"flat","blocks":[{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"rich","style":{"bold":true}}]}]}]}]"#,
    );
    let b = parse_attachments(&atts);
    let [Block::Card(c)] = &b[..] else {
        panic!("{:?}", b)
    };
    assert_eq!(c.body.len(), 1, "{:?}", c.body);
    assert!(
        matches!(&c.body[0], Block::Paragraph(i) if matches!(&i[0], Inline::Text{text,style} if &**text=="rich" && style.bold))
    );
}

#[test]
fn a_forward_whose_blocks_draw_nothing_shows_its_text_once() {
    let b = parse_attachments(&raw(
        r#"[{"is_share":true,"author_name":"a","text":"flat","blocks":[{"type":"mystery"}]}]"#,
    ));
    let [Block::Card(c)] = &b[..] else {
        panic!("{:?}", b)
    };
    assert!(
        matches!(&c.body[..], [Block::Paragraph(i), Block::Unsupported { .. }] if i[..] == [txt("flat")]),
        "{:?}",
        c.body
    );
}

#[test]
fn controls_inside_a_forward_show_once_and_stay_inert() {
    let rich = slack_markup::parse_message_from(
        "",
        None,
        Some(&raw(
            r#"[{"is_share":true,"id":1,"author_name":"a","blocks":[{"type":"actions","block_id":"b","elements":[{"type":"button","action_id":"a","text":{"type":"plain_text","text":"Go"}}]}]}]"#,
        )),
        None,
        Some("B1"),
        None,
    );
    let [Block::Card(c)] = &rich.blocks[..] else {
        panic!("{:?}", rich.blocks)
    };
    let controls = actions(&c.body);
    assert_eq!(controls.len(), 1, "{:?}", c.body);
    assert!(controls[0].action.is_none());
}

#[test]
fn a_message_link_unfurl_shows_its_text_once() {
    let b = parse_attachments(&raw(
        r#"[{"is_msg_unfurl":true,"author_name":"a","text":"linked","message_blocks":[{"message":{"blocks":[{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"linked"}]}]}]}}]}]"#,
    ));
    let [Block::Card(c)] = &b[..] else {
        panic!("{:?}", b)
    };
    assert_eq!(c.body, vec![Block::Paragraph(vec![txt("linked")])]);
}

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap()
}

fn actions(b: &[Block]) -> Vec<&domain::Control> {
    b.iter()
        .filter_map(|b| match b {
            Block::Actions(c) => Some(c.iter()),
            Block::Section { accessory, .. } => match accessory.as_deref() {
                Some(Block::Actions(c)) => Some(c.iter()),
                _ => None,
            },
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn attachment_blocks_become_pressable_controls() {
    let p = format!(
        "{}/../realtime/tests/fixtures/interactive-blocks/0001-message-interactive.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let m = json(&std::fs::read_to_string(p).unwrap())["data"]["json"].clone();
    let part = |k: &str| raw(&m[k].to_string());
    let rich = slack_markup::parse_message_from(
        m["text"].as_str().unwrap(),
        Some(&part("blocks")),
        Some(&part("attachments")),
        None,
        Some("B0000001"),
        None,
    );
    let c = actions(&rich.blocks);
    assert_eq!(c.len(), 1, "{:?}", rich.blocks);
    assert_eq!(
        (&*c[0].label, c[0].kind, c[0].style),
        ("lorem", ControlKind::Button, ControlStyle::Primary)
    );
    let a = c[0].action.as_ref().expect("actionable");
    assert_eq!(&*a.action_id, "e3a33d20-7516-4489-a7a7-b1a7b778e5a2");
    assert_eq!(&*a.block_id, "B5U6V");
    assert_eq!(
        json(&a.container),
        json(r#"{"type":"message_attachment","attachment_id":1,"bot_id":"B0000001"}"#)
    );
    assert_eq!(
        json(&a.payload),
        m["attachments"][0]["blocks"][0]["elements"][0]
    );
    // The attachment's fallback text is not shown next to its blocks.
    assert!(!rich.plain_text().contains("ipsum dolor lorem"), "{rich:?}");
}

#[test]
fn message_level_select_overflow_and_datepicker() {
    let j = r#"[{"type":"actions","block_id":"b1","elements":[
      {"type":"static_select","action_id":"s","placeholder":{"type":"plain_text","text":"Pick"},
       "options":[
         {"text":{"type":"plain_text","text":"Alpha"},"value":"a"},
         {"text":{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"Be"},{"type":"text","text":"ta"}]}]},"value":"b"}],
       "initial_option":{"text":{"type":"plain_text","text":"Alpha"},"value":"a"}},
      {"type":"overflow","action_id":"o","options":[{"text":{"type":"plain_text","text":"More"},"value":"m"}]},
      {"type":"datepicker","action_id":"d","initial_date":"2026-12-18"},
      {"type":"button","action_id":"x","style":"danger","text":{"type":"plain_text","text":"Del"}},
      {"type":"users_select","action_id":"u","placeholder":{"type":"plain_text","text":"Who"}},
      {"type":"button","text":{"type":"plain_text","text":"NoId"}}]}]"#;
    let b = parse_blocks(&raw(j));
    let c = actions(&b);
    assert_eq!(c[0].kind, ControlKind::Select);
    assert_eq!(&*c[0].label, "Pick");
    let labels: Vec<_> = c[0]
        .options
        .iter()
        .map(|o| (&*o.label, &*o.value))
        .collect();
    assert_eq!(labels, [("Alpha", "a"), ("Beta", "b")]);
    assert_eq!(c[0].initial.as_deref(), Some("a"));
    let a = c[0].action.as_ref().unwrap();
    assert_eq!((&*a.action_id, &*a.block_id), ("s", "b1"));
    assert_eq!(json(&a.container), json(r#"{"type":"message"}"#));
    assert_eq!(c[1].kind, ControlKind::Overflow);
    assert_eq!(c[1].options.len(), 1);
    assert!(c[1].action.is_some());
    assert_eq!(c[2].kind, ControlKind::DatePicker);
    assert_eq!(c[2].initial.as_deref(), Some("2026-12-18"));
    assert!(c[2].action.is_some());
    assert_eq!(c[3].style, ControlStyle::Danger);
    assert!(c[3].action.is_some());
    // Options not inline, or no action id: inert.
    assert_eq!(c[4].kind, ControlKind::Select);
    assert!(c[4].action.is_none());
    assert!(c[5].action.is_none());
}

#[test]
fn input_blocks_in_messages_stay_inert() {
    let j = r#"[{"type":"input","block_id":"i","label":{"type":"plain_text","text":"N"},
      "element":{"type":"plain_text_input","action_id":"t"}},
      {"type":"section","block_id":"s","text":{"type":"mrkdwn","text":"x"},
       "accessory":{"type":"button","action_id":"a","text":{"type":"plain_text","text":"Go"}}}]"#;
    let b = parse_blocks(&raw(j));
    let c = actions(&b);
    assert!(c[0].action.is_none());
    assert_eq!(c[1].action.as_ref().unwrap().block_id.as_ref(), "s");
}

#[test]
fn the_sending_bot_is_carried_in_the_container() {
    let blocks = raw(
        r#"[{"type":"actions","block_id":"b","elements":[{"type":"button","action_id":"a","text":{"type":"plain_text","text":"Go"}}]}]"#,
    );
    let rich = slack_markup::parse_message_from("t", Some(&blocks), None, None, Some("B1"), None);
    let c = actions(&rich.blocks);
    let a = c[0].action.as_ref().unwrap();
    assert_eq!(
        json(&a.container),
        json(r#"{"type":"message","bot_id":"B1"}"#)
    );
}

fn attachment_with_button(bot: &str) -> Box<RawValue> {
    raw(&format!(
        r#"[{{{bot}"id":2,"blocks":[{{"type":"actions","block_id":"b","elements":[{{"type":"button","action_id":"a","text":{{"type":"plain_text","text":"Go"}}}}]}}]}}]"#
    ))
}

#[test]
fn an_attachment_uses_its_own_bot_before_the_message_one() {
    let atts = attachment_with_button(r#""bot_id":"B9","#);
    let rich =
        slack_markup::parse_message_from("t", None, Some(&atts), None, Some("B1"), Some("T1"));
    let c = actions(&rich.blocks);
    let a = c[0].action.as_ref().unwrap();
    assert_eq!(
        json(&a.container),
        json(r#"{"type":"message_attachment","attachment_id":2,"bot_id":"B9"}"#)
    );
}

#[test]
fn a_forwarded_card_without_blocks_falls_back_to_text() {
    let atts = raw(r#"[{"is_share":true,"author_name":"a","text":"flat"}]"#);
    let b = parse_attachments(&atts);
    let Block::Card(c) = &b[0] else {
        panic!("{:?}", b)
    };
    assert_eq!(c.body, vec![Block::Paragraph(vec![txt("flat")])]);
}

#[test]
fn an_attachment_without_any_bot_stays_inert() {
    let atts = attachment_with_button("");
    let rich = slack_markup::parse_message_from("t", None, Some(&atts), None, None, None);
    let c = actions(&rich.blocks);
    assert_eq!(c.len(), 1, "{:?}", rich.blocks);
    assert!(c[0].action.is_none());
}

#[test]
fn the_bot_team_is_carried_in_the_container() {
    let blocks = raw(
        r#"[{"type":"actions","block_id":"b","elements":[{"type":"button","action_id":"a","text":{"type":"plain_text","text":"Go"}}]}]"#,
    );
    let rich =
        slack_markup::parse_message_from("t", Some(&blocks), None, None, Some("B1"), Some("T7"));
    let c = actions(&rich.blocks);
    let a = c[0].action.as_ref().unwrap();
    assert_eq!(
        json(&a.container),
        json(r#"{"type":"message","bot_id":"B1","bot_team_id":"T7"}"#)
    );
}

#[test]
fn preformatted_language_is_read_and_written_back() {
    let j = r#"[{"type":"rich_text","elements":[{"type":"rich_text_preformatted","language":"python","elements":[{"type":"text","text":"x = 1"}]}]}]"#;
    let b = parse_blocks(&raw(j));
    assert_eq!(
        b,
        vec![Block::Code {
            lang: Some("python".into()),
            text: "x = 1".into(),
            links: Default::default()
        }]
    );
}

fn controls(blocks: &[Block]) -> &[domain::Control] {
    let Some(Block::Actions(c)) = blocks.first() else {
        panic!("{blocks:?}")
    };
    c
}

fn labels(c: &domain::Control) -> Vec<&str> {
    c.options.iter().map(|o| &*o.label).collect()
}

fn names(c: &domain::Control) -> Vec<&str> {
    c.custom_emoji.iter().map(|n| &**n).collect()
}

/// An app message's controls, as a message and as an attachment's blocks.
const ORDER: &str = r#"[{"type":"actions","block_id":"b","elements":[
  {"type":"button","action_id":"go","text":{"type":"plain_text","text":":pizza: Order :tiffin:"}},
  {"type":"static_select","action_id":"drink",
   "placeholder":{"type":"plain_text","text":":cup_with_straw: Drink"},
   "options":[{"text":{"type":"plain_text","text":":pizza: Slice :soup_pot:"},"value":":pizza:"}]},
  {"type":"overflow","action_id":"more",
   "options":[{"text":{"type":"plain_text","text":":pizza: Later"},"value":"later"}]},
  {"type":"button","action_id":"raw",
   "text":{"type":"plain_text","text":":pizza: :tiffin:","emoji":false}}]}]"#;

fn assert_order(c: &[domain::Control]) {
    assert_eq!(&*c[0].label, "\u{1f355} Order :tiffin:");
    assert_eq!(names(&c[0]), ["tiffin"]);
    assert_eq!(&*c[1].label, "\u{1f964} Drink");
    assert_eq!(labels(&c[1]), ["\u{1f355} Slice :soup_pot:"]);
    assert_eq!(names(&c[1]), ["soup_pot"]);
    assert_eq!(&*c[1].options[0].value, ":pizza:", "values are not text");
    assert_eq!(labels(&c[2]), ["\u{1f355} Later"]);
    // The app turned emoji off: the text stays as written.
    assert_eq!(&*c[3].label, ":pizza: :tiffin:");
    assert!(c[3].custom_emoji.is_empty());
}

#[test]
fn emoji_codes_in_control_labels_become_emoji() {
    let b = parse_blocks(&raw(ORDER));
    assert_order(controls(&b));
}

#[test]
fn emoji_codes_in_attachment_buttons_become_emoji() {
    let atts = raw(&format!(r#"[{{"blocks":{ORDER}}}]"#));
    let b = parse_attachments(&atts);
    assert_order(controls(&b));
}

#[test]
fn a_pressed_control_keeps_the_definition_the_app_sent() {
    let blocks = raw(ORDER);
    let m = slack_markup::parse_message_from("x", Some(&blocks), None, None, Some("B1"), None);
    let c = controls(&m.blocks);
    assert_eq!(&*c[0].label, "\u{1f355} Order :tiffin:");
    let payload = &c[0].action.as_ref().expect("live").payload;
    assert!(payload.contains(":pizza: Order :tiffin:"), "{payload}");
}

#[test]
fn emoji_codes_in_input_labels_and_table_buttons_become_emoji() {
    let b = parse_blocks(&raw(r#"[
      {"type":"input","label":{"type":"plain_text","text":":pizza: Dish :tiffin:"},
       "element":{"type":"plain_text_input"}},
      {"type":"table","rows":[[{"type":"action_cell","element":
        {"type":"button","text":{"type":"plain_text","text":":pizza: Menu"}}}]]}]"#));
    let c = controls(&b);
    assert_eq!(&*c[0].label, "\u{1f355} Dish :tiffin:");
    assert_eq!(names(&c[0]), ["tiffin"]);
    let Some(Block::Table { rows, .. }) = b.get(1) else {
        panic!("{b:?}")
    };
    assert!(
        matches!(&rows[0][0][0], Inline::Emoji(e) if &*e.shortcode == "pizza"),
        "{rows:?}"
    );
}

#[test]
fn control_text_with_emoji_turned_off_stays_as_written() {
    let b = parse_blocks(&raw(r#"[
      {"type":"actions","elements":[{"type":"static_select","action_id":"d",
        "placeholder":{"type":"plain_text","text":":pizza: Drink","emoji":false},
        "options":[{"text":{"type":"plain_text","text":":pizza: Slice","emoji":false},"value":"s"}]}]},
      {"type":"input","label":{"type":"plain_text","text":":pizza: Dish","emoji":false},
       "element":{"type":"plain_text_input"}}]"#));
    let c = controls(&b);
    assert_eq!(&*c[0].label, ":pizza: Drink");
    assert_eq!(labels(&c[0]), [":pizza: Slice"]);
    assert!(c[0].custom_emoji.is_empty());
    let input = &controls(&b[1..])[0];
    assert_eq!(&*input.label, ":pizza: Dish");
    assert!(input.custom_emoji.is_empty());
}

fn literals(c: &domain::Control) -> Vec<&str> {
    c.literal_texts.iter().map(|t| &**t).collect()
}

#[test]
fn control_texts_with_emoji_turned_off_are_listed_one_by_one() {
    let b = parse_blocks(&raw(r#"[
      {"type":"actions","elements":[
        {"type":"static_select","action_id":"size",
         "placeholder":{"type":"plain_text","text":":tiffin: Size","emoji":false},
         "options":[{"text":{"type":"plain_text","text":":tiffin: Large"},"value":"l"}]},
        {"type":"overflow","action_id":"more","options":[
          {"text":{"type":"plain_text","text":":tiffin: Off","emoji":false},"value":"off"},
          {"text":{"type":"plain_text","text":":tiffin: On"},"value":"on"},
          {"text":{"type":"plain_text","text":"Plain","emoji":false},"value":"p"}]}]},
      {"type":"input","label":{"type":"plain_text","text":":tiffin: Dish","emoji":false},
       "element":{"type":"static_select","action_id":"dish",
         "options":[{"text":{"type":"plain_text","text":":tiffin: Soup"},"value":"s"}]}}]"#));
    let c = controls(&b);
    assert_eq!(literals(&c[0]), [":tiffin: Size"]);
    assert_eq!(names(&c[0]), ["tiffin"]);
    assert_eq!(literals(&c[1]), [":tiffin: Off"]);
    assert_eq!(names(&c[1]), ["tiffin"]);
    let input = &controls(&b[1..])[0];
    assert_eq!(literals(input), [":tiffin: Dish"]);
    assert_eq!(names(input), ["tiffin"]);
}

#[test]
fn an_unknown_code_keeps_its_skin_tone_as_written() {
    let b = parse_blocks(&raw(r#"[{"type":"actions","elements":[
      {"type":"button","action_id":"go",
       "text":{"type":"plain_text","text":"Go :nope::skin-tone-3:"}}]}]"#));
    assert_eq!(&*controls(&b)[0].label, "Go :nope::skin-tone-3:");
}

/// Old-style `attachments[].actions` labels show emoji too.
#[test]
fn legacy_attachment_action_labels_show_emoji() {
    let atts = raw(r#"[{"title":"Lunch","actions":[
      {"type":"button","name":"go","text":":pizza: Order","value":"go"}]}]"#);
    let b = parse_attachments(&atts);
    let shown = format!("{b:?}");
    assert!(shown.contains("Lunch"), "{shown}");
    assert!(shown.contains("Order"), "{shown}");
    assert!(!shown.contains(":pizza:"), "{shown}");
}

#[test]
fn preformatted_links_keep_their_place_and_address() {
    let j = r#"[{"type":"rich_text","elements":[{"type":"rich_text_preformatted","elements":[
        {"type":"text","text":"menu: "},
        {"type":"link","url":"https://example.test/menu","text":"the menu"},
        {"type":"text","text":"\nsee "},
        {"type":"link","url":"https://example.test/o"}]}]}]"#;
    let b = parse_blocks(&raw(j));
    let Block::Code { text, links, .. } = &b[0] else {
        panic!("{:?}", b[0])
    };
    let links: Vec<_> = links
        .iter()
        .map(|l| (&text[l.range.clone()], l.url.as_ref()))
        .collect();
    assert_eq!(
        links,
        [
            ("the menu", "https://example.test/menu"),
            ("https://example.test/o", "https://example.test/o"),
        ]
    );
}

/// Every Block Kit control Parla can press keeps the question its app set.
#[test]
fn a_confirm_object_is_kept_on_every_control_that_can_be_pressed() {
    let confirm = r#""confirm":{"title":{"type":"plain_text","text":"Drop it?"},
        "text":{"type":"mrkdwn","text":"This *cannot* be undone :warning:"},
        "confirm":{"type":"plain_text","text":"Drop"},
        "deny":{"type":"plain_text","text":"Keep"}}"#;
    let options = r#""options":[{"text":{"type":"plain_text","text":"One"},"value":"1"}]"#;
    let blocks = raw(&format!(
        r#"[{{"type":"actions","block_id":"b","elements":[
          {{"type":"button","action_id":"a","text":{{"type":"plain_text","text":"Go"}},{confirm}}},
          {{"type":"button","action_id":"l","url":"https://example.test/x","text":{{"type":"plain_text","text":"Link"}},{confirm}}},
          {{"type":"static_select","action_id":"s",{options},{confirm}}},
          {{"type":"overflow","action_id":"o",{options},{confirm}}},
          {{"type":"datepicker","action_id":"d",{confirm}}}]}},
          {{"type":"section","block_id":"c","text":{{"type":"mrkdwn","text":"t"}},
            "accessory":{{"type":"button","action_id":"x","text":{{"type":"plain_text","text":"Side"}},{confirm}}}}}]"#
    ));
    let rich = slack_markup::parse_message_from("t", Some(&blocks), None, None, Some("B1"), None);
    let found: Vec<&domain::Control> = rich
        .blocks
        .iter()
        .flat_map(|b| match b {
            Block::Actions(c) => c.iter().collect(),
            Block::Section {
                accessory: Some(a), ..
            } => match &**a {
                Block::Actions(c) => c.iter().collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        })
        .collect();
    assert_eq!(found.len(), 6, "{:?}", rich.blocks);
    for c in found {
        let q = c
            .confirm
            .as_ref()
            .unwrap_or_else(|| panic!("{} asks first", c.label));
        assert_eq!(
            (&*q.title, &*q.text, q.ok.as_deref(), q.dismiss.as_deref()),
            (
                "Drop it?",
                "This cannot be undone \u{26a0}\u{fe0f}",
                Some("Drop"),
                Some("Keep")
            )
        );
    }
}

#[test]
fn a_confirm_object_says_whether_it_is_destructive() {
    for (style, danger) in [("danger", true), ("primary", false)] {
        let blocks = raw(&format!(
            r#"[{{"type":"actions","block_id":"b","elements":[{{"type":"button","action_id":"a",
              "text":{{"type":"plain_text","text":"Go"}},"confirm":{{"style":"{style}"}}}}]}}]"#
        ));
        let b = parse_blocks(&blocks);
        let Block::Actions(c) = &b[0] else { panic!() };
        let q = c[0].confirm.as_ref().expect("asks first");
        assert_eq!((q.danger, &*q.title, q.ok.as_deref()), (danger, "", None));
    }
}

#[test]
fn a_button_with_a_url_keeps_it_wherever_it_draws() {
    let button = r#"{"type":"button","action_id":"see","url":"https://example.test/report",
        "text":{"type":"plain_text","text":"View"}}"#;
    let b = parse_blocks(&raw(&format!(
        r#"[{{"type":"actions","block_id":"a","elements":[{button}]}},
            {{"type":"section","block_id":"s","text":{{"type":"plain_text","text":"x"}},
              "accessory":{button}}},
            {{"type":"card","block_id":"c","title":{{"type":"plain_text","text":"t"}},
              "actions":[{button}]}}]"#
    )));
    let found: Vec<domain::Control> = b
        .iter()
        .flat_map(|block| match block {
            Block::Actions(c) => c.clone(),
            Block::Section { accessory, .. } => match accessory.as_deref() {
                Some(Block::Actions(c)) => c.clone(),
                other => panic!("{other:?}"),
            },
            Block::Tiles(tiles) => tiles
                .iter()
                .flat_map(|t| &t.body)
                .filter_map(|b| match b {
                    Block::Actions(c) => Some(c.clone()),
                    _ => None,
                })
                .flatten()
                .collect(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(found.len(), 3, "{b:?}");
    for c in &found {
        assert_eq!(c.url.as_deref(), Some("https://example.test/report"));
    }
}

/// Parsed as an app's message, so a control in it is live.
fn app_blocks(json: &str) -> Vec<Block> {
    slack_markup::parse_message_from("x", Some(&raw(json)), None, None, Some("B1"), None)
        .blocks
        .to_vec()
}

fn cell_controls(b: &Block) -> &[domain::CellControl] {
    let Block::Table { controls, .. } = b else {
        panic!("{b:?}")
    };
    controls
}

const CELL_BUTTONS: &str = r#"[{"type":"table","block_id":"t1","rows":[
  [{"type":"raw_text","text":"Task"},{"type":"raw_text","text":"Do"}],
  [{"type":"raw_text","text":"Water the ferns"},
   {"type":"action_cell","element":{"type":"button","action_id":"water","style":"danger",
     "text":{"type":"plain_text","text":":pizza: Water :tiffin:"},
     "url":"https://example.test/ferns",
     "confirm":{"title":{"type":"plain_text","text":"Water now?"},
       "text":{"type":"mrkdwn","text":"The ferns get *wet*."},
       "confirm":{"type":"plain_text","text":"Water"},
       "deny":{"type":"plain_text","text":"Not yet"}}}}]]}]"#;

#[test]
fn a_button_in_a_table_cell_is_a_control_of_that_cell() {
    let b = app_blocks(CELL_BUTTONS);
    let cells = cell_controls(&b[0]);
    assert_eq!(cells.len(), 1, "{b:?}");
    assert_eq!((cells[0].row, cells[0].cell), (1, 1));
    let c = &cells[0].control;
    assert_eq!(&*c.label, "\u{1f355} Water :tiffin:");
    assert_eq!(names(c), ["tiffin"]);
    assert_eq!(c.style, ControlStyle::Danger);
    assert_eq!(c.url.as_deref(), Some("https://example.test/ferns"));
    let q = c.confirm.as_ref().expect("asks first");
    assert_eq!(&*q.text, "The ferns get wet.");
    let action = c.action.as_ref().expect("live");
    assert_eq!((&*action.action_id, &*action.block_id), ("water", "t1"));
    assert!(action.payload.contains("Water :tiffin:"));
    // The cell keeps its text, for a copy, a search and hosts without buttons.
    let Block::Table { rows, .. } = &b[0] else {
        panic!()
    };
    assert!(matches!(&rows[1][1][..], [Inline::Link { .. }]), "{rows:?}");
}

#[test]
fn a_button_in_a_data_table_cell_is_a_control_of_that_cell() {
    let json = CELL_BUTTONS.replace(r#""type":"table""#, r#""type":"data_table""#);
    let b = app_blocks(&json);
    let cells = cell_controls(b.last().unwrap());
    assert_eq!(cells.len(), 1, "{b:?}");
    assert_eq!((cells[0].row, cells[0].cell), (1, 1));
}

#[test]
fn a_cell_button_no_app_hears_is_a_disabled_control() {
    let atts = raw(&format!(r#"[{{"id":2,"blocks":{CELL_BUTTONS}}}]"#));
    let rich = slack_markup::parse_message_from("t", None, Some(&atts), None, None, None);
    let table = rich.blocks.iter().flat_map(|b| match b {
        Block::Card(card) => &card.body[..],
        other => std::slice::from_ref(other),
    });
    let cells: Vec<_> = table
        .filter_map(|b| match b {
            Block::Table { controls, .. } => Some(controls),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(cells.len(), 1, "{:?}", rich.blocks);
    assert!(cells[0].control.action.is_none());
}

#[test]
fn another_element_in_a_table_cell_stays_text() {
    let b = app_blocks(
        r#"[{"type":"table","block_id":"t","rows":[[{"type":"action_cell","element":
          {"type":"overflow","action_id":"o","options":[]},"fallback":{"type":"plain_text","text":"More"}}]]}]"#,
    );
    assert!(cell_controls(&b[0]).is_empty(), "{b:?}");
    let Block::Table { rows, .. } = &b[0] else {
        panic!()
    };
    assert_eq!(rows[0][0], vec![txt("More")]);
}
