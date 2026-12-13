//! Message extension data, the content parser and the content encoder.
//!
//! The server's rich `content` rides in [`NativeMessageExt`] (persisted by
//! [`NativeCodec`]); the domain's `text` and `plain` carry the server's plain
//! `text`, which is also the fallback for a block this version cannot show.

use std::sync::Arc;

use domain::{
    ComposedText, ContentEncoder, ContentParser, ExtCodec, ExtKind, Message, ProviderExt, RichText,
};
use protocol as p;

use crate::richtext;

/// What the neutral message has no field for.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeMessageExt {
    pub content: p::Content,
}

pub struct NativeCodec;

const VERSION: u8 = 1;

impl ExtCodec for NativeCodec {
    fn encode(&self, kind: ExtKind, ext: &ProviderExt) -> Option<Vec<u8>> {
        if kind != ExtKind::Message {
            return None;
        }
        let e = ext.get::<NativeMessageExt>()?;
        let mut out = vec![VERSION];
        serde_json::to_writer(&mut out, &e.content).ok()?;
        Some(out)
    }

    fn decode(&self, kind: ExtKind, bytes: &[u8]) -> ProviderExt {
        if kind != ExtKind::Message {
            return ProviderExt::none();
        }
        match bytes.split_first() {
            Some((&VERSION, json)) => serde_json::from_slice::<p::Content>(json)
                .map(|content| ProviderExt::new(NativeMessageExt { content }))
                .unwrap_or_else(|_| ProviderExt::none()),
            _ => ProviderExt::none(),
        }
    }
}

pub struct NativeParser;

impl ContentParser for NativeParser {
    fn parse(&self, m: &Message) -> RichText {
        match m.ext.get::<NativeMessageExt>() {
            Some(e) => {
                richtext::to_rich(&e.content, &m.files).unwrap_or_else(|_| RichText::plain(&m.text))
            }
            None => RichText::plain(&m.text),
        }
    }
}

/// Marks encoder output that carries structure. A control character a person
/// cannot type into the composer, followed by the JSON of a `content`.
pub const STRUCTURED: &str = "\u{1}parla-content:";

pub struct NativeEncoder;

impl ContentEncoder for NativeEncoder {
    fn encode(&self, t: &ComposedText) -> String {
        let t = &t.without_underline_marks();
        match richtext::from_composed(t) {
            Some(c) => match serde_json::to_string(&c) {
                Ok(json) => format!("{STRUCTURED}{json}"),
                Err(_) => t.text.to_string(),
            },
            None => t.text.to_string(),
        }
    }
}

/// The request fields for encoder output: structured `content`, or plain `text`.
pub fn split_outgoing(s: &str) -> (Option<p::Content>, Option<String>) {
    if let Some(json) = s.strip_prefix(STRUCTURED)
        && let Ok(c) = serde_json::from_str::<p::Content>(json)
    {
        return (Some(c), None);
    }
    (None, Some(s.to_owned()))
}

pub fn codec() -> Arc<dyn ExtCodec> {
    Arc::new(NativeCodec)
}

pub fn parser() -> Arc<dyn ContentParser> {
    Arc::new(NativeParser)
}

pub fn encoder() -> Arc<dyn ContentEncoder> {
    Arc::new(NativeEncoder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain as rich;
    use domain::{ConversationId, MessageId};

    fn msg(text: &str, content: Option<p::Content>) -> Message {
        let id = MessageId {
            conversation: ConversationId("c".into()),
            ts: crate::map::ts_from_micros(1),
        };
        let mut m = Message::new(id, None, text.into());
        if let Some(content) = content {
            m.ext = ProviderExt::new(NativeMessageExt { content });
        }
        m
    }

    #[test]
    fn parser_uses_content_and_falls_back_to_text() {
        let known = p::Content::text("hello");
        let r = NativeParser.parse(&msg("hello", Some(known)));
        assert!(matches!(&r.blocks[0], rich::Block::Paragraph(_)));

        let unknown: p::Content =
            serde_json::from_str(r#"{"blocks":[{"type":"hologram"}]}"#).unwrap();
        let r = NativeParser.parse(&msg("[a hologram]", Some(unknown)));
        assert_eq!(r.plain_text(), "[a hologram]");

        assert_eq!(NativeParser.parse(&msg("bare", None)).plain_text(), "bare");
    }

    #[test]
    fn codec_round_trips_and_ignores_other_kinds() {
        let c = p::Content::text("x");
        let ext = ProviderExt::new(NativeMessageExt { content: c.clone() });
        let bytes = NativeCodec.encode(ExtKind::Message, &ext).unwrap();
        assert_eq!(bytes[0], 1);
        let back = NativeCodec.decode(ExtKind::Message, &bytes);
        assert_eq!(back.get::<NativeMessageExt>().unwrap().content, c);
        assert!(NativeCodec.encode(ExtKind::Member, &ext).is_none());
        assert!(
            NativeCodec
                .encode(ExtKind::Message, &ProviderExt::none())
                .is_none()
        );
        assert!(
            NativeCodec
                .decode(ExtKind::Message, &[9, 1, 2])
                .get::<NativeMessageExt>()
                .is_none()
        );
        assert!(
            NativeCodec
                .decode(ExtKind::Message, &[])
                .get::<NativeMessageExt>()
                .is_none()
        );
    }

    #[test]
    fn encoder_output_splits_back() {
        assert_eq!(
            split_outgoing(&NativeEncoder.encode(&ComposedText::plain("hi"))),
            (None, Some("hi".into()))
        );
        let t = ComposedText::new(
            "hi @bob",
            vec![domain::ComposedSpan {
                range: 3..7,
                inline: rich::Inline::User {
                    id: domain::UserId("u2".into()),
                    label: None,
                },
            }],
        );
        let (c, text) = split_outgoing(&NativeEncoder.encode(&t));
        assert!(text.is_none());
        assert_eq!(c.unwrap().blocks.len(), 1);
        // A text that merely looks like JSON stays text.
        assert_eq!(
            split_outgoing("{\"blocks\":[]}"),
            (None, Some("{\"blocks\":[]}".into()))
        );
    }
}
