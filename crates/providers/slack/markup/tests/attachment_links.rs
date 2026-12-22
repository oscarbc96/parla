//! PAR-126: attachment text outside `mrkdwn_in`, and the fallback, still
//! decode links and entities the way Slack does; only formatting stays off.

use domain::{Block, Inline, Style};
use serde_json::value::RawValue;
use slack_markup::parse_attachments;

fn raw(s: &str) -> Box<RawValue> {
    RawValue::from_string(s.to_string()).unwrap()
}

fn txt(s: &str) -> Inline {
    Inline::Text {
        text: s.into(),
        style: Style::default(),
    }
}

fn link(url: &str, label: &str) -> Inline {
    Inline::Link {
        url: url.into(),
        label: Some(label.into()),
        style: Style::default(),
    }
}

#[test]
fn pretext_outside_mrkdwn_in_keeps_links_and_entities() {
    let atts = raw(
        r#"[{"pretext":"Opened by <https://x.test/apps/ci|ci[bot]> in a &amp; b",
            "text":"*body*","mrkdwn_in":["text"]}]"#,
    );
    let b = parse_attachments(&atts);
    let Block::Paragraph(p) = &b[0] else {
        panic!("{:?}", b[0])
    };
    assert_eq!(
        p,
        &vec![
            txt("Opened by "),
            link("https://x.test/apps/ci", "ci[bot]"),
            txt(" in a & b"),
        ]
    );
}

#[test]
fn plain_text_keeps_links_and_entities_but_no_formatting() {
    let atts = raw(
        r#"[{"text":"*not bold* <https://x.test/a?b=1&amp;c=2|PR &lt;1&gt;> :tada:","mrkdwn_in":[]}]"#,
    );
    let b = parse_attachments(&atts);
    let Block::Card(c) = &b[0] else {
        panic!("{:?}", b[0])
    };
    assert_eq!(
        c.body,
        vec![Block::Paragraph(vec![
            txt("*not bold* "),
            link("https://x.test/a?b=1&c=2", "PR <1>"),
            txt(" :tada:"),
        ])]
    );
}

#[test]
fn fallback_keeps_links_and_entities() {
    let atts = raw(r#"[{"fallback":"[repo] <https://x.test/pr/1|#1 Fix &amp; test>","id":3}]"#);
    let b = parse_attachments(&atts);
    let Block::Card(c) = &b[0] else {
        panic!("{:?}", b[0])
    };
    assert_eq!(
        c.body,
        vec![Block::Paragraph(vec![
            txt("[repo] "),
            link("https://x.test/pr/1", "#1 Fix & test"),
        ])]
    );
}

#[test]
fn title_and_author_decode_entities() {
    let atts = raw(
        r#"[{"title":"Fix &lt;tag&gt; &amp; more","title_link":"https://x.test/t",
            "author_name":"A &amp; B"}]"#,
    );
    let b = parse_attachments(&atts);
    let Block::Card(c) = &b[0] else {
        panic!("{:?}", b[0])
    };
    assert_eq!(c.title, Some(link("https://x.test/t", "Fix <tag> & more")));
    assert_eq!(c.author, Some(vec![txt("A & B")]));
}

fn title_of(json: &str) -> Inline {
    let b = parse_attachments(&raw(json));
    let Block::Card(c) = &b[0] else {
        panic!("{:?}", b[0])
    };
    c.title.clone().expect("title")
}

#[test]
fn title_written_as_a_link_renders_as_a_link() {
    let t = title_of(
        r#"[{"title":"<https://x.test/pr/1?a=1&amp;b=2|#1 Update a &amp; b>","text":"t"}]"#,
    );
    assert_eq!(t, link("https://x.test/pr/1?a=1&b=2", "#1 Update a & b"));
}

#[test]
fn title_link_wins_over_a_link_inside_the_title() {
    let t = title_of(
        r#"[{"title":"Fix <https://x.test/a|a &lt;1&gt;>","title_link":"https://x.test/b"}]"#,
    );
    assert_eq!(t, link("https://x.test/b", "Fix a <1>"));
}
