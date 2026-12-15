//! A message's `rich_text` back to the markup the composer edits, with the
//! underline marker around underlined runs (mrkdwn has no underline, so the
//! plain `text` alone would lose it).

use domain::{Block, Broadcast, Inline, ListStyle, Style, UNDERLINE_MARK};
use serde_json::value::RawValue;

/// The wire markup to edit a message with, rebuilt from its `blocks` when they
/// hold underline. `None` (keep the message's own mrkdwn `text`) when nothing is
/// underlined or a part cannot be written back faithfully. Without underline
/// this is one substring search of the raw JSON.
pub fn edit_text(blocks: Option<&RawValue>) -> Option<String> {
    let raw = blocks?.get();
    if !raw.contains("\"underline\"") {
        return None;
    }
    let (out, underlined) = render(blocks?)?;
    (underlined && !out.trim().is_empty()).then_some(out)
}

/// The wire markup (mrkdwn plus the underline marker) a draft's `blocks`
/// stand for, underline or not; the inverse of [`crate::outgoing`] for the
/// blocks it builds. `None` when a part cannot be written back faithfully or
/// the result is blank.
pub fn blocks_to_wire(blocks: &RawValue) -> Option<String> {
    let (out, _) = render(blocks)?;
    (!out.trim().is_empty()).then_some(out)
}

/// The blocks as wire markup, and whether any text in it is underlined.
fn render(blocks: &RawValue) -> Option<(String, bool)> {
    let parsed = crate::parse_blocks(blocks);
    let mut out = String::with_capacity(blocks.get().len() / 4);
    let mut underlined = false;
    for (n, b) in parsed.iter().enumerate() {
        if n > 0 {
            out.push('\n');
        }
        write_block(b, &mut out, &mut underlined)?;
    }
    Some((out, underlined))
}

fn escape_into(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

fn write_block(b: &Block, out: &mut String, ul: &mut bool) -> Option<()> {
    match b {
        Block::Paragraph(items) => write_inlines(items, out, ul),
        Block::Quote(inner) => {
            let [Block::Paragraph(items)] = inner.as_slice() else {
                return None;
            };
            let mut body = String::new();
            write_inlines(items, &mut body, ul)?;
            out.push_str("> ");
            out.push_str(&body.replace('\n', "\n> "));
            Some(())
        }
        Block::Code { lang: None, text } => {
            if text.contains("```") {
                return None;
            }
            out.push_str("```\n");
            escape_into(out, text);
            out.push_str("\n```");
            Some(())
        }
        Block::List {
            style,
            indent,
            items,
        } => {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                out.push_str(&"    ".repeat(usize::from(*indent)));
                match style {
                    ListStyle::Bullet | ListStyle::Check { .. } => out.push_str("- "),
                    ListStyle::Ordered { start } => {
                        out.push_str(
                            &start
                                .saturating_add(u32::try_from(i).unwrap_or(u32::MAX))
                                .to_string(),
                        );
                        out.push_str(". ");
                    }
                }
                write_inlines(item, out, ul)?;
            }
            Some(())
        }
        _ => None,
    }
}

fn write_inlines(items: &[Inline], out: &mut String, ul: &mut bool) -> Option<()> {
    for i in items {
        match i {
            Inline::Text { text, style } => styled(out, text, *style, ul, |o, t| {
                escape_into(o, t);
            }),
            Inline::Code(t) => {
                if t.contains('`') || t.is_empty() {
                    return None;
                }
                out.push('`');
                escape_into(out, t);
                out.push('`');
            }
            Inline::Link { url, label, style } => {
                let url = url.replace('|', "%7C");
                let mut tok = String::from("<");
                escape_into(&mut tok, &url);
                if let Some(l) = label.as_deref().filter(|l| *l != url) {
                    tok.push('|');
                    escape_into(&mut tok, &l.replace(['\r', '\n'], " "));
                }
                tok.push('>');
                styled(out, &tok, *style, ul, |o, t| o.push_str(t));
            }
            Inline::User { id, .. } => {
                out.push_str(&format!("<@{}>", id.0));
            }
            Inline::Conversation { id, .. } => out.push_str(&format!("<#{}>", id.0)),
            Inline::Group { id, .. } => out.push_str(&format!("<!subteam^{id}>")),
            Inline::Broadcast(b) => out.push_str(match b {
                Broadcast::Here => "<!here>",
                Broadcast::Channel => "<!channel>",
                Broadcast::Everyone => "<!everyone>",
            }),
            Inline::Emoji(e) => {
                out.push(':');
                out.push_str(&crate::emoji::slack_emoji_name(e));
                out.push(':');
            }
            Inline::LineBreak => out.push('\n'),
            Inline::Date { .. } => return None,
        }
    }
    Some(())
}

/// `body` wrapped in the markers of `style`, underline outermost.
fn styled(
    out: &mut String,
    body: &str,
    style: Style,
    ul: &mut bool,
    write: impl Fn(&mut String, &str),
) {
    if style.underline {
        *ul = true;
        out.push_str(UNDERLINE_MARK);
    }
    let marks = [(style.bold, '*'), (style.italic, '_'), (style.strike, '~')];
    for (on, c) in marks {
        if on {
            out.push(c);
        }
    }
    write(out, body);
    for (on, c) in marks.into_iter().rev() {
        if on {
            out.push(c);
        }
    }
    if style.underline {
        out.push_str(UNDERLINE_MARK);
    }
}
