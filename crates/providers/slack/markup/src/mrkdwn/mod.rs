//! Block structure and inline formatting for Slack mrkdwn.
//!
//! Inline parsing is two passes, both linear: tokenise the line (code spans,
//! angle tokens and emoji become opaque atoms, `*_~` become delimiter
//! candidates), then resolve delimiters with a small stack.

use domain::{Block, CodeLink, Inline, Mention, RichText};

use crate::entities::{Angle, decode, parse_angle};

mod blocks;
mod inline;
mod tokenize;

use blocks::blocks_of;
pub(crate) use tokenize::emoji_only;

pub fn parse(text: &str) -> RichText {
    parse_from(text, false)
}

/// [`parse`] for what the composer wrote: in a code block only the
/// `<address|label>` an edit writes is a link, so a typed `<address>` stays.
pub(crate) fn parse_composed(text: &str) -> RichText {
    parse_from(text, true)
}

fn parse_from(text: &str, composed: bool) -> RichText {
    #[cfg(feature = "test-support")]
    crate::count_text_parse();
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("```") {
        let after = &rest[open + 3..];
        let Some(close) = after.find("```") else {
            break;
        };
        blocks_of(&rest[..open], &mut out);
        let (lang, mut code) = domain::code_fence::split(&after[..close]);
        code = code.strip_prefix('\n').unwrap_or(code);
        code = code.strip_suffix('\n').unwrap_or(code);
        let (text, links) = code_links(code, composed);
        out.push(Block::Code {
            lang: lang.map(Into::into),
            text: text.into(),
            links: links.into(),
        });
        rest = &after[close + 3..];
    }
    blocks_of(rest, &mut out);
    RichText { blocks: out.into() }
}

/// Whether the inside of a `<...>` token names an address to link in code.
/// Narrower than in prose: `<soap:Envelope>` is code.
pub(crate) fn is_address(token: &str) -> bool {
    let url = token.split('|').next().unwrap_or(token);
    url.contains("://") || url.starts_with("mailto:") || url.starts_with("tel:")
}

/// The text of a fenced code block with its link tokens read: each shows its
/// label, with the address beside the text. Linear in the length of `code`.
fn code_links(code: &str, composed: bool) -> (String, Vec<CodeLink>) {
    fn literal(out: &mut String, part: &str) {
        out.push_str(&decode(part).replace('\u{2}', ""));
    }
    let mut out = String::with_capacity(code.len());
    let mut links = Vec::new();
    // Start of the text not yet written, and of the search for the next `<`.
    let (mut written, mut at) = (0, 0);
    while let Some(open) = code[at..].find('<').map(|p| at + p) {
        let Some(end) = code[open + 1..]
            .find(['<', '>', '\n'])
            .map(|p| open + 1 + p)
        else {
            break;
        };
        at = end;
        let token = &code[open + 1..end];
        if code.as_bytes()[end] != b'>' || !is_address(token) || (composed && !token.contains('|'))
        {
            continue;
        }
        let Some(Angle::Inline(Inline::Link { url, label, .. })) = parse_angle(token) else {
            continue;
        };
        literal(&mut out, &code[written..open]);
        let from = out.len();
        out.push_str(&label.as_deref().unwrap_or(&url).replace('\u{2}', ""));
        links.push(CodeLink {
            range: from..out.len(),
            url,
        });
        written = end + 1;
    }
    literal(&mut out, &code[written..]);
    (out, links)
}

pub fn mentions(r: &RichText) -> Vec<Mention> {
    fn visit(items: &[Inline], out: &mut Vec<Mention>) {
        for i in items {
            let m = match i {
                Inline::User { id, .. } => Mention::User(id.clone()),
                Inline::Group { id, .. } => Mention::Group(id.clone()),
                Inline::Broadcast(b) => Mention::Broadcast(*b),
                _ => continue,
            };
            if !out.contains(&m) {
                out.push(m);
            }
        }
    }
    fn walk(b: &Block, out: &mut Vec<Mention>) {
        match b {
            Block::Paragraph(i) | Block::Heading(i) => visit(i, out),
            Block::Quote(bs) => bs.iter().for_each(|b| walk(b, out)),
            Block::List { items, .. } => items.iter().for_each(|i| visit(i, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    r.blocks.iter().for_each(|b| walk(b, &mut out));
    out
}
