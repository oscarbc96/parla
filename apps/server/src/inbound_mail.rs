//! Posting to a conversation by email: the configuration, the forwarding
//! address format and the reduction of a raw RFC 5322 message to what a chat
//! message needs (sender, subject, text, attachments).
//!
//! The server does not listen for SMTP. The operator's mail system hands
//! each message over `POST /v1/inbound/mail` (see `http::email_posting`).
//! Parsing is `mail-parser`'s; this module never renders HTML and never
//! interprets the text it extracts.

use mail_parser::{HeaderName, MessageParser, PartKind, PartRole};
use parla_protocol::{Block, Content, Inline, TextStyle};

use crate::auth::tokens::{hex, random_bytes, sha256_hex};

/// Largest message the relay may hand over unless configured otherwise.
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 10 * 1024 * 1024;

/// Most recipient addresses of one message that are looked at.
pub const MAX_RECIPIENTS: usize = 20;

/// The `inbound_mail.*` settings: present when the operator wired a relay.
#[derive(Clone)]
pub struct InboundMailConfig {
    /// The domain the forwarding addresses live at (`mail.example.org`).
    pub domain: String,
    /// Shared secret the relay sends in `X-Parla-Inbound-Secret`.
    pub secret: String,
    /// Largest accepted message body, bytes.
    pub max_message_bytes: usize,
}

impl std::fmt::Debug for InboundMailConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InboundMailConfig")
            .field("domain", &self.domain)
            .field("secret", &"<redacted>")
            .field("max_message_bytes", &self.max_message_bytes)
            .finish()
    }
}

impl InboundMailConfig {
    /// `local@domain` for a new address.
    pub fn address(&self, local: &str) -> String {
        format!("{local}@{}", self.domain)
    }
}

/// A new random local part: 160 bits, lower-case hex (mail systems fold the
/// case of a local part, so it must not matter).
pub fn new_local_part() -> String {
    hex(&random_bytes(20))
}

/// What the store keeps of a local part.
pub fn local_hash(local: &str) -> String {
    sha256_hex(&local.to_ascii_lowercase())
}

/// The local part of `addr` when it is at `domain` (case-insensitive).
pub fn local_at(addr: &str, domain: &str) -> Option<String> {
    let addr = addr.trim().trim_start_matches('<').trim_end_matches('>');
    let (local, host) = addr.rsplit_once('@')?;
    (host.eq_ignore_ascii_case(domain) && !local.is_empty() && local.len() <= 128)
        .then(|| local.to_ascii_lowercase())
}

/// The envelope recipients a relay put in `X-Parla-Envelope-To`: addresses
/// separated by commas, optionally in angle brackets.
pub fn envelope_recipients(values: &[&str]) -> Vec<String> {
    values
        .iter()
        .flat_map(|v| v.split(','))
        .map(|a| {
            a.trim()
                .trim_start_matches('<')
                .trim_end_matches('>')
                .trim()
        })
        .filter(|a| !a.is_empty())
        .take(MAX_RECIPIENTS)
        .map(str::to_owned)
        .collect()
}

/// A file carried by the message.
#[derive(Debug, Clone)]
pub struct MailFile {
    pub name: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// A message reduced to what is posted.
#[derive(Debug, Clone, Default)]
pub struct Inbound {
    pub message_id: Option<String>,
    /// Address of the sender (`From`, else the return path).
    pub from: String,
    pub subject: String,
    /// Plain text: `text/plain`, else HTML reduced to text.
    pub body: String,
    pub files: Vec<MailFile>,
    /// `Auto-Submitted` is present and not `no`.
    pub auto_submitted: bool,
    /// `Precedence` is `bulk`, `list` or `junk`.
    pub bulk: bool,
    /// The return path is the null path (`<>`): a bounce or an auto reply.
    pub null_return_path: bool,
}

fn first_token(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw)
        .trim()
        .split(|c: char| c == ';' || c == '(' || c.is_whitespace())
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn header_token(m: &mail_parser::Message<'_>, name: &str) -> Option<String> {
    m.headers()
        .get(HeaderName::from(name))
        .map(|h| first_token(h.raw_value()))
}

/// Keeps `\n` and `\t`, drops other control characters, folds line ends.
pub fn clean_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\r' => {
                if it.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// One line of header text: no control characters, bounded.
pub fn one_line(s: &str, max_chars: usize) -> String {
    let flat: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().take(max_chars).collect()
}

fn media_type(p: &mail_parser::MessagePart<'_>) -> String {
    match p.content_type() {
        Some(ct) => match ct.subtype() {
            Some(sub) => format!("{}/{}", ct.ctype(), sub).to_ascii_lowercase(),
            None => "application/octet-stream".into(),
        },
        None => "application/octet-stream".into(),
    }
}

/// Parses `raw`; `None` when it holds no header at all.
pub fn parse(raw: &[u8]) -> Option<Inbound> {
    let msg = MessageParser::new().parse(raw)?;
    if msg.headers().is_empty() {
        return None;
    }
    let mut out = Inbound {
        message_id: msg
            .message_id()
            .map(|m| one_line(m, 998))
            .filter(|m| !m.is_empty()),
        subject: one_line(msg.subject().unwrap_or(""), 300),
        ..Inbound::default()
    };
    if let Some(from) = msg.from().and_then(|a| a.first()) {
        // The display name is not authenticated: only the address is kept.
        out.from = from.address().unwrap_or("").trim().to_owned();
    }
    if out.from.is_empty() {
        out.from = msg.return_address().unwrap_or("").trim().to_owned();
    }
    out.from = one_line(&out.from, 254);
    out.auto_submitted = header_token(&msg, "Auto-Submitted").is_some_and(|v| v != "no");
    out.bulk = header_token(&msg, "Precedence")
        .is_some_and(|v| matches!(v.as_str(), "bulk" | "list" | "junk"));
    out.null_return_path = msg
        .headers()
        .get(HeaderName::from("Return-Path"))
        .is_some_and(|h| {
            String::from_utf8_lossy(h.raw_value())
                .trim()
                .trim_start_matches(':')
                .trim()
                == "<>"
        });
    // Text parts as text, HTML (when there is no text version) reduced to
    // text by the parser. Nothing here is rendered.
    let bodies: Vec<String> = msg
        .text_bodies()
        .map(|t| clean_text(&t).trim().to_owned())
        .filter(|t| !t.is_empty())
        .collect();
    out.body = bodies.join("\n\n");
    // Attachments, and inline media the body refers to.
    for (n, part) in msg
        .root()
        .parts()
        .filter(|p| matches!(p.role(), PartRole::Attachment | PartRole::MediaBody))
        .enumerate()
    {
        let (bytes, mime) = match part.kind() {
            PartKind::Message(_) => (part.raw().to_vec(), "message/rfc822".to_owned()),
            _ => (part.decoded().into_owned(), media_type(&part)),
        };
        let name = part
            .attachment_name()
            .map(|n| one_line(n, 200))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| {
                let ext = match mime.as_str() {
                    "message/rfc822" => "eml",
                    "image/png" => "png",
                    "image/jpeg" => "jpg",
                    "image/gif" => "gif",
                    "image/webp" => "webp",
                    "text/plain" => "txt",
                    _ => "bin",
                };
                format!("attachment-{}.{ext}", n + 1)
            });
        out.files.push(MailFile { name, mime, bytes });
    }
    Some(out)
}

// ------------------------------------------------------------ rendering

/// The words around the body of a posted mail.
pub struct Header<'a> {
    pub subject: &'a str,
    pub from: &'a str,
    /// Display name of the address's creator.
    pub on_behalf_of: &'a str,
}

fn text_inline(s: &str) -> Inline {
    text(s, TextStyle::default())
}

fn text(s: &str, style: TextStyle) -> Inline {
    Inline::Text {
        text: s.to_owned(),
        style,
    }
}

fn styled(s: &str, bold: bool, italic: bool) -> Block {
    Block::Paragraph {
        inlines: vec![text(
            s,
            TextStyle {
                bold,
                italic,
                ..TextStyle::default()
            },
        )],
    }
}

/// The message content: subject, sender and creator, a divider, then the
/// body as plain text paragraphs. Only `text` and `line_break` inlines are
/// made, so nothing in a mail can become a mention, a broadcast or a link.
pub fn render(h: &Header<'_>, body: &str, truncated: bool, notes: &[String]) -> Content {
    // Only the address: the display name of a mail is not authenticated and
    // could imitate another sender or the wording after it.
    let sender = if h.from.is_empty() {
        "an unknown sender"
    } else {
        h.from
    };
    let subject = if h.subject.is_empty() {
        "(no subject)"
    } else {
        h.subject
    };
    let mut blocks = vec![
        styled(subject, true, false),
        styled(
            &format!(
                "Email from {sender}, posted on behalf of {}",
                h.on_behalf_of
            ),
            false,
            true,
        ),
        Block::Divider {},
    ];
    for para in body.split("\n\n") {
        let para = para.trim_matches('\n');
        if para.trim().is_empty() {
            continue;
        }
        let mut inlines = vec![];
        for (n, line) in para.split('\n').enumerate() {
            if n > 0 {
                inlines.push(Inline::LineBreak {});
            }
            inlines.push(text(line, TextStyle::default()));
        }
        blocks.push(Block::Paragraph { inlines });
    }
    if truncated {
        blocks.push(styled(
            "The message was cut here; the full text is attached.",
            false,
            true,
        ));
    }
    for n in notes {
        blocks.push(styled(n, false, true));
    }
    Content { blocks }
}

/// Bytes of the message limit kept free for the notes after the body.
pub fn notes_reserve(max_text: usize) -> usize {
    (max_text / 5).min(800)
}

/// Room kept for the one note that can still be added once the body is cut:
/// the full text could not be attached, and why.
const FULL_TEXT_NOTE: usize = 90;

/// Most lines of a body that are looked at; the rest only goes to the
/// attached full text.
pub const MAX_BODY_LINES: usize = 1000;

fn cut_at(s: &str, n: usize) -> &str {
    if n >= s.len() {
        return s;
    }
    let mut end = n.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let cut = &s[..end];
    // Prefer ending on a line, when one ends in the last quarter.
    match cut.rfind('\n') {
        Some(p) if p >= end - end / 4 => &cut[..p],
        _ => cut,
    }
}

/// The start of `body` that is worth rendering: at most `max_text` bytes and
/// [`MAX_BODY_LINES`] lines, so what follows is never turned into nodes.
/// `true` when something was left out. Cost is bounded by the result, not by
/// the size of `body`.
pub fn precut(body: &str, max_text: usize) -> (&str, bool) {
    let mut end = body.len().min(max_text);
    let mut lines = 0;
    for (i, b) in body.as_bytes()[..end].iter().enumerate() {
        if *b == b'\n' {
            lines += 1;
            if lines >= MAX_BODY_LINES {
                end = i;
                break;
            }
        }
    }
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    (&body[..end], end < body.len())
}

fn fits_limit(c: &Content, max_text: usize) -> bool {
    crate::store::plain_text(c).len() <= max_text
        && serde_json::to_string(c).is_ok_and(|j| j.len() <= max_text * 3)
}

/// The part of `body` that fits the message limit (`max_text` bytes of plain
/// text, three times that as JSON) beside the header and the `notes`, and
/// whether it was cut. When it is cut, room is kept for the note that the
/// full text could not be attached.
pub fn fit_body(h: &Header<'_>, body: &str, max_text: usize, notes: &[String]) -> (String, bool) {
    let body = body.trim();
    let (pre, left_out) = precut(body, max_text);
    let pre = pre.trim_end();
    if !left_out && fits_limit(&render(h, pre, false, notes), max_text) {
        return (pre.to_owned(), false);
    }
    let mut with_room = notes.to_vec();
    with_room.push("x".repeat(FULL_TEXT_NOTE));
    let fits = |b: &str| fits_limit(&render(h, b, true, &with_room), max_text);
    let mut n = pre.len();
    for _ in 0..40 {
        let cut = cut_at(pre, n).trim_end();
        if fits(cut) {
            return (cut.to_owned(), true);
        }
        n = n * 85 / 100;
    }
    (String::new(), true)
}

/// [`render`], and when the result is still over the limit (a limit too small
/// for the header and the notes), the header with the cut marker only.
pub fn render_fitting(
    h: &Header<'_>,
    body: &str,
    truncated: bool,
    notes: &[String],
    max_text: usize,
) -> Content {
    let c = render(h, body, truncated, notes);
    if fits_limit(&c, max_text) {
        return c;
    }
    render(h, "", true, &[])
}

/// Content for text a hook rewrote: plain paragraphs, cut to the limit.
pub fn from_text(text: &str, max_text: usize) -> Content {
    let build = |t: &str| {
        let mut blocks = vec![];
        for para in t.split("\n\n") {
            let para = para.trim_matches('\n');
            if para.trim().is_empty() {
                continue;
            }
            let mut inlines = vec![];
            for (n, line) in para.split('\n').enumerate() {
                if n > 0 {
                    inlines.push(Inline::LineBreak {});
                }
                inlines.push(text_inline(line));
            }
            blocks.push(Block::Paragraph { inlines });
        }
        Content { blocks }
    };
    let (pre, _) = precut(text, max_text);
    let mut n = pre.len();
    for _ in 0..40 {
        let c = build(cut_at(pre, n));
        if fits_limit(&c, max_text) {
            return c;
        }
        n = n * 85 / 100;
    }
    Content { blocks: vec![] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_parts_match_case_insensitively_at_the_domain() {
        assert_eq!(
            local_at("<ABC123@Mail.Example.COM>", "mail.example.com").as_deref(),
            Some("abc123")
        );
        assert_eq!(local_at("abc@other.example.com", "mail.example.com"), None);
        assert_eq!(local_at("no-at-sign", "mail.example.com"), None);
        assert_eq!(local_hash("AbC"), local_hash("abc"));
    }

    #[test]
    fn envelope_values_split_on_commas_and_brackets() {
        let r = envelope_recipients(&["<a@x.example>, b@x.example", " ", "c@x.example"]);
        assert_eq!(r, ["a@x.example", "b@x.example", "c@x.example"]);
    }

    #[test]
    fn text_is_cleaned_and_headers_flattened() {
        assert_eq!(clean_text("a\r\nb\rc\u{0}d\te"), "a\nb\ncd\te");
        assert_eq!(one_line("a\r\nb   c", 10), "a b c");
        assert_eq!(one_line("abcdef", 3), "abc");
    }

    #[test]
    fn a_plain_message_is_reduced() {
        let raw = b"From: Ann <ann@example.com>\r\nTo: x@mail.example.org\r\nSubject: Hi\r\nMessage-ID: <m1@example.com>\r\nAuto-Submitted: auto-replied\r\n\r\nHello!\r\n";
        let m = parse(raw).unwrap();
        assert_eq!(m.from, "ann@example.com");
        assert_eq!(m.subject, "Hi");
        assert_eq!(m.body, "Hello!");
        assert_eq!(m.message_id.as_deref(), Some("m1@example.com"));
        assert!(m.auto_submitted);
        assert!(!m.bulk);
    }

    #[test]
    fn a_body_is_cut_by_bytes_and_lines_before_it_is_rendered() {
        let (p, cut) = precut("short", 1000);
        assert_eq!((p, cut), ("short", false));
        let accents = "é".repeat(100);
        let (p, cut) = precut(&accents, 51);
        assert!(cut && p.len() <= 51 && p.chars().all(|c| c == 'é'));
        let many = "a\n".repeat(100_000);
        let (p, cut) = precut(&many, 1 << 20);
        assert!(cut);
        assert_eq!(p.lines().count(), MAX_BODY_LINES);
    }

    #[test]
    fn the_sender_is_only_an_address_and_a_cut_body_leaves_room_for_the_notes() {
        let h = Header {
            subject: "S",
            from: "pat@example.com",
            on_behalf_of: "Bob",
        };
        let notes = vec!["n".repeat(100), "m".repeat(60)];
        let body = "line\n".repeat(500);
        let (shown, cut) = fit_body(&h, &body, 600, &notes);
        assert!(cut);
        let mut all = notes.clone();
        all.push("f".repeat(67));
        let c = render(&h, &shown, true, &all);
        assert!(crate::store::plain_text(&c).len() <= 600);
        assert!(crate::store::plain_text(&c).contains("Email from pat@example.com,"));
    }
}
