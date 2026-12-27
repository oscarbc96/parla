//! A cached channel the bootstrap does not list is only a candidate: the shell
//! confirms it with the provider, and only a confirmed one is dropped.

use std::sync::Arc;

use domain::test_support::{cid, conv, msg, uid};
use domain::{
    Bootstrap, Capabilities, ClientMsgId, ConversationKind, Effect, HistoryPage, Input, OutboxItem,
    OutboxState, PersistOp, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn boot(ids: &[&str]) -> Input {
    Input::Bootstrapped(Bootstrap {
        self_user: uid("me"),
        workspace_name: Arc::from("W"),
        conversations: ids.iter().map(|i| conv(i, i)).collect(),
        members: vec![],
    })
}

fn state(lookup: bool) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.caps = Capabilities {
        conversation_lookup: lookup,
        ..Default::default()
    };
    reduce(&mut s, boot(&["a", "b"]));
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("b"),
            page: HistoryPage {
                messages: vec![msg("b", "1.000000", "hi")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    s
}

fn asked(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::ConfirmGone(v) => Some(v.iter().map(|c| c.0.to_string()).collect::<Vec<_>>()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn deleted(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(PersistOp::DeleteConversation(c)) => Some(c.0.to_string()),
            _ => None,
        })
        .collect()
}

fn unsent(c: &str) -> Input {
    Input::OutboxLoaded(vec![OutboxItem {
        id: ClientMsgId(Arc::from("o1")),
        conversation: cid(c),
        thread: None,
        broadcast: false,
        text: Arc::from("unsent"),
        created_ms: 1,
        attempts: 0,
        state: OutboxState::Queued,
    }])
}

#[test]
fn an_unlisted_channel_is_only_a_candidate_until_confirmed() {
    let mut s = state(true);
    let fx = reduce(&mut s, boot(&["a"]));
    assert_eq!(asked(&fx), vec!["b"]);
    assert!(deleted(&fx).is_empty());
    assert!(s.conversations.contains_key(&cid("b")));
}

#[test]
fn a_confirmed_channel_is_removed_and_the_open_view_cleared() {
    let mut s = state(true);
    reduce(&mut s, Input::Open(cid("b")));
    reduce(&mut s, boot(&["a"]));
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert_eq!(deleted(&fx), vec!["b"]);
    assert!(!s.conversations.contains_key(&cid("b")));
    assert!(!s.windows.contains_key(&cid("b")));
    assert!(s.opened.is_none());
    assert!(s.conversations.contains_key(&cid("a")));
}

#[test]
fn a_confirmed_channel_loses_its_new_messages_marker() {
    let mut s = state(true);
    reduce(&mut s, Input::Open(cid("b")));
    assert!(s.opened_marker(&cid("b")).is_some());
    reduce(&mut s, boot(&["a"]));
    reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert_eq!(s.opened_marker(&cid("b")), None);
}

#[test]
fn nothing_is_asked_without_a_lookup_or_for_an_empty_listing() {
    let mut s = state(false);
    assert!(asked(&reduce(&mut s, boot(&["a"]))).is_empty());
    let mut s = state(true);
    assert!(asked(&reduce(&mut s, boot(&[]))).is_empty());
}

#[test]
fn direct_chats_archived_and_non_member_rows_are_not_candidates() {
    let mut s = state(true);
    let mut d = conv("d", "d");
    d.kind = ConversationKind::Direct;
    let mut p = conv("p", "p");
    p.is_member = false;
    let mut z = conv("z", "z");
    z.is_archived = true;
    reduce(
        &mut s,
        Input::CacheLoaded {
            conversations: vec![d, p, z],
            members: vec![],
            conversation: None,
            messages: vec![],
        },
    );
    assert_eq!(
        asked(&reduce(&mut s, boot(&["a", "b"]))),
        Vec::<String>::new()
    );
}

#[test]
fn an_unsent_message_loaded_after_the_bootstrap_keeps_the_channel() {
    let mut s = state(true);
    // The real cold-start order: bootstrap, then the outbox from the store.
    reduce(&mut s, boot(&["a"]));
    reduce(&mut s, unsent("b"));
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert!(deleted(&fx).is_empty());
    assert!(s.conversations.contains_key(&cid("b")));
}

#[test]
fn a_confirmed_id_that_is_not_held_or_was_left_meanwhile_is_ignored() {
    let mut s = state(true);
    reduce(&mut s, boot(&["a"]));
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("zz")]));
    assert!(deleted(&fx).is_empty());
    s.conversations.get_mut(&cid("b")).unwrap().is_member = false;
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert!(deleted(&fx).is_empty());
}

fn many(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("x{i:02}")).collect()
}

fn loaded_many(n: usize) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.caps = Capabilities {
        conversation_lookup: true,
        ..Default::default()
    };
    let ids = many(n);
    let refs: Vec<&str> = ids.iter().map(|i| i.as_str()).collect();
    let mut all = vec!["keep"];
    all.extend(refs);
    reduce(&mut s, boot(&all));
    s
}

#[test]
fn a_rejoin_while_the_provider_confirms_keeps_the_channel() {
    let mut s = state(true);
    reduce(&mut s, boot(&["a"]));
    reduce(
        &mut s,
        Input::Provider(domain::ProviderEvent::ConversationMetaChanged(
            domain::ConversationMeta {
                is_member: Some(true),
                ..domain::ConversationMeta::new(cid("b"))
            },
        )),
    );
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert!(deleted(&fx).is_empty());
    assert!(s.conversations.contains_key(&cid("b")));
}

#[test]
fn a_join_result_while_the_provider_confirms_keeps_the_channel() {
    let mut s = state(true);
    reduce(&mut s, boot(&["a"]));
    reduce(
        &mut s,
        Input::CallFinished {
            call: domain::ProviderCall::Admin(domain::AdminCall::Join(cid("b"))),
            result: Ok(domain::CallOutput::Conversation(conv("b", "b"))),
        },
    );
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert!(deleted(&fx).is_empty());
    assert!(s.conversations.contains_key(&cid("b")));
}

#[test]
fn a_live_message_while_the_provider_confirms_keeps_the_channel() {
    let mut s = state(true);
    reduce(&mut s, boot(&["a"]));
    reduce(
        &mut s,
        Input::Provider(domain::ProviderEvent::MessagePosted(msg(
            "b",
            "9.000000",
            "still here",
        ))),
    );
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert!(deleted(&fx).is_empty());
    assert!(s.conversations.contains_key(&cid("b")));
}

#[test]
fn a_channel_reopened_at_launch_while_the_provider_confirms_is_still_removed() {
    let mut s = state(true);
    reduce(&mut s, boot(&["a"]));
    reduce(&mut s, Input::Reopen(cid("b")));
    assert_eq!(s.opened, Some(cid("b")));
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert_eq!(deleted(&fx), vec!["b"]);
    assert!(!s.conversations.contains_key(&cid("b")));
    assert!(s.opened.is_none());
}

#[test]
fn a_channel_the_user_opens_while_the_provider_confirms_is_kept() {
    let mut s = state(true);
    reduce(&mut s, boot(&["a"]));
    reduce(&mut s, Input::Reopen(cid("b")));
    reduce(&mut s, Input::Open(cid("b")));
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert!(deleted(&fx).is_empty());
    assert!(s.conversations.contains_key(&cid("b")));
}

#[test]
fn a_restored_popout_does_not_keep_a_channel_under_check() {
    let mut s = state(true);
    reduce(&mut s, boot(&["a"]));
    reduce(&mut s, Input::ReopenUnfocused(cid("b")));
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert_eq!(deleted(&fx), vec!["b"]);
    assert!(!s.conversations.contains_key(&cid("b")));
}

#[test]
fn only_a_nominated_channel_is_removed_and_each_answer_is_used_once() {
    let mut s = state(true);
    // Never nominated: nothing asked yet.
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert!(deleted(&fx).is_empty());
    reduce(&mut s, boot(&["a"]));
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert_eq!(deleted(&fx), vec!["b"]);
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert!(deleted(&fx).is_empty());
}

#[test]
fn channels_already_asked_about_go_last_so_the_rest_are_not_starved() {
    let mut s = loaded_many(40);
    // Reconnect lists only "keep": 40 candidates, 32 asked.
    let first = asked(&reduce(&mut s, boot(&["keep"])));
    assert_eq!(first.len(), 32);
    // Nothing was confirmed: the next bootstrap asks the other 8 first.
    let second = asked(&reduce(&mut s, boot(&["keep"])));
    assert_eq!(second.len(), 32);
    let seen: std::collections::HashSet<_> = first.iter().chain(second.iter()).collect();
    assert_eq!(seen.len(), 40);
}

#[test]
fn a_reply_while_the_provider_confirms_keeps_the_channel() {
    let mut s = state(true);
    reduce(&mut s, boot(&["a"]));
    let root = domain::MessageId {
        conversation: cid("b"),
        ts: domain::test_support::ts("1.000000"),
    };
    reduce(
        &mut s,
        Input::Reply {
            root,
            text: Arc::from("hi"),
            broadcast: false,
            id: ClientMsgId(Arc::from("r1")),
            now: domain::test_support::ts("2.000000"),
            now_ms: 2,
        },
    );
    let fx = reduce(&mut s, Input::ConversationsGone(vec![cid("b")]));
    assert!(deleted(&fx).is_empty());
}

#[test]
fn channels_a_full_listing_lacks_are_dropped_without_a_lookup() {
    // A provider with no lookup is never asked: the host says which cached
    // channels its complete listing did not hold.
    let mut s = state(false);
    reduce(&mut s, boot(&["a"]));
    let fx = reduce(&mut s, Input::ConversationsUnlisted(vec![cid("b")]));
    assert_eq!(deleted(&fx), vec!["b"]);
    assert!(!s.conversations.contains_key(&cid("b")));
    assert!(s.conversations.contains_key(&cid("a")));
}

#[test]
fn an_unlisted_channel_with_an_unsent_message_is_kept() {
    let mut s = state(false);
    reduce(&mut s, boot(&["a"]));
    reduce(&mut s, unsent("b"));
    let fx = reduce(&mut s, Input::ConversationsUnlisted(vec![cid("b")]));
    assert!(deleted(&fx).is_empty());
    assert!(s.conversations.contains_key(&cid("b")));
}

#[test]
fn an_unlisted_id_the_state_never_held_or_a_direct_chat_is_ignored() {
    let mut s = state(false);
    reduce(&mut s, boot(&["a"]));
    s.conversations.get_mut(&cid("b")).unwrap().kind = ConversationKind::Direct;
    let fx = reduce(
        &mut s,
        Input::ConversationsUnlisted(vec![cid("zz"), cid("b")]),
    );
    assert!(deleted(&fx).is_empty());
    assert!(s.conversations.contains_key(&cid("b")));
}
