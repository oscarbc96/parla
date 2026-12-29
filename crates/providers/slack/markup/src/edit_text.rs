//! A message's `rich_text` back to the markup the composer edits, in the
//! composer's canonical marker form (mrkdwn has no underline and the server's
//! fallback `text` writes styles in other shapes, so the blocks are the source).
//!
//! The marker placement must stay in step with `serialize_with` in
//! `crates/desktop/components/src/live_format.rs`: the composer only accepts
//! markers when `serialize(parse(text)) == text`, otherwise the line stays literal.
//! Change one side and you change the other.

use domain::{Block, Broadcast, Inline, ListStyle, Style, UNDERLINE_MARK};
use serde_json::Value;
use serde_json::value::RawValue;

/// Marker per style kind, in the composer's `StyleKind` order: bold, italic,
/// underline, strike, code.
const MARKS: [&str; 5] = ["*", "_", UNDERLINE_MARK, "~", "`"];
const BOLD: u8 = 0;
const ITALIC: u8 = 1;
const UNDERLINE: u8 = 2;
const STRIKE: u8 = 3;
const CODE: u8 = 4;

/// The wire markup to edit a message with, rebuilt from its `blocks`. `None`
/// (keep the message's own mrkdwn `text`) when a block is not `rich_text`, an
/// element is of an unknown type or cannot be written back faithfully, or the
/// result is blank.
pub fn edit_text(blocks: Option<&RawValue>) -> Option<String> {
    blocks_to_wire(blocks?)
}

/// The wire markup (mrkdwn plus the underline marker) a draft's `blocks`
/// stand for, in the composer's canonical form; the inverse of
/// [`crate::outgoing`] for the blocks it builds. `None` when a part cannot be
/// written back faithfully or the result is blank.
pub fn blocks_to_wire(blocks: &RawValue) -> Option<String> {
    let v: Value = serde_json::from_str(blocks.get()).ok()?;
    if !supported(&v) {
        return None;
    }
    let parsed = crate::tidy::blocks(crate::blocks::blocks_from_value(
        &v,
        &crate::blocks::Ctx::inert(),
    ));
    let mut out = String::with_capacity(blocks.get().len() / 4);
    for (n, b) in parsed.iter().enumerate() {
        if n > 0 {
            out.push('\n');
        }
        write_block(b, &mut out)?;
    }
    (!out.trim().is_empty()).then_some(out)
}

/// Only `rich_text` blocks of known elements: the shared parser drops what it
/// does not know, which would lose it from the edit.
fn supported(v: &Value) -> bool {
    let Some(blocks) = v.as_array() else {
        return false;
    };
    blocks.iter().all(|b| {
        b.get("type").and_then(Value::as_str) == Some("rich_text")
            && elements(b).iter().all(|e| match ty(e) {
                "rich_text_section" | "rich_text_quote" | "rich_text_preformatted" => {
                    inlines_supported(e)
                }
                "rich_text_list" => elements(e)
                    .iter()
                    .all(|i| ty(i) == "rich_text_section" && inlines_supported(i)),
                _ => false,
            })
    })
}

fn inlines_supported(e: &Value) -> bool {
    elements(e).iter().all(|i| {
        matches!(
            ty(i),
            "text" | "link" | "user" | "channel" | "usergroup" | "broadcast" | "emoji"
        )
    })
}

fn ty(v: &Value) -> &str {
    v.get("type").and_then(Value::as_str).unwrap_or("")
}

fn elements(v: &Value) -> &[Value] {
    v.get("elements")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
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

fn write_block(b: &Block, out: &mut String) -> Option<()> {
    match b {
        Block::Paragraph(items) => {
            out.push_str(&render_inlines(items)?);
            Some(())
        }
        Block::Quote(inner) => {
            let [Block::Paragraph(items)] = inner.as_slice() else {
                return None;
            };
            let body = render_inlines(items)?;
            out.push_str("> ");
            out.push_str(&body.replace('\n', "\n> "));
            Some(())
        }
        Block::Code { lang, text, links } => {
            let tag = lang.as_deref().unwrap_or("");
            // A tag that would not read back as itself would change the code.
            let known = tag.is_empty() || domain::code_fence::language_id(tag) == Some(tag);
            if !known || text.contains("```") {
                return None;
            }
            out.push_str("```");
            out.push_str(tag);
            out.push('\n');
            let mut at = 0;
            for l in links.iter() {
                let label = &text[l.range.clone()];
                // What would not read back as this link.
                if label.contains('\n') || !crate::mrkdwn::is_address(&l.url) {
                    return None;
                }
                escape_into(out, &text[at..l.range.start]);
                out.push('<');
                escape_into(out, &l.url.replace('|', "%7C"));
                out.push('|');
                escape_into(out, label);
                out.push('>');
                at = l.range.end;
            }
            escape_into(out, &text[at..]);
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
                    ListStyle::Bullet | ListStyle::Check { .. } => out.push_str("• "),
                    ListStyle::Ordered { start } => {
                        let n = start.saturating_add(u32::try_from(i).unwrap_or(u32::MAX));
                        out.push_str(&n.to_string());
                        out.push_str(". ");
                    }
                }
                let line = render_inlines(item)?;
                if line.contains('\n') {
                    return None;
                }
                out.push_str(&line);
            }
            Some(())
        }
        _ => None,
    }
}

/// Plain text of a run plus the byte ranges of each style kind.
#[derive(Default)]
struct Run {
    plain: String,
    ranges: [Vec<(usize, usize)>; 5],
}

impl Run {
    /// Appends `text` with the style kinds in the bit set `kinds`; touching
    /// ranges of one kind merge.
    fn push(&mut self, text: &str, kinds: u8) {
        let s = self.plain.len();
        self.plain.push_str(text);
        let e = self.plain.len();
        if s == e {
            return;
        }
        for (k, ranges) in self.ranges.iter_mut().enumerate() {
            if (kinds >> k) & 1 == 0 {
                continue;
            }
            match ranges.last_mut() {
                Some(last) if last.1 == s => last.1 = e,
                _ => ranges.push((s, e)),
            }
        }
    }

    /// The text with its markers placed as the composer's `serialize_with` does.
    fn finish(self) -> String {
        let Run { plain, ranges } = self;
        let mut ins: Vec<Insert> = Vec::new();
        // Inline segments, one per line of each range.
        let mut segs: Vec<(usize, usize, u8)> = Vec::new();
        for (kind, rs) in ranges.iter().enumerate() {
            for &(s, e) in rs {
                let mut off = s;
                for seg in plain[s..e].split('\n') {
                    segs.push((off, off + seg.len(), kind as u8));
                    off += seg.len() + 1;
                }
            }
        }
        let key = |x: &(usize, usize, u8)| (x.0, std::cmp::Reverse(x.1), x.2);
        segs.sort_by_key(key);
        // Markers must nest: a segment that crosses the end of the one it sits in is split there.
        let mut open_ends: Vec<usize> = Vec::new();
        let mut i = 0;
        while i < segs.len() {
            let (s, mut e, kind) = segs[i];
            i += 1;
            while open_ends.last().is_some_and(|t| *t <= s) {
                open_ends.pop();
            }
            if let Some(&top) = open_ends.last()
                && top < e
            {
                let rest = (top, e, kind);
                let at = i + segs[i..].partition_point(|x| key(x) < key(&rest));
                segs.insert(at, rest);
                e = top;
            }
            let seg = &plain[s..e];
            let lead = seg.len() - seg.trim_start().len();
            let trail = seg.len() - seg.trim_end().len();
            let (s, e) = (s + lead, e.saturating_sub(trail));
            if s >= e {
                continue;
            }
            open_ends.push(e);
            let mk = MARKS[usize::from(kind)];
            ins.push(Insert {
                pos: s,
                class: 2,
                len_key: usize::MAX - (e - s),
                kind_key: kind,
                text: mk,
            });
            ins.push(Insert {
                pos: e,
                class: 1,
                len_key: e - s,
                kind_key: u8::MAX - kind,
                text: mk,
            });
        }
        ins.sort_by_key(|i| (i.pos, i.class, i.len_key, i.kind_key));
        let mut out = String::with_capacity(plain.len() + ins.len() * 2);
        let mut at = 0;
        for i in &ins {
            out.push_str(&plain[at..i.pos]);
            out.push_str(i.text);
            at = i.pos;
        }
        out.push_str(&plain[at..]);
        out
    }
}

struct Insert {
    pos: usize,
    class: u8,
    len_key: usize,
    kind_key: u8,
    text: &'static str,
}

fn kinds_of(s: Style) -> u8 {
    (u8::from(s.bold) << BOLD)
        | (u8::from(s.italic) << ITALIC)
        | (u8::from(s.underline) << UNDERLINE)
        | (u8::from(s.strike) << STRIKE)
}

fn render_inlines(items: &[Inline]) -> Option<String> {
    let mut run = Run::default();
    let mut tok = String::new();
    for i in items {
        match i {
            Inline::Text { text, style } => {
                tok.clear();
                escape_into(&mut tok, text);
                run.push(&tok, kinds_of(*style));
            }
            Inline::Code(t) => {
                if t.contains('`') || t.is_empty() {
                    return None;
                }
                tok.clear();
                escape_into(&mut tok, t);
                run.push(&tok, 1 << CODE);
            }
            Inline::Link { url, label, style } => {
                let url = url.replace('|', "%7C");
                tok.clear();
                tok.push('<');
                escape_into(&mut tok, &url);
                if let Some(l) = label.as_deref().filter(|l| *l != url) {
                    tok.push('|');
                    escape_into(&mut tok, &l.replace(['\r', '\n'], " "));
                }
                tok.push('>');
                run.push(&tok, kinds_of(*style));
            }
            Inline::User { id, .. } => run.push(&format!("<@{}>", id.0), 0),
            Inline::Conversation { id, .. } => run.push(&format!("<#{}>", id.0), 0),
            Inline::Group { id, .. } => run.push(&format!("<!subteam^{id}>"), 0),
            Inline::Broadcast(b) => run.push(
                match b {
                    Broadcast::Here => "<!here>",
                    Broadcast::Channel => "<!channel>",
                    Broadcast::Everyone => "<!everyone>",
                },
                0,
            ),
            Inline::Emoji(e) => run.push(&format!(":{}:", crate::emoji::slack_emoji_name(e)), 0),
            Inline::LineBreak => run.push("\n", 0),
            Inline::Date { .. } => return None,
        }
    }
    Some(run.finish())
}
