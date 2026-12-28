//! The demo page (`parla-mode` `demo`): the invented workspace of
//! `domain::test_support::demo`, served by an in-memory provider. No server, no
//! sign-in, and nothing leaves the browser. Behind the `demo` feature, so the
//! app a server embeds carries none of it.
//!
//! The invented messages are written in the markup the desktop demo reads, so
//! the page reads and writes it with the same parser and encoder.

use std::rc::Rc;
use std::sync::Arc;

use domain::test_support::demo::demo_workspace;
use domain::{ChatProvider, ComposedText, ContentEncoder, ContentParser, Message, RichText};
use settings::WorkspaceKey;

use crate::{Started, Starter};

/// The workspace id of the demo (the invented provider's id too).
pub const WORKSPACE: &str = "demo";

/// The conversation the demo opens on.
pub const CONVERSATION: &str = domain::test_support::demo::CONVERSATION;

/// The key [`starter`] is asked for.
pub fn workspace_key() -> WorkspaceKey {
    WorkspaceKey::new(WORKSPACE, WORKSPACE)
}

struct Parser;

impl ContentParser for Parser {
    fn parse(&self, m: &Message) -> RichText {
        self.parse_text(&m.text)
    }

    fn parse_text(&self, text: &str) -> RichText {
        slack_markup::parse_mrkdwn(text)
    }
}

struct Encoder;

impl ContentEncoder for Encoder {
    fn encode(&self, t: &ComposedText) -> String {
        // The markup has no underline.
        slack_markup::SlackEncoder.encode(&t.without_underline_marks())
    }

    fn decode(&self, markup: &str) -> ComposedText {
        slack_markup::SlackEncoder.decode(markup)
    }
}

/// Starts the demo workspace with messages timed against `now` (seconds).
pub fn starter(now: u64) -> Starter {
    Rc::new(move |_: WorkspaceKey, _: &mut gpui::App| {
        let provider = Arc::new(demo_workspace(now).with_text_search(slack_markup::plain_text))
            as Arc<dyn ChatProvider>;
        gpui::Task::ready(Ok(Started {
            encoder: Arc::new(Encoder),
            parser: Arc::new(Parser),
            ..Started::plain(provider)
        }))
    })
}
