//! Converts the simple text markup of the channel-json layout to the
//! protocol's rich text: `*bold*`, `_italic_`, `~strike~`, `` `code` ``,
//! fenced code, `> quote` lines, `<url|label>` links, `<@ID>` and
//! `<#ID|name>` mentions, `<!here>`, `<!channel>`, `<!everyone>` and the
//! entities `&amp;`, `&lt;`, `&gt;`.

use parla_protocol::{Block, BroadcastScope, Content, Inline, TextStyle};

/// Resolves source ids to local ids while converting.
pub struct Ctx<'a> {
    pub user: &'a dyn Fn(&str) -> Option<String>,
    pub conversation: &'a dyn Fn(&str) -> Option<String>,
}

/// Text to rich text. Never fails: what it does not understand stays text.
pub fn convert(text: &str, ctx: &Ctx) -> Content {
    let mut blocks = Vec::new();
    let mut para: Vec<&str> = Vec::new();
    let mut quote: Vec<&str> = Vec::new();
    let mut fence: Option<Vec<&str>> = None;
    let flush_para = |para: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            blocks.push(Block::Paragraph {
                inlines: lines(para, ctx),
            });
            para.clear();
        }
    };
    let flush_quote = |quote: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !quote.is_empty() {
            blocks.push(Block::Quote {
                blocks: vec![Block::Paragraph {
                    inlines: lines(quote, ctx),
                }],
            });
            quote.clear();
        }
    };
    for line in text.lines() {
        if let Some(f) = fence.as_mut() {
            if let Some(end) = line.strip_suffix("```") {
                if !end.is_empty() {
                    f.push(end);
                }
                blocks.push(code_block(f));
                fence = None;
            } else {
                f.push(line);
            }
            continue;
        }
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("```") {
            flush_para(&mut para, &mut blocks);
            flush_quote(&mut quote, &mut blocks);
            if let Some(inner) = rest.strip_suffix("```") {
                blocks.push(code_block(&[inner]));
            } else {
                fence = Some(if rest.is_empty() { vec![] } else { vec![rest] });
            }
            continue;
        }
        if let Some(q) = t.strip_prefix("&gt; ").or_else(|| t.strip_prefix("> ")) {
            flush_para(&mut para, &mut blocks);
            quote.push(q);
            continue;
        }
        flush_quote(&mut quote, &mut blocks);
        if t.is_empty() {
            flush_para(&mut para, &mut blocks);
        } else {
            para.push(line);
        }
    }
    if let Some(f) = fence {
        blocks.push(code_block(&f));
    }
    flush_para(&mut para, &mut blocks);
    flush_quote(&mut quote, &mut blocks);
    if blocks.is_empty() {
        blocks.push(Block::Paragraph { inlines: vec![] });
    }
    Content { blocks }
}

fn code_block(lines: &[&str]) -> Block {
    Block::Code {
        text: decode(&lines.join("\n")),
        language: None,
    }
}

fn lines(ls: &[&str], ctx: &Ctx) -> Vec<Inline> {
    let mut out = Vec::new();
    for (n, l) in ls.iter().enumerate() {
        if n > 0 {
            out.push(Inline::LineBreak {});
        }
        let chars: Vec<char> = l.chars().collect();
        inlines(&chars, TextStyle::default(), ctx, &mut out);
    }
    merge(out)
}

fn decode(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn text(out: &mut Vec<Inline>, buf: &mut String, style: &TextStyle) {
    if !buf.is_empty() {
        out.push(Inline::Text {
            text: std::mem::take(buf),
            style: style.clone(),
        });
    }
}

fn find_close(chars: &[char], from: usize, d: char) -> Option<usize> {
    let mut j = from;
    while j < chars.len() {
        if chars[j] == '<'
            && let Some(e) = chars[j..].iter().position(|c| *c == '>')
        {
            j += e + 1;
            continue;
        }
        if chars[j] == d
            && j > from
            && !chars[j - 1].is_whitespace()
            && chars.get(j + 1).is_none_or(|n| !n.is_alphanumeric())
        {
            return Some(j);
        }
        j += 1;
    }
    None
}

fn inlines(chars: &[char], style: TextStyle, ctx: &Ctx, out: &mut Vec<Inline>) {
    let mut buf = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev_ok = i == 0 || !chars[i - 1].is_alphanumeric();
        match c {
            '&' => {
                let rest: String = chars[i..chars.len().min(i + 5)].iter().collect();
                if rest.starts_with("&amp;") {
                    buf.push('&');
                    i += 5;
                } else if rest.starts_with("&lt;") {
                    buf.push('<');
                    i += 4;
                } else if rest.starts_with("&gt;") {
                    buf.push('>');
                    i += 4;
                } else {
                    buf.push('&');
                    i += 1;
                }
            }
            '<' => {
                let end = chars[i..].iter().position(|c| *c == '>');
                let token = end.map(|e| chars[i + 1..i + e].iter().collect::<String>());
                match token.filter(|t| !t.contains('<') && !t.is_empty()) {
                    Some(t) => {
                        text(out, &mut buf, &style);
                        token_inline(&t, &style, ctx, out);
                        i += t.chars().count() + 2;
                    }
                    None => {
                        buf.push('<');
                        i += 1;
                    }
                }
            }
            '`' if prev_ok || i == 0 => match chars[i + 1..].iter().position(|c| *c == '`') {
                Some(e) if e > 0 => {
                    text(out, &mut buf, &style);
                    let mut st = style.clone();
                    st.code = true;
                    out.push(Inline::Text {
                        text: decode(&chars[i + 1..i + 1 + e].iter().collect::<String>()),
                        style: st,
                    });
                    i += e + 2;
                }
                _ => {
                    buf.push(c);
                    i += 1;
                }
            },
            '*' | '_' | '~' if prev_ok && chars.get(i + 1).is_some_and(|n| !n.is_whitespace()) => {
                match find_close(chars, i + 1, c) {
                    Some(j) if j > i + 1 => {
                        text(out, &mut buf, &style);
                        let mut st = style.clone();
                        match c {
                            '*' => st.bold = true,
                            '_' => st.italic = true,
                            _ => st.strike = true,
                        }
                        inlines(&chars[i + 1..j], st, ctx, out);
                        i = j + 1;
                    }
                    _ => {
                        buf.push(c);
                        i += 1;
                    }
                }
            }
            ':' if prev_ok => {
                let name: String = chars[i + 1..]
                    .iter()
                    .take_while(|c| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || "_+-".contains(**c)
                    })
                    .collect();
                let n = name.chars().count();
                if (1..=64).contains(&n) && chars.get(i + 1 + n) == Some(&':') {
                    text(out, &mut buf, &style);
                    out.push(Inline::Emoji {
                        name: Some(name),
                        unicode: None,
                    });
                    i += n + 2;
                } else {
                    buf.push(c);
                    i += 1;
                }
            }
            _ => {
                buf.push(c);
                i += 1;
            }
        }
    }
    text(out, &mut buf, &style);
}

fn token_inline(t: &str, style: &TextStyle, ctx: &Ctx, out: &mut Vec<Inline>) {
    let plain = |s: String, out: &mut Vec<Inline>| {
        out.push(Inline::Text {
            text: s,
            style: style.clone(),
        })
    };
    if let Some(id) = t.strip_prefix('@') {
        let id = id.split('|').next().unwrap_or(id);
        match (ctx.user)(id) {
            Some(u) => out.push(Inline::User { id: u }),
            None => plain(format!("@{id}"), out),
        }
    } else if let Some(rest) = t.strip_prefix('#') {
        let (id, name) = rest.split_once('|').unwrap_or((rest, rest));
        match (ctx.conversation)(id) {
            Some(c) => out.push(Inline::Conversation { id: c }),
            None => plain(format!("#{name}"), out),
        }
    } else if let Some(cmd) = t.strip_prefix('!') {
        let scope = match cmd.split('|').next().unwrap_or("") {
            "here" => Some(BroadcastScope::Here),
            "channel" => Some(BroadcastScope::Channel),
            "everyone" => Some(BroadcastScope::Everyone),
            _ => None,
        };
        match scope {
            Some(scope) => out.push(Inline::Broadcast { scope }),
            None => plain(cmd.split_once('|').map_or(cmd, |(_, l)| l).to_owned(), out),
        }
    } else {
        let (url, label) = t.split_once('|').map_or((t, None), |(u, l)| (u, Some(l)));
        let ok = ["http://", "https://", "mailto:"]
            .iter()
            .any(|p| url.starts_with(p))
            && !url.chars().any(|c| c.is_whitespace() || c.is_control());
        if ok {
            let label = label.filter(|l| !l.is_empty()).unwrap_or(url);
            out.push(Inline::Link {
                url: decode(url),
                inlines: vec![Inline::Text {
                    text: decode(label),
                    style: style.clone(),
                }],
            });
        } else {
            plain(decode(t), out);
        }
    }
}

fn merge(v: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(v.len());
    for i in v {
        if let (Some(Inline::Text { text: a, style: sa }), Inline::Text { text: b, style: sb }) =
            (out.last_mut(), &i)
            && sa == sb
        {
            a.push_str(b);
            continue;
        }
        out.push(i);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(s: &str) -> Content {
        let u = |id: &str| (id == "U1").then(|| "u_local".to_owned());
        let c = |id: &str| (id == "C1").then(|| "c_local".to_owned());
        convert(
            s,
            &Ctx {
                user: &u,
                conversation: &c,
            },
        )
    }

    fn first(c: &Content) -> Vec<Inline> {
        match &c.blocks[0] {
            Block::Paragraph { inlines } => inlines.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn styles_links_and_mentions() {
        let c = conv("a *b* _c_ ~d~ `e` <https://x.org/p|site> <@U1> <#C1|gen> &lt;");
        let v = first(&c);
        assert!(
            v.iter()
                .any(|i| matches!(i, Inline::Text { text, style } if text == "b" && style.bold))
        );
        assert!(
            v.iter()
                .any(|i| matches!(i, Inline::Text { text, style } if text == "c" && style.italic))
        );
        assert!(
            v.iter()
                .any(|i| matches!(i, Inline::Text { text, style } if text == "d" && style.strike))
        );
        assert!(
            v.iter()
                .any(|i| matches!(i, Inline::Text { text, style } if text == "e" && style.code))
        );
        assert!(
            v.iter()
                .any(|i| matches!(i, Inline::Link { url, .. } if url == "https://x.org/p"))
        );
        assert!(v.contains(&Inline::User {
            id: "u_local".into()
        }));
        assert!(v.contains(&Inline::Conversation {
            id: "c_local".into()
        }));
    }

    #[test]
    fn snake_case_and_bad_links_stay_text() {
        let v = first(&conv("snake_case_word <javascript:alert(1)> 2 * 3 * 4"));
        assert!(
            v.iter()
                .all(|i| matches!(i, Inline::Text { style, .. } if style.is_plain()))
        );
    }

    #[test]
    fn fences_and_quotes() {
        let c = conv("&gt; quoted\n```\nlet a = 1;\n```\nafter");
        assert!(matches!(c.blocks[0], Block::Quote { .. }));
        assert!(matches!(&c.blocks[1], Block::Code { text, .. } if text == "let a = 1;"));
        assert!(matches!(c.blocks[2], Block::Paragraph { .. }));
    }
}
