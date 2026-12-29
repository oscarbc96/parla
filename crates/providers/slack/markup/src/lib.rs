//! Slack mrkdwn into the neutral `domain` rich-text model.

mod attachments;
mod blocks;
mod calls;
mod canvas_html;
mod edit_text;
mod emoji;
mod emoji_table;
mod encode;
mod entities;
mod message;
mod mrkdwn;
mod outgoing;
mod rich_text;
mod tidy;

use domain::{Inline, Mention, RichText};
use serde_json::value::RawValue;

pub use attachments::parse_attachments;
pub use blocks::{element_options, emoji_off, label_text, parse_blocks};
pub use calls::huddle_card;
pub use canvas_html::canvas_to_rich;
pub use edit_text::{blocks_to_wire, edit_text};
pub use emoji::{emoji_ref, reaction_ref, slack_emoji_name};
pub use encode::SlackEncoder;
pub use message::{parse_message, parse_message_from};
pub use outgoing::{Outgoing, outgoing};

/// Parse Slack mrkdwn into neutral rich text. Never panics.
pub fn parse_mrkdwn(text: &str) -> RichText {
    mrkdwn::parse(text)
}

/// `text` with its emoji codes as emoji and everything else kept as written.
pub fn emoji_inlines(text: &str) -> Vec<Inline> {
    mrkdwn::emoji_only(text)
}

/// Searchable plain text, using labels from tokens.
pub fn plain_text(text: &str) -> String {
    parse_mrkdwn(text).plain_text()
}

/// Mentions in order of first appearance, without duplicates.
pub fn mentions(text: &str) -> Vec<Mention> {
    mrkdwn::mentions(&parse_mrkdwn(text))
}

/// A message's mrkdwn text parsed once, for a caller that needs several views of it
/// (its mentions, its plain text, the message built on it).
pub struct ParsedText(RichText);

impl ParsedText {
    pub fn new(text: &str) -> Self {
        ParsedText(mrkdwn::parse(text))
    }

    /// As [`mentions`] of the same text.
    pub fn mentions(&self) -> Vec<Mention> {
        mrkdwn::mentions(&self.0)
    }

    /// As [`plain_text`] of the same text.
    pub fn plain_text(&self) -> String {
        self.0.plain_text()
    }

    /// As [`parse_message`] with the same text.
    pub fn into_message(
        self,
        blocks: Option<&RawValue>,
        attachments: Option<&RawValue>,
        room: Option<&RawValue>,
    ) -> RichText {
        self.into_message_from(blocks, attachments, room, None, None)
    }

    /// As [`parse_message_from`] with the same text.
    pub fn into_message_from(
        self,
        blocks: Option<&RawValue>,
        attachments: Option<&RawValue>,
        room: Option<&RawValue>,
        bot_id: Option<&str>,
        bot_team_id: Option<&str>,
    ) -> RichText {
        message::combine(|| self.0, blocks, attachments, room, bot_id, bot_team_id)
    }
}

#[cfg(feature = "test-support")]
thread_local! {
    static TEXT_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "test-support")]
pub(crate) fn count_text_parse() {
    TEXT_PARSES.with(|n| n.set(n.get() + 1));
}

/// Test-only: how many times mrkdwn text was parsed on this thread.
#[cfg(feature = "test-support")]
pub fn text_parses() -> usize {
    TEXT_PARSES.with(std::cell::Cell::get)
}
