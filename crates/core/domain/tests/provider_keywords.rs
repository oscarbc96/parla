//! Highlight keywords the provider keeps: stored by the reducer, matched next to
//! Parla's own keyword list, and the provider mute counting where Parla reads it.

use std::sync::Arc;

use domain::notify::{NotifyContext, decide};
use domain::test_support::{cid, conv, msg, uid};
use domain::{Changed, ConversationPrefs, Effect, Input, ProviderEvent, WorkspaceState, reduce};
use settings::{DesktopNotifications, NotificationSettings, WorkspaceKey};

fn ws() -> WorkspaceKey {
    WorkspaceKey::new("fake", "w1")
}

fn kw(list: &[&str]) -> Vec<Arc<str>> {
    list.iter().map(|k| Arc::from(*k)).collect()
}

fn decide_with(
    own: &[&str],
    provider: &[Arc<str>],
    text: &str,
) -> Option<domain::notify::Notification> {
    let s = NotificationSettings {
        desktop: DesktopNotifications::Mentions,
        keywords: own.iter().map(|k| k.to_string()).collect(),
        ..Default::default()
    };
    let me = uid("u1");
    let ctx = NotifyContext {
        settings: &s,
        self_user: &me,
        now: jiff::civil::time(12, 0, 0, 0),
        now_unix: 1_700_000_000,
        weekday: jiff::civil::Weekday::Monday,
        dnd: None,
        prefs: None,
        extras: None,
        thread_followed: false,
        thread_started_by_me: false,
        focused: None,
        window_active: false,
        user_groups: None,
        provider_keywords: provider,
        readable: None,
    };
    decide(
        &ctx,
        &ws(),
        &conv("c1", "general"),
        &msg("c1", "1.1", text),
        "Ann",
    )
}

#[test]
fn provider_keyword_notifies_like_an_own_keyword() {
    assert!(decide_with(&[], &kw(&["deploy"]), "the deploy is done").is_some());
    assert!(decide_with(&["ship"], &kw(&["deploy"]), "time to ship it").is_some());
    assert!(decide_with(&["ship"], &kw(&["deploy"]), "all quiet").is_none());
    assert!(decide_with(&[], &[], "the deploy is done").is_none());
}

#[test]
fn provider_keyword_is_a_whole_word_and_case_insensitive() {
    assert!(decide_with(&[], &kw(&["Deploy"]), "DEPLOY now").is_some());
    assert!(decide_with(&[], &kw(&["deploy"]), "redeployed").is_none());
}

#[test]
fn keywords_event_is_stored_and_changed_only_on_difference() {
    let mut st = WorkspaceState::new(ws(), 100);
    let fx = reduce(
        &mut st,
        Input::Provider(ProviderEvent::NotifyKeywordsChanged(kw(&[
            "deploy", "oncall",
        ]))),
    );
    assert_eq!(st.provider_keywords, kw(&["deploy", "oncall"]));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Changed(Changed::NotifyPrefs)))
    );
    let fx = reduce(
        &mut st,
        Input::Provider(ProviderEvent::NotifyKeywordsChanged(kw(&[
            "deploy", "oncall",
        ]))),
    );
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Changed(Changed::NotifyPrefs)))
    );
}

#[test]
fn provider_mute_counts_through_is_muted() {
    let mut st = WorkspaceState::new(ws(), 100);
    st.caps.notify_prefs = true;
    let c = conv("c1", "general");
    assert!(!st.is_muted(&c));
    st.notify_prefs.insert(
        cid("c1"),
        ConversationPrefs {
            muted: true,
            ..Default::default()
        },
    );
    // The conversation's own flag stays false: only the prefs say muted.
    assert!(!c.is_muted);
    assert!(st.is_muted(&c));
}
