use domain::{ConversationId, MessageTs};
use std::sync::Arc;
use url::Url;

#[test]
fn parses_web_permalink() {
    let url = Url::parse("https://acme.slack.com/archives/C024BE7LH/p1700000000000100").unwrap();
    let p = slack::parse_permalink(&url).expect("parsed");
    assert_eq!(p.workspace_hint.as_ref(), "acme.slack.com");
    assert_eq!(p.conversation, ConversationId(Arc::from("C024BE7LH")));
    assert_eq!(p.ts, Some(MessageTs(Arc::from("1700000000.000100"))));
    assert_eq!(p.thread, None);
}

#[test]
fn parses_permalink_with_thread() {
    let url = Url::parse(
        "https://acme.slack.com/archives/C024BE7LH/p1700000000000100?thread_ts=1700000001.000200",
    )
    .unwrap();
    let p = slack::parse_permalink(&url).expect("parsed");
    assert_eq!(p.conversation, ConversationId(Arc::from("C024BE7LH")));
    assert_eq!(p.ts, Some(MessageTs(Arc::from("1700000000.000100"))));
    assert_eq!(p.thread, Some(MessageTs(Arc::from("1700000001.000200"))));
}

#[test]
fn rejects_other_hosts_and_shapes() {
    for bad in [
        "http://acme.slack.com/archives/C024BE7LH/p1700000000000100",
        "https://acme.slack.com/archives/C024BE7LH/1700000000.000100",
        "https://acme.slack.com/messages/C024BE7LH/p1700000000000100",
        "https://acme.slack.com/archives/C024BE7LH/p17000000000001",
        "https://acme.slack.com/archives//p1700000000000100",
    ] {
        let url = Url::parse(bad).unwrap();
        assert!(slack::parse_permalink(&url).is_none(), "{bad}");
    }
}

/// The documented deep link to a channel or conversation:
/// `slack://channel?team={TEAM_ID}&id={CHANNEL_ID}`. The workspace hint is
/// the team id, the workspace key's id.
#[test]
fn parses_app_scheme_channel_link() {
    let url = Url::parse("slack://channel?team=T0000001&id=C024BE7LH").unwrap();
    let p = slack::parse_permalink(&url).expect("parsed");
    assert_eq!(p.workspace_hint.as_ref(), "T0000001");
    assert_eq!(p.conversation, ConversationId(Arc::from("C024BE7LH")));
    assert_eq!(p.ts, None);
    assert_eq!(p.thread, None);
}

/// Only the channel form names a conversation; the other documented forms
/// (open, app, user, file, share-file) and a link without its team or id do
/// not resolve.
#[test]
fn app_scheme_needs_channel_team_and_id() {
    for bad in [
        "slack://open",
        "slack://open?team=T0000001",
        "slack://user?team=T0000001&id=U0000001",
        "slack://file?team=T0000001&id=F0000001",
        "slack://app?team=T0000001&id=A0000001",
        "slack://channel?id=C024BE7LH",
        "slack://channel?team=T0000001",
        "slack://channel?team=&id=C024BE7LH",
        "slack://T0000001/magic-login/abc",
    ] {
        let url = Url::parse(bad).unwrap();
        assert!(slack::parse_permalink(&url).is_none(), "{bad}");
    }
}

#[test]
fn factory_claims_only_the_documented_scheme() {
    assert_eq!(slack::LINK_SCHEMES, &["slack"]);
}
