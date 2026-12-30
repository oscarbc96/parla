//! A pane restored at launch holds a conversation nothing has opened yet:
//! `Input::ShowInPanes` asks for its history, and reads nothing.

use std::sync::Arc;

use domain::test_support::{cid, conv, ts, uid};
use domain::{Bootstrap, Effect, Input, WorkspaceState, reduce};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    let mut c = conv("C0", "c0");
    c.unread = true;
    c.last_read = Some(ts("1.000000"));
    c.latest = Some(ts("3.000000"));
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![c],
            members: vec![],
        }),
    );
    s
}

fn beside(s: &mut WorkspaceState) -> Vec<Effect> {
    reduce(
        s,
        Input::ShowInPanes {
            entered: None,
            beside: vec![cid("C0")],
        },
    )
}

fn fetches(fx: &[Effect]) -> bool {
    fx.iter().any(
        |e| matches!(e, Effect::FetchHistory { conversation, before: None } if *conversation == cid("C0")),
    )
}

#[test]
fn a_conversation_never_opened_is_fetched_once_and_not_read() {
    let mut s = state();
    let fx = beside(&mut s);
    assert!(fetches(&fx), "{fx:?}");
    assert!(!fx.iter().any(|e| matches!(e, Effect::MarkRead { .. })));
    assert!(s.conversations[&cid("C0")].unread);
    assert_eq!(s.opened, None);

    assert!(!fetches(&beside(&mut s)), "asked for already");
}
