//! A Slack message's notification body end to end: mrkdwn through
//! `SlackParser` into `domain::notify::readable_text`.

use std::sync::Arc;

use domain::notify::{NotifyNames, readable_text};
use domain::{ContentParser, ConversationId, UserId};
use slack::{SlackParser, map_message};

struct Names;

impl NotifyNames for Names {
    fn user(&self, id: &UserId) -> Option<Arc<str>> {
        (&*id.0 == "U0000002").then(|| Arc::from("Bea Diaz"))
    }
    fn conversation(&self, id: &ConversationId) -> Option<Arc<str>> {
        (&*id.0 == "C0000009").then(|| Arc::from("general"))
    }
    fn group(&self, id: &str) -> Option<Arc<str>> {
        (id == "S0000001").then(|| Arc::from("devs"))
    }
}

#[test]
fn slack_markup_reads_as_plain_notification_text() {
    let m = map_message(
        "C0000001",
        serde_json::from_str(
            r#"{"type":"message","ts":"1700000000.000100","user":"U0000001",
                "text":"hi <@U0000002> and <@U0000404>, *bold* _it_ ~gone~ `code` in <#C0000009> for <!subteam^S0000001> <!here>: see <https://example.test/a|the docs> or <https://example.test/b> :tada:\n&gt; quoted   text\n• item"}"#,
        )
        .unwrap(),
    );
    let rich = SlackParser.parse(&m);
    assert_eq!(
        readable_text(&rich, &Names, "Unknown"),
        "hi @Bea Diaz and @Unknown, bold it gone code in #general for @devs @here: see the docs or https://example.test/b \u{1f389}\nquoted text\nitem"
    );
}
