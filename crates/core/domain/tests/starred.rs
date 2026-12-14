//! Starred conversations: Parla's own, per workspace, persisted; a provider that keeps
//! stars is also read back (`Load::Starred`) and pushes changes (`StarredChanged`).

use std::collections::HashSet;

use domain::test_support::cid;
use domain::test_support::conv;
use domain::{
    Bootstrap, Capabilities, Changed, Effect, Input, Load, Loaded, PersistOp, ProviderCall,
    ProviderError, ProviderEvent, WorkspaceState, reduce,
};
use settings::WorkspaceKey;
use std::sync::Arc;

fn state() -> WorkspaceState {
    WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100)
}

fn changed(fx: &[Effect]) -> bool {
    fx.iter()
        .any(|e| matches!(e, Effect::Changed(Changed::Conversations)))
}

#[test]
fn star_toggle_applies_persists_and_sends_no_call() {
    let mut st = state();
    let on = Input::SetStarred {
        conversation: cid("c1"),
        starred: true,
    };
    let fx = reduce(&mut st, on.clone());
    assert!(st.starred.contains(&cid("c1")));
    assert!(changed(&fx));
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::LocalStarredPut { starred: true, .. })
    )));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Call(_))));
    // The same write again changes nothing.
    let fx = reduce(&mut st, on);
    assert!(fx.is_empty());
    // Unstar removes it and persists.
    let fx = reduce(
        &mut st,
        Input::SetStarred {
            conversation: cid("c1"),
            starred: false,
        },
    );
    assert!(st.starred.is_empty());
    assert!(fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::LocalStarredPut { starred: false, .. })
    )));
}

#[test]
fn loaded_stars_fill_state() {
    let mut st = state();
    let all = HashSet::from([cid("c1"), cid("c2")]);
    let fx = reduce(&mut st, Input::StarredLoaded(all.clone()));
    assert_eq!(st.starred, all);
    assert!(changed(&fx));
    // Loading the same set again is silent.
    assert!(reduce(&mut st, Input::StarredLoaded(all)).is_empty());
}

#[test]
fn stars_changed_before_the_load_survive_it() {
    let mut st = state();
    // The user stars c1 and unstars c2 before the stored set arrives.
    reduce(
        &mut st,
        Input::SetStarred {
            conversation: cid("c1"),
            starred: true,
        },
    );
    reduce(
        &mut st,
        Input::SetStarred {
            conversation: cid("c2"),
            starred: false,
        },
    );
    reduce(
        &mut st,
        Input::StarredLoaded(HashSet::from([cid("c2"), cid("c3")])),
    );
    assert_eq!(st.starred, HashSet::from([cid("c1"), cid("c3")]));
}

fn with_stars(on: bool) -> WorkspaceState {
    let mut st = state();
    st.caps = Capabilities {
        conversation_stars: on,
        ..Capabilities::default()
    };
    st
}

fn load_starred(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::Load(Load::Starred)))
}

fn puts(fx: &[Effect]) -> Vec<(String, bool)> {
    let mut v: Vec<(String, bool)> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Persist(PersistOp::LocalStarredPut {
                conversation,
                starred,
            }) => Some((format!("{conversation:?}"), *starred)),
            _ => None,
        })
        .collect();
    v.sort();
    v
}

fn put(c: &str, starred: bool) -> (String, bool) {
    (format!("{:?}", cid(c)), starred)
}

fn no_call(fx: &[Effect]) -> bool {
    !fx.iter().any(|e| matches!(e, Effect::Call(_)))
}

fn remote(st: &mut WorkspaceState, ids: &[&str]) -> Vec<Effect> {
    reduce(
        st,
        Input::Loaded(Ok(Loaded::Starred(ids.iter().map(|i| cid(i)).collect()))),
    )
}

#[test]
fn remote_load_replaces_stars_and_persists_the_diff() {
    let mut st = with_stars(true);
    reduce(
        &mut st,
        Input::StarredLoaded(HashSet::from([cid("old"), cid("keep")])),
    );
    let fx = remote(&mut st, &["keep", "new"]);
    assert_eq!(st.starred, HashSet::from([cid("keep"), cid("new")]));
    assert!(changed(&fx));
    assert_eq!(puts(&fx), vec![put("new", true), put("old", false)]);
    assert!(no_call(&fx));
    assert!(st.starred_remote_loaded);
    // The same snapshot again is silent.
    assert!(remote(&mut st, &["keep", "new"]).is_empty());
}

#[test]
fn touched_ids_win_over_the_remote_load() {
    let mut st = with_stars(true);
    for (c, starred) in [("a", true), ("b", false)] {
        reduce(
            &mut st,
            Input::SetStarred {
                conversation: cid(c),
                starred,
            },
        );
    }
    // The snapshot predates both writes.
    let fx = remote(&mut st, &["b", "c"]);
    assert_eq!(st.starred, HashSet::from([cid("a"), cid("c")]));
    assert_eq!(puts(&fx), vec![put("c", true)]);
    assert!(no_call(&fx));
}

#[test]
fn store_load_after_remote_load_keeps_memory_and_persists_corrections() {
    let mut st = with_stars(true);
    remote(&mut st, &["r1"]);
    let fx = reduce(
        &mut st,
        Input::StarredLoaded(HashSet::from([cid("stale"), cid("r1")])),
    );
    assert_eq!(st.starred, HashSet::from([cid("r1")]));
    assert!(!changed(&fx));
    assert_eq!(puts(&fx), vec![put("stale", false)]);
    // A memory id missing from the store is written.
    let fx = reduce(&mut st, Input::StarredLoaded(HashSet::new()));
    assert_eq!(puts(&fx), vec![put("r1", true)]);
}

#[test]
fn provider_star_events_add_remove_and_never_call() {
    let mut st = with_stars(true);
    let ev = |c: &str, starred| {
        Input::Provider(ProviderEvent::StarredChanged {
            conversation: cid(c),
            starred,
        })
    };
    let fx = reduce(&mut st, ev("c1", true));
    assert!(st.starred.contains(&cid("c1")));
    assert!(changed(&fx));
    assert_eq!(puts(&fx), vec![put("c1", true)]);
    assert!(no_call(&fx));
    // Same event again: no-op.
    assert!(reduce(&mut st, ev("c1", true)).is_empty());
    let fx = reduce(&mut st, ev("c1", false));
    assert!(st.starred.is_empty());
    assert_eq!(puts(&fx), vec![put("c1", false)]);
    assert!(no_call(&fx));
}

#[test]
fn echo_of_a_local_change_is_a_no_op() {
    let mut st = with_stars(true);
    let fx = reduce(
        &mut st,
        Input::SetStarred {
            conversation: cid("c1"),
            starred: true,
        },
    );
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Call(ProviderCall::SetConversationStarred { .. })))
    );
    let fx = reduce(
        &mut st,
        Input::Provider(ProviderEvent::StarredChanged {
            conversation: cid("c1"),
            starred: true,
        }),
    );
    assert!(fx.is_empty());
}

fn bootstrap(st: &mut WorkspaceState) -> Vec<Effect> {
    reduce(
        st,
        Input::Bootstrapped(Bootstrap {
            self_user: domain::test_support::uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![conv("c1", "general")],
            members: vec![],
        }),
    )
}

#[test]
fn starred_is_loaded_at_bootstrap_and_reconnect_only_with_the_capability() {
    let reconnect = |st: &mut WorkspaceState| {
        reduce(
            st,
            Input::Provider(ProviderEvent::Connected { reconnect: true }),
        )
    };
    let mut on = with_stars(true);
    assert!(load_starred(&bootstrap(&mut on)));
    assert!(load_starred(&reconnect(&mut on)));
    let first = reduce(
        &mut on,
        Input::Provider(ProviderEvent::Connected { reconnect: false }),
    );
    assert!(!load_starred(&first));

    let mut off = with_stars(false);
    assert!(!load_starred(&bootstrap(&mut off)));
    assert!(!load_starred(&reconnect(&mut off)));
}

#[test]
fn failed_remote_load_changes_nothing() {
    let mut st = with_stars(true);
    reduce(&mut st, Input::StarredLoaded(HashSet::from([cid("c1")])));
    let fx = reduce(
        &mut st,
        Input::Loaded(Err((Load::Starred, ProviderError::Other("x".into())))),
    );
    assert!(fx.is_empty());
    assert_eq!(st.starred, HashSet::from([cid("c1")]));
    assert!(!st.starred_remote_loaded);
}
