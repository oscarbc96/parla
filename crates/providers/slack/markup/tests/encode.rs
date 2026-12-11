use domain::{
    Broadcast, ComposedSpan, ComposedText, ContentEncoder, ConversationId, EmojiRef, Inline, UserId,
};
use slack_markup::SlackEncoder;

fn span(range: std::ops::Range<usize>, inline: Inline) -> ComposedSpan {
    ComposedSpan { range, inline }
}

#[test]
fn encoder_escapes_user_text() {
    let t = ComposedText::plain("a<b & c>");
    assert_eq!(SlackEncoder.encode(&t), "a&lt;b &amp; c&gt;");
}

#[test]
fn typed_token_lookalike_stays_text() {
    let t = ComposedText::plain("<@U1> and <!here>");
    assert_eq!(SlackEncoder.encode(&t), "&lt;@U1&gt; and &lt;!here&gt;");
}

#[test]
fn encoder_writes_mention_tokens() {
    let text = "hi @Ana Lopez in #general :tada: @here @channel @everyone @design & <x>";
    let at = |s: &str| {
        let i = text.find(s).unwrap();
        i..i + s.len()
    };
    let spans = vec![
        span(
            at("@Ana Lopez"),
            Inline::User {
                id: UserId("U1".into()),
                label: None,
            },
        ),
        span(
            at("#general"),
            Inline::Conversation {
                id: ConversationId("C1".into()),
                label: None,
            },
        ),
        span(
            at(":tada:"),
            Inline::Emoji(EmojiRef {
                shortcode: "tada".into(),
                unicode: None,
                skin_tone: None,
            }),
        ),
        span(at("@here"), Inline::Broadcast(Broadcast::Here)),
        span(at("@channel"), Inline::Broadcast(Broadcast::Channel)),
        span(at("@everyone"), Inline::Broadcast(Broadcast::Everyone)),
        span(
            at("@design"),
            Inline::Group {
                id: "S9".into(),
                label: None,
            },
        ),
    ];
    let t = ComposedText::new(text, spans);
    assert_eq!(
        SlackEncoder.encode(&t),
        "hi <@U1> in <#C1> :tada: <!here> <!channel> <!everyone> <!subteam^S9> &amp; &lt;x&gt;"
    );
}

#[test]
fn span_label_is_not_escaped_twice_or_leaked() {
    let text = "@A&B x";
    let t = ComposedText::new(
        text,
        vec![span(
            0..4,
            Inline::User {
                id: UserId("U2".into()),
                label: None,
            },
        )],
    );
    assert_eq!(SlackEncoder.encode(&t), "<@U2> x");
}

#[test]
fn encoder_writes_links_in_slack_syntax() {
    let text = "see the docs & more";
    let i = text.find("the docs").unwrap();
    let link = |label: Option<&str>| {
        vec![span(
            i..i + "the docs".len(),
            Inline::Link {
                url: "https://example.com/a?b=1&c=<2>".into(),
                label: label.map(Into::into),
                style: Default::default(),
            },
        )]
    };
    let t = ComposedText::new(text, link(Some("the docs")));
    assert_eq!(
        SlackEncoder.encode(&t),
        "see <https://example.com/a?b=1&amp;c=&lt;2&gt;|the docs> &amp; more"
    );
    // A link whose text is its own address needs no label.
    let url = "https://example.com/x";
    let t = ComposedText::new(
        url,
        vec![span(
            0..url.len(),
            Inline::Link {
                url: url.into(),
                label: None,
                style: Default::default(),
            },
        )],
    );
    assert_eq!(SlackEncoder.encode(&t), "<https://example.com/x>");
}

#[test]
fn decoder_turns_tokens_back_into_spans() {
    let t = SlackEncoder.decode(
        "hi <@U1> in <#C1|general> <!here> <https://x.test/a?b=1&amp;c=2|docs> &lt;x&gt; *b*",
    );
    assert_eq!(&*t.text, "hi @U1 in #general @here docs <x> *b*");
    let kinds: Vec<_> = t
        .spans
        .iter()
        .map(|s| (&t.text[s.range.clone()], &s.inline))
        .collect();
    assert_eq!(kinds.len(), 4);
    assert_eq!(kinds[0].0, "@U1");
    assert!(matches!(kinds[0].1, Inline::User { id, .. } if id.0.as_ref() == "U1"));
    assert_eq!(kinds[1].0, "#general");
    assert!(matches!(kinds[1].1, Inline::Conversation { id, .. } if id.0.as_ref() == "C1"));
    assert_eq!(kinds[2].0, "@here");
    assert!(matches!(kinds[2].1, Inline::Broadcast(Broadcast::Here)));
    assert_eq!(kinds[3].0, "docs");
    assert!(
        matches!(kinds[3].1, Inline::Link { url, .. } if url.as_ref() == "https://x.test/a?b=1&c=2")
    );
}

#[test]
fn decode_then_encode_keeps_the_markup() {
    for m in [
        "plain *bold* _it_ ~s~ `c`",
        "ask <@U1> about <#C1> <!channel>",
        "see <https://x.test|the docs> and <https://y.test>",
        "a &lt;b&gt; &amp; c",
        "<!subteam^S1> go",
        "was <!date^1700000000^{date_short}|Nov 14> ok <!foo|bar>",
    ] {
        assert_eq!(SlackEncoder.encode(&SlackEncoder.decode(m)), m, "{m}");
    }
}

#[test]
fn group_mentions_decode_without_a_double_at() {
    let t = SlackEncoder.decode("hi <!subteam^S1|@eng> and <!subteam^S2>");
    assert_eq!(&*t.text, "hi @eng and @S2");
    assert_eq!(t.spans.len(), 2);
    assert_eq!(
        SlackEncoder.encode(&t),
        "hi <!subteam^S1> and <!subteam^S2>"
    );
}

#[test]
fn date_and_unknown_commands_survive_as_one_unit_each() {
    let m = "at <!date^1700000000^{date_short}|Nov 14> <!foo|bar>";
    let t = SlackEncoder.decode(m);
    assert_eq!(&*t.text, "at Nov 14 bar");
    assert_eq!(t.spans.len(), 2);
    assert_eq!(SlackEncoder.encode(&t), m);
}

fn emoji_text(tone: Option<u8>) -> ComposedText {
    let text = "go :wave: now";
    ComposedText {
        text: text.into(),
        spans: vec![span(
            3..9,
            Inline::Emoji(EmojiRef {
                shortcode: "wave".into(),
                unicode: None,
                skin_tone: tone,
            }),
        )],
    }
}

#[test]
fn encoder_writes_emoji_skin_tone() {
    assert_eq!(
        SlackEncoder.encode(&emoji_text(Some(3))),
        "go :wave::skin-tone-4: now"
    );
    assert_eq!(SlackEncoder.encode(&emoji_text(None)), "go :wave: now");
}

#[test]
fn emoji_skin_tone_round_trips() {
    for tone in 1..=5u8 {
        let wire = SlackEncoder.encode(&emoji_text(Some(tone)));
        let parsed = slack_markup::parse_mrkdwn(&wire);
        let found = parsed
            .blocks
            .iter()
            .any(|b| format!("{b:?}").contains(&format!("skin_tone: Some({tone})")));
        assert!(found, "tone {tone} lost in {wire}: {parsed:?}");
    }
}

fn link_span(range: std::ops::Range<usize>, url: &str) -> ComposedSpan {
    span(
        range,
        Inline::Link {
            url: url.into(),
            label: None,
            style: Default::default(),
        },
    )
}

fn inlines(m: &str) -> Vec<Inline> {
    let r = slack_markup::parse_mrkdwn(m);
    r.blocks
        .iter()
        .flat_map(|b| match b {
            domain::Block::Paragraph(v) => v.clone(),
            _ => vec![],
        })
        .collect()
}

#[test]
fn link_url_with_pipe_is_percent_encoded_and_parses_back_whole() {
    let url = "https://grafana.example/explore?q=a|b";
    let text = "the docs";
    let t = ComposedText::new(text, vec![link_span(0..text.len(), url)]);
    let m = SlackEncoder.encode(&t);
    assert_eq!(m, "<https://grafana.example/explore?q=a%7Cb|the docs>");
    let links: Vec<_> = inlines(&m)
        .into_iter()
        .filter_map(|i| match i {
            Inline::Link { url, .. } => Some(url),
            _ => None,
        })
        .collect();
    assert_eq!(links.len(), 1);
    assert_eq!(&*links[0], "https://grafana.example/explore?q=a%7Cb");
}

#[test]
fn bare_url_link_with_pipe_gets_no_label_part() {
    let url = "https://grafana.example/explore?q=a|b";
    let t = ComposedText::new(url, vec![link_span(0..url.len(), url)]);
    assert_eq!(
        SlackEncoder.encode(&t),
        "<https://grafana.example/explore?q=a%7Cb>"
    );
}

#[test]
fn link_label_spanning_lines_stays_one_link() {
    let text = "line1\nline2";
    let t = ComposedText::new(text, vec![link_span(0..text.len(), "https://x.test")]);
    let m = SlackEncoder.encode(&t);
    assert_eq!(m, "<https://x.test|line1 line2>");
    let all = inlines(&m);
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(matches!(&all[0], Inline::Link { .. }));
}

#[test]
fn composed_links_round_trip_through_markup() {
    let text = "see the docs and https://b.test/x now";
    let a = text.find("the docs").unwrap();
    let b = text.find("https://b.test/x").unwrap();
    let link = |range: std::ops::Range<usize>, url: &str, label: Option<&str>| {
        span(
            range,
            Inline::Link {
                url: url.into(),
                label: label.map(Into::into),
                style: Default::default(),
            },
        )
    };
    let t = ComposedText::new(
        text,
        vec![
            link(a..a + 8, "https://a.test/d?x=1&y=2", Some("the docs")),
            link(b..b + 16, "https://b.test/x", None),
        ],
    );
    let markup = SlackEncoder.encode(&t);
    assert_eq!(
        markup,
        "see <https://a.test/d?x=1&amp;y=2|the docs> and <https://b.test/x> now"
    );
    let back = SlackEncoder.decode(&markup);
    assert_eq!(back.text, t.text);
    assert_eq!(back.spans.len(), 2);
    for (got, want) in back.spans.iter().zip(&t.spans) {
        assert_eq!(got.range, want.range);
        match (&got.inline, &want.inline) {
            (Inline::Link { url: g, .. }, Inline::Link { url: w, .. }) => assert_eq!(g, w),
            other => panic!("not links: {other:?}"),
        }
    }
    assert_eq!(SlackEncoder.encode(&back), markup);
}
