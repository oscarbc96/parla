use std::sync::Arc;

use domain::test_support::{Call, FakeProvider, cid, conv, ts, uid};
use domain::{
    AppCommand, AppCommandError, Bootstrap, Capabilities, ChatProvider, Effect, Input,
    MAX_APP_COMMANDS, ProviderError, ProviderEvent, WorkspaceState, reduce,
};
use futures::executor::block_on;
use settings::WorkspaceKey;

fn cmd(name: &str) -> AppCommand {
    AppCommand {
        name: name.into(),
        description: format!("{name} things"),
        usage: "[text]".into(),
        app: "Echo".into(),
        key: "A1".into(),
    }
}

fn state(on: bool) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.caps.app_commands = on;
    s
}

fn fetches(fx: &[Effect]) -> bool {
    fx.iter().any(|e| matches!(e, Effect::FetchAppCommands))
}

fn connected(reconnect: bool) -> Input {
    Input::Provider(ProviderEvent::Connected { reconnect })
}

#[test]
fn loaded_replaces_the_list_and_signals_a_change() {
    let mut s = state(true);
    let fx = reduce(&mut s, Input::AppCommandsLoaded(vec![cmd("a"), cmd("b")]));
    assert_eq!(s.app_commands.len(), 2);
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::Changed(domain::Changed::AppCommands)))
    );
    reduce(&mut s, Input::AppCommandsLoaded(vec![cmd("c")]));
    assert_eq!(s.app_commands.len(), 1);
    assert_eq!(s.app_commands[0].name, "c");
}

#[test]
fn the_list_is_bounded() {
    let mut s = state(true);
    let many = (0..MAX_APP_COMMANDS + 10)
        .map(|i| cmd(&format!("c{i:05}")))
        .collect();
    reduce(&mut s, Input::AppCommandsLoaded(many));
    assert_eq!(s.app_commands.len(), MAX_APP_COMMANDS);
}

#[test]
fn bootstrap_and_reconnect_fetch_only_with_the_capability() {
    let boot = || Bootstrap {
        self_user: uid("me"),
        workspace_name: Arc::from("Acme"),
        conversations: vec![],
        members: vec![],
    };
    let mut s = state(true);
    assert!(
        !fetches(&reduce(&mut s, connected(false))),
        "bootstrap loads it"
    );
    assert!(fetches(&reduce(&mut s, Input::Bootstrapped(boot()))));
    assert!(fetches(&reduce(&mut s, connected(true))));
    let mut s = state(false);
    assert!(!fetches(&reduce(&mut s, Input::Bootstrapped(boot()))));
    assert!(!fetches(&reduce(&mut s, connected(true))));
}

#[test]
fn a_change_event_refetches_only_with_the_capability() {
    let ev = Input::Provider(ProviderEvent::AppCommandsChanged);
    assert!(fetches(&reduce(&mut state(true), ev.clone())));
    assert!(!fetches(&reduce(&mut state(false), ev)));
}

fn fake(on: bool) -> FakeProvider {
    let f = FakeProvider::new("w1", uid("me")).with_capabilities(Capabilities {
        app_commands: on,
        ..Default::default()
    });
    f.add_conversation(conv("c1", "general"));
    f
}

#[test]
fn the_fake_lists_and_records_runs() {
    let f = fake(true);
    f.add_app_command(cmd("echo"));
    assert_eq!(block_on(f.app_commands()).unwrap(), vec![cmd("echo")]);
    block_on(f.run_app_command(&cid("c1"), Some(&ts("1.000000")), &cmd("echo"), "hi")).unwrap();
    assert!(matches!(
        f.calls().last(),
        Some(Call::AppCommand { text, thread: Some(_), .. }) if &**text == "hi"
    ));
}

#[test]
fn the_fake_run_fails_as_scripted_and_is_not_recorded() {
    let f = fake(true);
    f.set_app_command_error(Some(AppCommandError::NoAnswer));
    let r = block_on(f.run_app_command(&cid("c1"), None, &cmd("echo"), ""));
    assert_eq!(r, Err(AppCommandError::NoAnswer));
    assert!(f.calls().is_empty());
}

#[test]
fn without_the_capability_both_are_unsupported() {
    let f = fake(false);
    assert_eq!(block_on(f.app_commands()), Err(ProviderError::Unsupported));
    assert_eq!(
        block_on(f.run_app_command(&cid("c1"), None, &cmd("echo"), "")),
        Err(AppCommandError::Provider(ProviderError::Unsupported))
    );
}

#[test]
fn an_ephemeral_reply_shows_but_is_never_stored_unread_or_notified() {
    use domain::test_support::msg;
    use domain::{HistoryPage, PersistOp};
    let mut s = state(true);
    s.self_user = Some(uid("me"));
    s.conversations.insert(cid("c1"), conv("c1", "general"));
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: HistoryPage {
                messages: vec![msg("c1", "1.000000", "hello")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let before = s.conversations[&cid("c1")].clone();
    let mut m = msg("c1", "2.000000", "only you");
    m.ephemeral = true;
    let fx = reduce(&mut s, Input::Provider(ProviderEvent::MessagePosted(m)));
    let shown: Vec<_> = s.windows[&cid("c1")]
        .messages()
        .iter()
        .map(|m| (&*m.text, m.ephemeral))
        .collect();
    assert_eq!(shown, [("hello", false), ("only you", true)]);
    assert!(!fx.iter().any(|e| matches!(
        e,
        Effect::Persist(PersistOp::Messages { .. }) | Effect::MaybeNotify { .. }
    )));
    let after = &s.conversations[&cid("c1")];
    assert_eq!(after.latest, before.latest);
    assert_eq!(after.unread, before.unread);
    assert_eq!(after.mentions, before.mentions);
}
