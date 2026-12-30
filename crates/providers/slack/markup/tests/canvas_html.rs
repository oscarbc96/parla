use domain::{Block, ImageRef, Inline, ListStyle, RemoteUrl, Style};
use slack_markup::canvas_to_rich;

fn t(s: &str) -> Inline {
    Inline::Text {
        text: s.into(),
        style: Style::default(),
    }
}

fn blocks(html: &str) -> Vec<Block> {
    canvas_to_rich(html).blocks.to_vec()
}

#[test]
fn real_shape_heading_and_paragraphs() {
    let b = blocks(
        "<div class=\"quip-canvas-content\"><h1 id=\"x\">Title</h1><p id=\"y\" class=\"line\">Hello  <b>big</b>\n world</p></div>",
    );
    assert_eq!(
        b,
        vec![
            Block::Heading(vec![t("Title")]),
            Block::Paragraph(vec![
                t("Hello "),
                Inline::Text {
                    text: "big".into(),
                    style: Style {
                        bold: true,
                        ..Style::default()
                    }
                },
                t(" world"),
            ]),
        ]
    );
}

#[test]
fn empty_paragraphs_are_dropped_and_entities_decoded() {
    let b = blocks("<p class=\"line\"><br/></p><p>a &amp; b &lt;c&gt; &#65;&#x42; &nbsp;x</p>");
    assert_eq!(b, vec![Block::Paragraph(vec![t("a & b <c> AB \u{a0}x")])]);
}

#[test]
fn inline_styles_code_and_links() {
    let b = blocks(
        "<p><i>a</i><s>b</s><del>c</del><code>d</code><a href=\"https://example.test/x\">e</a><a href=\"https://example.test/y\">https://example.test/y</a><a href=\"javascript:alert(1)\">f</a></p>",
    );
    let Block::Paragraph(p) = &b[0] else { panic!() };
    assert_eq!(
        p[0],
        Inline::Text {
            text: "a".into(),
            style: Style {
                italic: true,
                ..Style::default()
            }
        }
    );
    assert!(matches!(&p[1], Inline::Text { style, .. } if style.strike));
    // Adjacent runs of one style merge ("b" and "c").
    assert!(matches!(&p[1], Inline::Text { text, .. } if &**text == "bc"));
    assert_eq!(p[2], Inline::Code("d".into()));
    assert_eq!(
        p[3],
        Inline::Link {
            url: "https://example.test/x".into(),
            label: Some("e".into()),
            style: Style::default()
        }
    );
    assert!(matches!(&p[4], Inline::Link { label: None, .. }));
    assert_eq!(p[5], t("f"));
}

#[test]
fn mentions_from_links_and_remote_ids() {
    let b = blocks(
        "<p><a href=\"https://a.slack.com/team/U0000001\">@Alice</a> <a href=\"https://a.slack.com/archives/C0000001\">#general</a> <control data-remote-id=\"U0000002\">Bob</control> <span data-remote-id=\"C0000002\">dev</span></p>",
    );
    let Block::Paragraph(p) = &b[0] else { panic!() };
    assert_eq!(
        p[0],
        Inline::User {
            id: domain::UserId("U0000001".into()),
            label: Some("Alice".into())
        }
    );
    assert_eq!(
        p[2],
        Inline::Conversation {
            id: domain::ConversationId("C0000001".into()),
            label: Some("general".into())
        }
    );
    assert!(matches!(&p[4], Inline::User { id, .. } if &*id.0 == "U0000002"));
    assert!(matches!(&p[6], Inline::Conversation { id, .. } if &*id.0 == "C0000002"));
}

#[test]
fn lists_nest_and_continue() {
    let b = blocks(
        "<ul><li>a<ul><li>b</li></ul></li><li>c</li></ul><ol start=\"3\"><li>x</li><li>y</li></ol>",
    );
    assert_eq!(
        b,
        vec![
            Block::List {
                style: ListStyle::Bullet,
                indent: 0,
                items: vec![vec![t("a")]]
            },
            Block::List {
                style: ListStyle::Bullet,
                indent: 1,
                items: vec![vec![t("b")]]
            },
            Block::List {
                style: ListStyle::Bullet,
                indent: 0,
                items: vec![vec![t("c")]]
            },
            Block::List {
                style: ListStyle::Ordered { start: 3 },
                indent: 0,
                items: vec![vec![t("x")], vec![t("y")]]
            },
        ]
    );
}

#[test]
fn ordered_numbering_continues_after_a_nested_list() {
    let b = blocks("<ol><li>a<ul><li>n</li></ul></li><li>b</li></ol>");
    assert!(matches!(
        &b[2],
        Block::List {
            style: ListStyle::Ordered { start: 2 },
            ..
        }
    ));
}

#[test]
fn checklist_items_are_their_own_lists() {
    let b = blocks(
        "<ul class=\"checklist\"><li class=\"unchecked\">a</li><li class=\"checked\">b</li></ul>",
    );
    assert_eq!(
        b,
        vec![
            Block::List {
                style: ListStyle::Check { checked: false },
                indent: 0,
                items: vec![vec![t("a")]]
            },
            Block::List {
                style: ListStyle::Check { checked: true },
                indent: 0,
                items: vec![vec![t("b")]]
            },
        ]
    );
}

#[test]
fn quote_code_divider_image_table() {
    let b = blocks(
        "<blockquote><p>q</p></blockquote><pre>a\n  b\n</pre><hr><img src=\"https://files.slack.com/f/x.png\" alt=\"A\"><img src=\"https://cdn.example.test/y.png\"><table><tr><th>h</th></tr><tr><td>c</td></tr></table>",
    );
    assert_eq!(b[0], Block::Quote(vec![Block::Paragraph(vec![t("q")])]));
    assert_eq!(
        b[1],
        Block::Code {
            lang: None,
            text: "a\n  b".into(),
            links: Default::default()
        }
    );
    assert_eq!(b[2], Block::Divider);
    assert_eq!(
        b[3],
        Block::Image {
            source: ImageRef::Provider(RemoteUrl("https://files.slack.com/f/x.png".into())),
            alt: "A".into(),
            title: None
        }
    );
    assert!(matches!(
        &b[4],
        Block::Image {
            source: ImageRef::Web(_),
            ..
        }
    ));
    assert_eq!(
        b[5],
        Block::Table {
            controls: Vec::new(),
            header: true,
            rows: vec![vec![vec![t("h")]], vec![vec![t("c")]]]
        }
    );
}

#[test]
fn unknown_tags_descend_and_junk_is_tolerated() {
    let b = blocks(
        "<section><weird>one</weird> <p>two<script>x()</script></p><!-- c --><div>three</div></section><p>unclosed <b>bold",
    );
    assert_eq!(b.len(), 4);
    assert_eq!(b[0], Block::Paragraph(vec![t("one")]));
    assert_eq!(b[1], Block::Paragraph(vec![t("two")]));
    assert_eq!(b[2], Block::Paragraph(vec![t("three")]));
    assert!(canvas_to_rich("").is_empty());
    let _ = canvas_to_rich("<<<>>></p></div><a href=\"");
}

#[test]
fn deep_nesting_does_not_overflow() {
    let html = "<div>".repeat(5000) + "x";
    let _ = canvas_to_rich(&html);
}

#[test]
fn fixture_file_parses() {
    let p = format!(
        "{}/../api/tests/fixtures/canvas/canvas.html",
        env!("CARGO_MANIFEST_DIR")
    );
    let b = blocks(&std::fs::read_to_string(p).unwrap());
    assert!(matches!(&b[0], Block::Heading(_)));
    assert!(b.iter().any(|b| matches!(b, Block::Table { .. })));
    assert!(b.iter().any(|b| matches!(
        b,
        Block::List {
            style: ListStyle::Check { checked: true },
            ..
        }
    )));
}

#[test]
fn a_message_permalink_stays_a_link_not_a_mention() {
    let b = blocks(
        "<p><a href=\"https://a.slack.com/archives/C0000001/p1700000000000100\">msg</a> <a href=\"https://a.slack.com/team/U0000001/extra\">who</a></p>",
    );
    let Block::Paragraph(p) = &b[0] else { panic!() };
    assert!(matches!(&p[0], Inline::Link { .. }), "{p:?}");
    assert!(matches!(&p[2], Inline::Link { .. }), "{p:?}");
}

/// A pathological ~1 MiB input must finish quickly (linear work).
fn fast(name: &str, html: String) {
    assert!(html.len() >= 1 << 20, "{name} too small");
    let t0 = std::time::Instant::now();
    let _ = canvas_to_rich(&html);
    let took = t0.elapsed();
    assert!(took.as_millis() < 800, "{name} took {took:?}");
}

#[test]
fn pathological_inputs_are_linear() {
    let mib = 1 << 20;
    fast("unterminated end tags", "</".repeat(mib / 2 + 1));
    fast("end tags, one > at the end", "</".repeat(mib / 2 + 1) + ">");
    fast("unterminated open tags", "<a ".repeat(mib / 3 + 1));
    fast("unterminated quotes", "<a x=\"".repeat(mib / 6 + 1));
    fast("ampersands", "&".repeat(mib));
    fast("raw text tags", "<script>x</script>".repeat(mib / 18 + 1));
    fast("unclosed raw text tags", "<style>".repeat(mib / 7 + 1));
    fast(
        "adjacent same-style text",
        "<span>a</span>".repeat(mib / 14 + 1),
    );
    fast("line breaks", "<br>".repeat(mib / 4 + 1));
    fast("entities", "&amp;".repeat(mib / 5 + 1));
}
