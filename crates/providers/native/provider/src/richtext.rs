//! Protocol rich text (section 8.7) to and from the domain's neutral rich text.

use std::sync::Arc;

use domain as d;
use domain::{ComposedText, ConversationId, FileRef, ImageRef, Mention, UserId};
use protocol as p;

/// A block or inline type this version does not know: the caller shows the
/// message's plain `text` instead (section 8.7).
#[derive(Debug, PartialEq, Eq)]
pub struct UnknownContent;

type R<T> = Result<T, UnknownContent>;

/// Mentions are the `user`, `user_group` and `broadcast` inlines and nothing else.
pub fn mentions(content: &p::Content) -> Arc<[Mention]> {
    fn walk_inlines(items: &[p::Inline], out: &mut Vec<Mention>) {
        for i in items {
            match i {
                p::Inline::User { id } => out.push(Mention::User(UserId(id.as_str().into()))),
                p::Inline::UserGroup { id } => out.push(Mention::Group(id.as_str().into())),
                p::Inline::Broadcast { scope } => out.push(Mention::Broadcast(match scope {
                    p::BroadcastScope::Here => d::Broadcast::Here,
                    p::BroadcastScope::Channel => d::Broadcast::Channel,
                    _ => d::Broadcast::Everyone,
                })),
                p::Inline::Link { inlines, .. } => walk_inlines(inlines, out),
                _ => {}
            }
        }
    }
    fn walk(blocks: &[p::Block], out: &mut Vec<Mention>) {
        for b in blocks {
            match b {
                p::Block::Paragraph { inlines } | p::Block::Heading { inlines, .. } => {
                    walk_inlines(inlines, out)
                }
                p::Block::Quote { blocks } => walk(blocks, out),
                p::Block::List { items, .. } => {
                    items.iter().for_each(|i| walk_inlines(&i.inlines, out))
                }
                p::Block::Table { rows, .. } => rows
                    .iter()
                    .flatten()
                    .for_each(|cell| walk_inlines(cell, out)),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&content.blocks, &mut out);
    out.dedup();
    out.into()
}

/// Rich text for a message; `files` resolves `image` blocks, which name a file id.
pub fn to_rich(content: &p::Content, files: &[FileRef]) -> R<d::RichText> {
    let blocks = content
        .blocks
        .iter()
        .map(|b| block(b, files))
        .collect::<R<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    Ok(d::RichText {
        blocks: blocks.into(),
    })
}

fn inlines(items: &[p::Inline]) -> R<Vec<d::Inline>> {
    items.iter().map(inline).collect()
}

fn inline_plain(items: &[d::Inline]) -> Option<Arc<str>> {
    let t = d::RichText {
        blocks: Arc::from(vec![d::Block::Paragraph(items.to_vec())]),
    }
    .plain_text();
    (!t.is_empty()).then(|| t.into())
}

fn inline(i: &p::Inline) -> R<d::Inline> {
    Ok(match i {
        p::Inline::Text { text, style } if style.code => d::Inline::Code(text.as_str().into()),
        p::Inline::Text { text, style } => d::Inline::Text {
            text: text.as_str().into(),
            style: d::Style {
                bold: style.bold,
                italic: style.italic,
                strike: style.strike,
                underline: false,
            },
        },
        p::Inline::Link { url, inlines: l } => d::Inline::Link {
            url: url.as_str().into(),
            label: inline_plain(&inlines(l)?),
            style: d::Style::default(),
        },
        p::Inline::User { id } => d::Inline::User {
            id: UserId(id.as_str().into()),
            label: None,
        },
        p::Inline::Conversation { id } => d::Inline::Conversation {
            id: ConversationId(id.as_str().into()),
            label: None,
        },
        p::Inline::UserGroup { id } => d::Inline::Group {
            id: id.as_str().into(),
            label: None,
        },
        p::Inline::Broadcast { scope } => d::Inline::Broadcast(match scope {
            p::BroadcastScope::Here => d::Broadcast::Here,
            p::BroadcastScope::Channel => d::Broadcast::Channel,
            p::BroadcastScope::Everyone => d::Broadcast::Everyone,
            p::BroadcastScope::Other(_) => return Err(UnknownContent),
        }),
        p::Inline::Emoji { name, unicode } => match (name, unicode) {
            (None, None) => return Err(UnknownContent),
            (name, unicode) => d::Inline::Emoji(d::EmojiRef {
                shortcode: name
                    .as_deref()
                    .map(|n| n.trim_matches(':'))
                    .or(unicode.as_deref())
                    .unwrap_or_default()
                    .into(),
                unicode: unicode.as_deref().map(Into::into),
                skin_tone: None,
            }),
        },
        p::Inline::Date { ts, format } => d::Inline::Date {
            unix: (*ts / 1_000_000) as i64,
            fallback: format
                .clone()
                .unwrap_or_else(|| (*ts / 1_000_000).to_string())
                .into(),
        },
        p::Inline::LineBreak {} => d::Inline::LineBreak,
        p::Inline::Unknown(_) => return Err(UnknownContent),
    })
}

fn block(b: &p::Block, files: &[FileRef]) -> R<Vec<d::Block>> {
    Ok(vec![match b {
        p::Block::Paragraph { inlines: i } => d::Block::Paragraph(inlines(i)?),
        p::Block::Heading { inlines: i, .. } => d::Block::Heading(inlines(i)?),
        p::Block::Quote { blocks } => d::Block::Quote(
            blocks
                .iter()
                .map(|b| block(b, files))
                .collect::<R<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect(),
        ),
        p::Block::Code { text, language } => d::Block::Code {
            lang: language.as_deref().map(Into::into),
            text: text.as_str().into(),
            links: Default::default(),
        },
        p::Block::List {
            style,
            start,
            items,
        } => {
            // The domain's list has one indent per block: split a run of items
            // at every change of indent.
            let mut out: Vec<d::Block> = Vec::new();
            let mut run: Vec<Vec<d::Inline>> = Vec::new();
            let mut run_indent = 0u32;
            let mut next_start = start.unwrap_or(1);
            let mut flush =
                |run: &mut Vec<Vec<d::Inline>>, indent: u32, out: &mut Vec<d::Block>| {
                    if run.is_empty() {
                        return;
                    }
                    let n = run.len() as u32;
                    let style = match style {
                        p::ListStyle::Ordered => d::ListStyle::Ordered { start: next_start },
                        p::ListStyle::Bullet => d::ListStyle::Bullet,
                        p::ListStyle::Other(_) => return,
                    };
                    next_start += n;
                    out.push(d::Block::List {
                        style,
                        indent: indent.min(u32::from(u8::MAX)) as u8,
                        items: std::mem::take(run),
                    });
                };
            if matches!(style, p::ListStyle::Other(_)) {
                return Err(UnknownContent);
            }
            for item in items {
                if !run.is_empty() && item.indent != run_indent {
                    flush(&mut run, run_indent, &mut out);
                }
                run_indent = item.indent;
                run.push(inlines(&item.inlines)?);
            }
            flush(&mut run, run_indent, &mut out);
            return Ok(out);
        }
        p::Block::Divider {} => d::Block::Divider,
        p::Block::Image { file, alt, .. } => {
            let alt: Arc<str> = alt.as_deref().unwrap_or("").into();
            match files.iter().find(|f| &*f.id.0 == file.as_str()) {
                Some(f) => match &f.download {
                    Some(u) => d::Block::Image {
                        source: ImageRef::Provider(u.clone()),
                        alt,
                        title: f.title.clone(),
                    },
                    None => d::Block::Unsupported { fallback: alt },
                },
                None => d::Block::Unsupported { fallback: alt },
            }
        }
        p::Block::Table { rows, header } => d::Block::Table {
            header: *header,
            controls: Vec::new(),
            rows: rows
                .iter()
                .map(|r| r.iter().map(|c| inlines(c)).collect::<R<Vec<_>>>())
                .collect::<R<Vec<_>>>()?,
        },
        p::Block::Card {
            title,
            url,
            description,
            site,
            ..
        } => d::Block::Card(d::Card {
            color: None,
            author: None,
            title: Some(d::Inline::Link {
                url: url.as_str().into(),
                label: title.as_deref().map(Into::into),
                style: d::Style::default(),
            }),
            body: description
                .iter()
                .map(|t| d::Block::Paragraph(vec![plain_inline(t)]))
                .collect(),
            fields: Vec::new(),
            image: None,
            thumb: None,
            footer: site.as_deref().map(|s| vec![plain_inline(s)]),
        }),
        p::Block::Call { kind, .. } => d::Block::Call(d::CallCard {
            kind: match kind.as_deref() {
                Some("huddle") | None => d::CallKind::Live,
                Some(other) => d::CallKind::External {
                    provider: other.into(),
                },
            },
            title: None,
            join_url: None,
            started: None,
            ended: None,
            participants: Arc::from([]),
            created_by: None,
        }),
        p::Block::Unknown(_) => return Err(UnknownContent),
    }])
}

fn plain_inline(t: &str) -> d::Inline {
    d::Inline::Text {
        text: t.into(),
        style: d::Style::default(),
    }
}

// ---- composed text -> protocol content

/// Structure for text with mentions, emoji or links; `None` for plain text,
/// which the server turns into a paragraph itself.
pub fn from_composed(t: &ComposedText) -> Option<p::Content> {
    // The protocol has no underline: the neutral marker is dropped.
    let t = &t.without_underline_marks();
    if t.spans.is_empty() {
        return None;
    }
    let mut spans: Vec<&domain::ComposedSpan> = t.spans.iter().collect();
    spans.sort_by_key(|s| s.range.start);
    let mut out: Vec<p::Inline> = Vec::new();
    let mut at = 0usize;
    for s in spans {
        if s.range.start < at || s.range.end > t.text.len() {
            continue;
        }
        if !t.text.is_char_boundary(s.range.start) || !t.text.is_char_boundary(s.range.end) {
            continue;
        }
        push_text(&mut out, &t.text[at..s.range.start]);
        let label = &t.text[s.range.clone()];
        out.push(span_inline(&s.inline, label));
        at = s.range.end;
    }
    push_text(&mut out, &t.text[at..]);
    Some(p::Content {
        blocks: vec![p::Block::Paragraph { inlines: out }],
    })
}

/// Text with `\n` becomes text and line breaks.
fn push_text(out: &mut Vec<p::Inline>, s: &str) {
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.push(p::Inline::LineBreak {});
        }
        if !line.is_empty() {
            out.push(p::Inline::Text {
                text: line.to_owned(),
                style: p::TextStyle::default(),
            });
        }
    }
}

fn span_inline(i: &d::Inline, label: &str) -> p::Inline {
    match i {
        d::Inline::User { id, .. } => p::Inline::User {
            id: id.0.to_string(),
        },
        d::Inline::Conversation { id, .. } => p::Inline::Conversation {
            id: id.0.to_string(),
        },
        d::Inline::Group { id, .. } => p::Inline::UserGroup { id: id.to_string() },
        d::Inline::Broadcast(b) => p::Inline::Broadcast {
            scope: match b {
                d::Broadcast::Here => p::BroadcastScope::Here,
                d::Broadcast::Channel => p::BroadcastScope::Channel,
                d::Broadcast::Everyone => p::BroadcastScope::Everyone,
            },
        },
        d::Inline::Emoji(e) => match &e.unicode {
            Some(u) => p::Inline::Emoji {
                name: None,
                unicode: Some(u.to_string()),
            },
            None => p::Inline::Emoji {
                name: Some(format!(":{}:", e.shortcode)),
                unicode: None,
            },
        },
        d::Inline::Link { url, .. } => p::Inline::Link {
            url: url.to_string(),
            inlines: vec![p::Inline::Text {
                text: label.to_owned(),
                style: p::TextStyle::default(),
            }],
        },
        // Composer spans are only the kinds above; keep the typed text.
        _ => p::Inline::Text {
            text: label.to_owned(),
            style: p::TextStyle::default(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::ContentEncoder as _;
    use serde_json::json;

    fn content(v: serde_json::Value) -> p::Content {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn blocks_and_inlines_map() {
        let c = content(json!({"blocks":[
            {"type":"heading","level":2,"inlines":[{"type":"text","text":"T"}]},
            {"type":"paragraph","inlines":[
                {"type":"text","text":"a","style":{"bold":true,"italic":true}},
                {"type":"text","text":"c","style":{"code":true}},
                {"type":"link","url":"https://x.test","inlines":[{"type":"text","text":"X"}]},
                {"type":"user","id":"u1"},{"type":"conversation","id":"c1"},
                {"type":"user_group","id":"g1"},{"type":"broadcast","scope":"here"},
                {"type":"emoji","name":":tada:"},{"type":"emoji","unicode":"\u{1F44D}"},
                {"type":"date","ts":5000000,"format":"{date}"},{"type":"line_break"}]},
            {"type":"quote","blocks":[{"type":"paragraph","inlines":[{"type":"text","text":"q"}]}]},
            {"type":"code","text":"let x;","language":"rust"},
            {"type":"divider"},
            {"type":"table","header":true,"rows":[[[{"type":"text","text":"h"}]]]}
        ]}));
        let r = to_rich(&c, &[]).unwrap();
        assert_eq!(r.blocks.len(), 6);
        assert!(matches!(&r.blocks[0], d::Block::Heading(_)));
        let d::Block::Paragraph(i) = &r.blocks[1] else {
            panic!()
        };
        assert_eq!(i.len(), 11);
        assert!(matches!(&i[0], d::Inline::Text { style, .. } if style.bold && style.italic));
        assert!(matches!(&i[1], d::Inline::Code(t) if &**t == "c"));
        assert!(matches!(&i[2], d::Inline::Link { label: Some(l), .. } if &**l == "X"));
        assert!(
            matches!(&i[7], d::Inline::Emoji(e) if &*e.shortcode == "tada" && e.unicode.is_none())
        );
        assert!(matches!(&i[9], d::Inline::Date { unix: 5, .. }));
        assert!(matches!(&r.blocks[2], d::Block::Quote(b) if b.len() == 1));
        assert!(matches!(&r.blocks[3], d::Block::Code { lang: Some(l), .. } if &**l == "rust"));
        assert!(matches!(&r.blocks[5], d::Block::Table { header: true, .. }));
    }

    #[test]
    fn list_splits_at_indent_changes() {
        let c = content(
            json!({"blocks":[{"type":"list","style":"ordered","start":3,"items":[
            {"inlines":[{"type":"text","text":"a"}]},
            {"inlines":[{"type":"text","text":"b"}]},
            {"inlines":[{"type":"text","text":"c"}],"indent":1}]}]}),
        );
        let r = to_rich(&c, &[]).unwrap();
        assert_eq!(r.blocks.len(), 2);
        assert!(
            matches!(&r.blocks[0], d::Block::List { style: d::ListStyle::Ordered { start: 3 }, indent: 0, items } if items.len() == 2)
        );
        assert!(matches!(
            &r.blocks[1],
            d::Block::List {
                style: d::ListStyle::Ordered { start: 5 },
                indent: 1,
                ..
            }
        ));
    }

    #[test]
    fn unknown_block_or_inline_asks_for_the_text_fallback() {
        let c = content(json!({"blocks":[{"type":"hologram","x":1}]}));
        assert_eq!(to_rich(&c, &[]), Err(UnknownContent));
        let c = content(json!({"blocks":[{"type":"paragraph","inlines":[{"type":"sparkle"}]}]}));
        assert_eq!(to_rich(&c, &[]), Err(UnknownContent));
        let c = content(json!({"blocks":[{"type":"quote","blocks":[{"type":"hologram"}]}]}));
        assert_eq!(to_rich(&c, &[]), Err(UnknownContent));
    }

    #[test]
    fn mentions_come_from_inlines_only() {
        let c = content(json!({"blocks":[{"type":"paragraph","inlines":[
            {"type":"text","text":"@carol"},{"type":"user","id":"u2"},
            {"type":"user_group","id":"g"},{"type":"broadcast","scope":"channel"}]}]}));
        let m = mentions(&c);
        assert_eq!(m.len(), 3);
        assert_eq!(m[2], Mention::Broadcast(d::Broadcast::Channel));
    }

    #[test]
    fn the_underline_marker_never_reaches_the_wire() {
        let m = domain::UNDERLINE_MARK;
        let t = ComposedText::plain(&format!("a {m}b{m} c"));
        assert_eq!(from_composed(&t), None);
        assert_eq!(crate::ext::NativeEncoder.encode(&t), "a b c");
        let text = format!("{m}x{m} @bob");
        let s = text.find('@').unwrap();
        let t = ComposedText::new(
            &text,
            vec![domain::ComposedSpan {
                range: s..s + 4,
                inline: d::Inline::User {
                    id: UserId("u2".into()),
                    label: None,
                },
            }],
        );
        let c = from_composed(&t).unwrap();
        let p::Block::Paragraph { inlines } = &c.blocks[0] else {
            panic!()
        };
        assert_eq!(
            inlines[0],
            p::Inline::Text {
                text: "x ".into(),
                style: p::TextStyle::default()
            }
        );
        assert!(!serde_json::to_string(&c).unwrap().contains('\u{2}'));
    }

    #[test]
    fn composed_text_without_spans_is_left_to_the_server() {
        assert_eq!(from_composed(&ComposedText::plain("hello")), None);
    }

    #[test]
    fn composed_spans_become_inlines() {
        let t = ComposedText::new(
            "hi @bob\nsee #general",
            vec![
                domain::ComposedSpan {
                    range: 3..7,
                    inline: d::Inline::User {
                        id: UserId("u2".into()),
                        label: None,
                    },
                },
                domain::ComposedSpan {
                    range: 12..20,
                    inline: d::Inline::Conversation {
                        id: ConversationId("c1".into()),
                        label: None,
                    },
                },
            ],
        );
        let c = from_composed(&t).unwrap();
        let p::Block::Paragraph { inlines } = &c.blocks[0] else {
            panic!()
        };
        assert_eq!(
            inlines,
            &vec![
                p::Inline::Text {
                    text: "hi ".into(),
                    style: p::TextStyle::default()
                },
                p::Inline::User { id: "u2".into() },
                p::Inline::LineBreak {},
                p::Inline::Text {
                    text: "see ".into(),
                    style: p::TextStyle::default()
                },
                p::Inline::Conversation { id: "c1".into() },
            ]
        );
        // Round trip through the wire shape.
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<p::Content>(&s).unwrap(), c);
    }
}
