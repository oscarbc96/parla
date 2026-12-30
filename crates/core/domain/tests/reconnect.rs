//! What a reconnect refetches: the conversations on screen, once each; any
//! other held one when it is shown again.

use std::sync::Arc;

use domain::test_support::{cid, conv, mid, msg, uid};
use domain::{
    Bootstrap, Effect, HistoryPage, Input, Message, ProviderEvent, WorkspaceState, reduce,
};
use settings::WorkspaceKey;

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![conv("A", "a"), conv("B", "b"), conv("C", "c")],
            members: vec![],
        }),
    );
    connected(&mut s, false);
    s
}

fn page(c: &str, ts: &[&str]) -> Vec<Message> {
    ts.iter().map(|t| msg(c, t, "m")).collect()
}

fn answer(s: &mut WorkspaceState, c: &str, messages: Vec<Message>) {
    reduce(
        s,
        Input::HistoryLoaded {
            conversation: cid(c),
            page: HistoryPage {
                messages,
                has_more: false,
                thread_read: None,
            },
        },
    );
}

fn load(s: &mut WorkspaceState, c: &str) {
    answer(s, c, page(c, &["1.000000", "2.000000"]));
}

/// The conversations whose newest page `fx` asks for, sorted.
fn fetched(fx: &[Effect]) -> Vec<String> {
    let mut all: Vec<String> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::FetchHistory {
                conversation,
                before: None,
            } => Some(conversation.0.to_string()),
            _ => None,
        })
        .collect();
    all.sort();
    all
}

fn connected(s: &mut WorkspaceState, reconnect: bool) -> Vec<String> {
    fetched(&reduce(
        s,
        Input::Provider(ProviderEvent::Connected { reconnect }),
    ))
}

fn reconnect(s: &mut WorkspaceState) -> Vec<String> {
    reduce(s, Input::Provider(ProviderEvent::Disconnected));
    connected(s, true)
}

fn open(s: &mut WorkspaceState, c: &str) -> Vec<String> {
    fetched(&reduce(s, Input::Open(cid(c))))
}

fn panes(s: &mut WorkspaceState, entered: Option<&str>, beside: &[&str]) -> Vec<String> {
    fetched(&reduce(
        s,
        Input::ShowInPanes {
            entered: entered.map(cid),
            beside: beside.iter().map(|c| cid(c)).collect(),
        },
    ))
}

/// A in the focused pane, B in the other, both loaded.
fn split() -> WorkspaceState {
    let mut s = state();
    open(&mut s, "B");
    load(&mut s, "B");
    panes(&mut s, Some("A"), &["B"]);
    load(&mut s, "A");
    s
}

#[test]
fn a_pane_without_the_focus_shows_edits_and_deletes_made_offline() {
    let mut s = split();
    assert_eq!(reconnect(&mut s), ["A", "B"]);
    let mut edited = msg("B", "2.000000", "edited while away");
    edited.edited = Some(domain::test_support::ts("3.000000"));
    // 1.000000 was deleted while away.
    answer(&mut s, "B", vec![edited]);
    load(&mut s, "A");
    let held: Vec<_> = s.windows[&cid("B")]
        .messages()
        .iter()
        .map(|m| (m.id.clone(), m.text.to_string()))
        .collect();
    assert_eq!(
        held,
        [(mid("B", "2.000000"), "edited while away".to_string())]
    );
}

#[test]
fn a_pop_out_and_the_main_view_are_both_refetched() {
    let mut s = state();
    open(&mut s, "A");
    load(&mut s, "A");
    reduce(&mut s, Input::OpenUnfocused(cid("B")));
    load(&mut s, "B");
    assert_eq!(reconnect(&mut s), ["A", "B"]);
}

#[test]
fn a_conversation_shown_twice_is_fetched_once_per_reconnect() {
    let mut s = split();
    reduce(&mut s, Input::OpenUnfocused(cid("A")));
    reduce(&mut s, Input::OpenUnfocused(cid("B")));
    for _ in 0..2 {
        assert_eq!(reconnect(&mut s), ["A", "B"]);
        load(&mut s, "A");
        load(&mut s, "B");
    }
}

#[test]
fn one_conversation_on_screen_fetches_only_itself() {
    let mut s = state();
    open(&mut s, "A");
    load(&mut s, "A");
    // A pop-out that is closed again is not on screen.
    reduce(&mut s, Input::OpenUnfocused(cid("B")));
    load(&mut s, "B");
    reduce(&mut s, Input::CloseUnfocused(cid("B")));
    assert_eq!(reconnect(&mut s), ["A"]);
}

#[test]
fn a_recent_conversation_is_refetched_when_it_is_opened() {
    let mut s = state();
    open(&mut s, "B");
    load(&mut s, "B");
    open(&mut s, "A");
    load(&mut s, "A");
    assert_eq!(reconnect(&mut s), ["A"]);
    load(&mut s, "A");
    assert_eq!(open(&mut s, "B"), ["B"]);
    // The answer reconciles: what was deleted while away goes.
    answer(&mut s, "B", page("B", &["2.000000"]));
    assert_eq!(s.windows[&cid("B")].messages().len(), 1);
    open(&mut s, "A");
    assert_eq!(open(&mut s, "B"), [""; 0]);
}

#[test]
fn a_recent_conversation_opened_offline_waits_for_the_connection() {
    let mut s = state();
    open(&mut s, "B");
    load(&mut s, "B");
    open(&mut s, "A");
    load(&mut s, "A");
    reconnect(&mut s);
    load(&mut s, "A");
    reduce(&mut s, Input::Provider(ProviderEvent::Disconnected));
    assert_eq!(open(&mut s, "B"), [""; 0]);
    // On screen now, so the next connection fetches it, and only it.
    assert_eq!(connected(&mut s, true), ["B"]);
}

#[test]
fn a_recent_conversation_reached_by_a_message_is_refetched() {
    let mut s = state();
    open(&mut s, "B");
    load(&mut s, "B");
    open(&mut s, "A");
    load(&mut s, "A");
    reconnect(&mut s);
    let fx = reduce(&mut s, Input::OpenAt(mid("B", "1.000000")));
    assert_eq!(fetched(&fx), ["B"]);
}
