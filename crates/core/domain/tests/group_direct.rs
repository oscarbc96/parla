//! Group direct messages: opening one with several people, and closing
//! (hiding) a direct or group conversation.

use domain::test_support::{conv, member, uid};
use domain::{
    CallOutput, Capabilities, Changed, ConversationKind, ConversationMeta, Effect, Input,
    ProviderCall, ProviderError, ProviderEvent, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut st = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100);
    st.self_user = Some(uid("u1"));
    st.members.insert(uid("u1"), member("u1", "Me"));
    st.caps = Capabilities {
        open_direct: true,
        group_direct: true,
        close_direct: true,
        ..Default::default()
    };
    st
}

fn group(id: &str, members: &[&str]) -> domain::Conversation {
    let mut g = conv(id, "");
    g.kind = ConversationKind::Group;
    g.member_ids = members.iter().map(|m| uid(m)).collect();
    g
}

fn calls(fx: &[Effect]) -> Vec<&ProviderCall> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Call(c) => Some(c),
            _ => None,
        })
        .collect()
}

fn changed(fx: &[Effect]) -> bool {
    fx.iter()
        .any(|e| matches!(e, Effect::Changed(Changed::Conversations)))
}

#[test]
fn several_people_ask_the_provider_with_a_sorted_deduped_list_without_self() {
    let mut st = state();
    let fx = reduce(
        &mut st,
        Input::OpenGroup(vec![uid("u4"), uid("u2"), uid("u1"), uid("u4"), uid("u3")]),
    );
    match calls(&fx).as_slice() {
        [ProviderCall::OpenGroup(users)] => {
            assert_eq!(users, &vec![uid("u2"), uid("u3"), uid("u4")]);
        }
        other => panic!("unexpected calls {other:?}"),
    }
}

#[test]
fn one_person_is_a_plain_direct_message() {
    let mut st = state();
    let fx = reduce(&mut st, Input::OpenGroup(vec![uid("u2"), uid("u1")]));
    assert!(matches!(
        calls(&fx).as_slice(),
        [ProviderCall::OpenDirect(u)] if *u == uid("u2")
    ));
    // Nobody but self asks for nothing.
    let fx = reduce(&mut st, Input::OpenGroup(vec![uid("u1")]));
    assert!(calls(&fx).is_empty());
}

#[test]
fn without_the_capability_nothing_is_asked() {
    let mut st = state();
    st.caps.group_direct = false;
    let fx = reduce(&mut st, Input::OpenGroup(vec![uid("u2"), uid("u3")]));
    assert!(calls(&fx).is_empty());
}

#[test]
fn a_held_group_with_the_same_people_is_reopened_without_a_call() {
    let mut st = state();
    let g = group("g1", &["u1", "u2", "u3"]);
    st.conversations.insert(g.id.clone(), g);
    let fx = reduce(&mut st, Input::OpenGroup(vec![uid("u3"), uid("u2")]));
    assert!(calls(&fx).is_empty());
    // A closed one is shown again here and reopened at the provider.
    let id = domain::test_support::cid("g1");
    st.conversations.get_mut(&id).unwrap().is_open = false;
    let fx = reduce(&mut st, Input::OpenGroup(vec![uid("u3"), uid("u2")]));
    assert!(matches!(
        calls(&fx).as_slice(),
        [ProviderCall::OpenGroup(u)] if *u == vec![uid("u2"), uid("u3")]
    ));
    assert!(fx.iter().any(|e| matches!(e, Effect::Persist(_))));
    assert!(st.conversations.values().next().unwrap().is_open);
    assert!(changed(&fx));
    assert_eq!(
        st.group_direct_with(&[uid("u2"), uid("u3")])
            .map(|c| c.id.clone()),
        Some(domain::test_support::cid("g1"))
    );
    // A different set is not that group.
    let fx = reduce(
        &mut st,
        Input::OpenGroup(vec![uid("u2"), uid("u3"), uid("u4")]),
    );
    assert!(matches!(
        calls(&fx).as_slice(),
        [ProviderCall::OpenGroup(_)]
    ));
}

#[test]
fn an_opened_group_joins_the_list_open_and_member() {
    let mut st = state();
    let mut g = group("g9", &["u1", "u2", "u3"]);
    g.is_open = false;
    g.is_member = false;
    let fx = reduce(
        &mut st,
        Input::CallFinished {
            call: ProviderCall::OpenGroup(vec![uid("u2"), uid("u3")]),
            result: Ok(CallOutput::Conversation(g)),
        },
    );
    let c = st
        .conversations
        .get(&domain::test_support::cid("g9"))
        .unwrap();
    assert!(c.is_open && c.is_member);
    assert!(changed(&fx));
    assert!(fx.iter().any(|e| matches!(e, Effect::Persist(_))));
}

#[test]
fn closing_hides_at_once_and_asks_the_provider() {
    let mut st = state();
    let g = group("g1", &["u1", "u2", "u3"]);
    let id = g.id.clone();
    st.conversations.insert(id.clone(), g);
    let fx = reduce(&mut st, Input::CloseConversation(id.clone()));
    assert!(!st.conversations[&id].is_open);
    assert!(changed(&fx));
    assert!(matches!(
        calls(&fx).as_slice(),
        [ProviderCall::CloseConversation(c)] if *c == id
    ));
    // A failure shows it again.
    let fx = reduce(
        &mut st,
        Input::CallFinished {
            call: ProviderCall::CloseConversation(id.clone()),
            result: Err(ProviderError::Unsupported),
        },
    );
    assert!(st.conversations[&id].is_open);
    assert!(changed(&fx));
    // A success leaves it closed.
    reduce(&mut st, Input::CloseConversation(id.clone()));
    reduce(
        &mut st,
        Input::CallFinished {
            call: ProviderCall::CloseConversation(id.clone()),
            result: Ok(CallOutput::None),
        },
    );
    assert!(!st.conversations[&id].is_open);
}

#[test]
fn only_direct_and_group_conversations_close() {
    let mut st = state();
    let ch = conv("c1", "general");
    let id = ch.id.clone();
    st.conversations.insert(id.clone(), ch);
    let fx = reduce(&mut st, Input::CloseConversation(id.clone()));
    assert!(calls(&fx).is_empty());
    assert!(st.conversations[&id].is_open);
    // Without the capability a direct message stays too.
    st.caps.close_direct = false;
    let mut dm = conv("d1", "");
    dm.kind = ConversationKind::Direct;
    let did = dm.id.clone();
    st.conversations.insert(did.clone(), dm);
    let fx = reduce(&mut st, Input::CloseConversation(did.clone()));
    assert!(calls(&fx).is_empty());
    assert!(st.conversations[&did].is_open);
}

#[test]
fn meta_is_open_merges_and_an_unknown_open_conversation_is_asked_for() {
    let mut st = state();
    st.caps.conversation_lookup = true;
    let mut g = group("g1", &["u1", "u2", "u3"]);
    g.is_open = false;
    let id = g.id.clone();
    st.conversations.insert(id.clone(), g);
    let fx = reduce(
        &mut st,
        Input::Provider(ProviderEvent::ConversationMetaChanged(ConversationMeta {
            is_open: Some(true),
            ..ConversationMeta::new(id.clone())
        })),
    );
    assert!(st.conversations[&id].is_open);
    assert!(changed(&fx));
    // A close of a conversation not held needs nothing; an open one is looked up.
    let other = domain::test_support::cid("g2");
    let fx = reduce(
        &mut st,
        Input::Provider(ProviderEvent::ConversationMetaChanged(ConversationMeta {
            is_open: Some(false),
            ..ConversationMeta::new(other.clone())
        })),
    );
    assert!(!fx.iter().any(|e| matches!(e, Effect::Load(_))));
    let fx = reduce(
        &mut st,
        Input::Provider(ProviderEvent::ConversationMetaChanged(ConversationMeta {
            is_open: Some(true),
            ..ConversationMeta::new(other)
        })),
    );
    assert!(fx.iter().any(|e| matches!(e, Effect::Load(_))));
}

#[test]
fn a_closed_direct_message_is_shown_again_and_reopened_at_the_provider() {
    let mut st = state();
    let mut dm = conv("d1", "");
    dm.kind = ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    dm.is_open = false;
    let id = dm.id.clone();
    st.conversations.insert(id.clone(), dm);
    let fx = reduce(&mut st, Input::OpenDirect(uid("u2")));
    assert!(st.conversations[&id].is_open);
    assert!(changed(&fx));
    assert!(matches!(
        calls(&fx).as_slice(),
        [ProviderCall::OpenDirect(u)] if *u == uid("u2")
    ));
    // Open already: no call.
    let fx = reduce(&mut st, Input::OpenDirect(uid("u2")));
    assert!(calls(&fx).is_empty());
}

#[test]
fn an_open_answer_keeps_the_held_conversations_state() {
    let mut st = state();
    let mut held = group("g1", &[]);
    held.is_open = false;
    held.is_muted = true;
    held.unread = true;
    held.mentions = 2;
    held.latest = Some(domain::MessageTs("5.0".into()));
    st.conversations.insert(held.id.clone(), held);
    let answer = group("g1", &["u1", "u2", "u3"]);
    let fx = reduce(
        &mut st,
        Input::CallFinished {
            call: ProviderCall::OpenGroup(vec![uid("u2"), uid("u3")]),
            result: Ok(CallOutput::Conversation(answer)),
        },
    );
    let c = &st.conversations[&domain::test_support::cid("g1")];
    assert!(c.is_open && c.is_member);
    assert!(c.is_muted && c.unread && c.mentions == 2);
    assert!(c.latest.is_some());
    assert_eq!(c.member_ids.len(), 3);
    assert!(fx.iter().any(|e| matches!(e, Effect::Persist(_))));
}

#[test]
fn closing_and_a_failed_close_persist() {
    let mut st = state();
    let g = group("g1", &["u1", "u2", "u3"]);
    let id = g.id.clone();
    st.conversations.insert(id.clone(), g);
    let fx = reduce(&mut st, Input::CloseConversation(id.clone()));
    assert!(fx.iter().any(|e| matches!(e, Effect::Persist(_))));
    let fx = reduce(
        &mut st,
        Input::CallFinished {
            call: ProviderCall::CloseConversation(id),
            result: Err(ProviderError::Unsupported),
        },
    );
    assert!(fx.iter().any(|e| matches!(e, Effect::Persist(_))));
}

#[test]
fn a_bootstrap_does_not_reopen_a_closed_group_without_newer_activity() {
    let mut st = state();
    let mut held = group("g1", &["u1", "u2", "u3"]);
    held.is_open = false;
    held.latest = Some(domain::MessageTs("5.0".into()));
    st.conversations.insert(held.id.clone(), held);
    let boot = |latest: &str| domain::Bootstrap {
        self_user: uid("u1"),
        workspace_name: "W".into(),
        conversations: vec![{
            let mut g = group("g1", &["u1", "u2", "u3"]);
            g.is_open = true;
            g.latest = Some(domain::MessageTs(latest.into()));
            g
        }],
        members: vec![],
    };
    reduce(&mut st, Input::Bootstrapped(boot("5.0")));
    assert!(!st.conversations[&domain::test_support::cid("g1")].is_open);
    reduce(&mut st, Input::Bootstrapped(boot("9.0")));
    assert!(st.conversations[&domain::test_support::cid("g1")].is_open);
}
