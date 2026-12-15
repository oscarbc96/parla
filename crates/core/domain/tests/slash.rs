use std::sync::Arc;

use domain::test_support::{cid, conv, member, uid};
use domain::{
    AdminCall, Bootstrap, ConversationId, ConversationKind, ConversationPrefs, Input,
    MessageTarget, MsgTo, PresenceSetting, RemindTarget, SlashAction, SlashCommand, SlashError,
    WorkspaceState, parse_slash, reduce, slash_to_input as to_action,
};
use settings::WorkspaceKey;

fn direct(id: &str, peer: &str) -> domain::Conversation {
    let mut c = conv(id, "dm");
    c.kind = ConversationKind::Direct;
    c.peer = Some(uid(peer));
    c
}

/// A fixed wall clock, so `/dnd 2h` maps to a stable deadline.
const NOW: i64 = 1_700_000_000;

fn ok(input: &str) -> SlashCommand {
    match parse_slash(input) {
        Some(Ok(c)) => c,
        other => panic!("{input:?} did not parse: {other:?}"),
    }
}

fn err(input: &str) -> SlashError {
    match parse_slash(input) {
        Some(Err(e)) => e,
        other => panic!("{input:?} did not fail: {other:?}"),
    }
}

/// The reducer input of a command run from `#ops`.
fn slash_to_input(
    cmd: SlashCommand,
    state: &WorkspaceState,
    now_unix: i64,
) -> Result<Input, SlashError> {
    match to_action(cmd, state, now_unix, &cid("C1"))? {
        SlashAction::Apply(i) => Ok(i),
        other => panic!("not an input: {other:?}"),
    }
}

fn run_in(input: &str, here: &str, s: &WorkspaceState) -> Result<SlashAction, SlashError> {
    to_action(ok(input), s, NOW, &cid(here))
}

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            self_user: uid("me"),
            workspace_name: Arc::from("W"),
            conversations: vec![conv("C1", "ops"), conv("C2", "dev"), direct("D1", "U1")],
            members: vec![member("U1", "Ana"), member("U2", "Bo")],
        }),
    );
    s
}

#[test]
fn remind_me_in_minutes() {
    assert_eq!(
        ok("/remind me stretch in 20 minutes"),
        SlashCommand::Remind {
            target: RemindTarget::Me,
            what: "stretch".into(),
            when: "in 20 minutes".into(),
        }
    );
    // The provider receives the when verbatim, short forms included.
    assert_eq!(
        ok("/remind me stretch in 20 min"),
        SlashCommand::Remind {
            target: RemindTarget::Me,
            what: "stretch".into(),
            when: "in 20 min".into(),
        }
    );
}

#[test]
fn remind_person_tomorrow_at() {
    assert_eq!(
        ok("/remind @ana send the report tomorrow at 09:00"),
        SlashCommand::Remind {
            target: RemindTarget::Person("ana".into()),
            what: "send the report".into(),
            when: "tomorrow at 09:00".into(),
        }
    );
    assert_eq!(
        ok("/remind @ana ping tomorrow"),
        SlashCommand::Remind {
            target: RemindTarget::Person("ana".into()),
            what: "ping".into(),
            when: "tomorrow".into(),
        }
    );
}

#[test]
fn remind_quoted_what_first() {
    assert_eq!(
        ok(r#"/remind me "call the bank" in 2 hours"#),
        SlashCommand::Remind {
            target: RemindTarget::Me,
            what: "call the bank".into(),
            when: "in 2 hours".into(),
        }
    );
}

#[test]
fn remind_channel_and_every() {
    assert_eq!(
        ok("/remind #ops water the plants on monday at 09:00"),
        SlashCommand::Remind {
            target: RemindTarget::Conversation("ops".into()),
            what: "water the plants".into(),
            when: "on monday at 09:00".into(),
        }
    );
    assert_eq!(
        ok("/remind me water the plants every monday"),
        SlashCommand::Remind {
            target: RemindTarget::Me,
            what: "water the plants".into(),
            when: "every monday".into(),
        }
    );
    assert_eq!(
        ok("/remind me pay rent on 2026-12-01 at 10:00"),
        SlashCommand::Remind {
            target: RemindTarget::Me,
            what: "pay rent".into(),
            when: "on 2026-12-01 at 10:00".into(),
        }
    );
}

#[test]
fn remind_without_when_is_usage() {
    assert!(matches!(err("/remind me stretch"), SlashError::Usage(_)));
    assert!(matches!(err("/remind me"), SlashError::Usage(_)));
    assert!(matches!(err("/remind"), SlashError::Usage(_)));
    // No target: a reminder always names me, a person or a conversation.
    assert!(matches!(
        err("/remind stretch in 2 minutes"),
        SlashError::Usage(_)
    ));
    // An empty quoted what is not a reminder either.
    assert!(matches!(
        err(r#"/remind me "   " in 2 hours"#),
        SlashError::Usage(_)
    ));
}

#[test]
fn dnd_forms() {
    assert_eq!(ok("/dnd"), SlashCommand::Dnd(Some(60)));
    assert_eq!(ok("/dnd 30"), SlashCommand::Dnd(Some(30)));
    assert_eq!(ok("/dnd 45m"), SlashCommand::Dnd(Some(45)));
    assert_eq!(ok("/dnd 2h"), SlashCommand::Dnd(Some(120)));
    assert_eq!(ok("/dnd off"), SlashCommand::DndOff);
    assert_eq!(ok("/DND Off"), SlashCommand::DndOff);
    assert!(matches!(err("/dnd 0m"), SlashError::Usage(_)));
    assert!(matches!(err("/dnd 2 weeks"), SlashError::Usage(_)));
    assert!(matches!(err("/dnd soon"), SlashError::Usage(_)));
}

#[test]
fn status_with_emoji_and_clear() {
    assert_eq!(
        ok("/status :palm_tree: On vacation"),
        SlashCommand::Status {
            emoji: Some("palm_tree".into()),
            text: "On vacation".into(),
        }
    );
    assert_eq!(
        ok("/status :coffee:"),
        SlashCommand::Status {
            emoji: Some("coffee".into()),
            text: String::new(),
        }
    );
    assert_eq!(
        ok("/status in a meeting"),
        SlashCommand::Status {
            emoji: None,
            text: "in a meeting".into(),
        }
    );
    assert_eq!(ok("/status clear"), SlashCommand::ClearStatus);
    assert_eq!(ok("/status"), SlashCommand::ClearStatus);
}

#[test]
fn away_and_active() {
    assert_eq!(ok("/away"), SlashCommand::Away);
    assert_eq!(ok("/active"), SlashCommand::Active);
    assert_eq!(ok("/Away"), SlashCommand::Away);
}

#[test]
fn unknown_command() {
    assert_eq!(err("/giphy cats"), SlashError::Unknown("giphy".into()));
    assert_eq!(err("/"), SlashError::Unknown(String::new()));
}

#[test]
fn not_a_command() {
    assert!(parse_slash("hello /remind").is_none());
    assert!(parse_slash("").is_none());
    assert!(parse_slash("   ").is_none());
    // A command may be indented.
    assert!(parse_slash("  /away").is_some());
}

#[test]
fn resolves_person_and_conversation_names() {
    let s = state();
    match slash_to_input(ok("/remind @ana stretch in 20 minutes"), &s, NOW) {
        Ok(Input::AddReminder {
            text, when, user, ..
        }) => {
            assert_eq!(&*text, "stretch");
            assert_eq!(&*when, "in 20 minutes");
            assert_eq!(user, Some(uid("U1")));
        }
        other => panic!("{other:?}"),
    }
    // Case-insensitive, by display name.
    assert!(matches!(
        slash_to_input(ok("/remind @ANA stretch in 20 minutes"), &s, NOW),
        Ok(Input::AddReminder {
            user: Some(u),
            ..
        }) if u == uid("U1")
    ));
    // A conversation is validated by name.
    assert!(matches!(
        slash_to_input(ok("/remind #ops water in 2 hours"), &s, NOW),
        Ok(Input::AddReminder { user: None, .. })
    ));
    assert_eq!(
        slash_to_input(ok("/remind @nobody x in 2 hours"), &s, NOW).unwrap_err(),
        SlashError::UnknownName("nobody".into())
    );
    assert!(matches!(
        slash_to_input(ok("/remind #nope x in 2 hours"), &s, NOW),
        Err(SlashError::UnknownName(n)) if n == "nope"
    ));
    // A handle wins over another member's display name.
    let mut s2 = s.clone();
    let mut bo = member("U3", "Someone");
    bo.handle = Arc::from("ana");
    s2.members.insert(bo.id.clone(), bo);
    assert!(matches!(
        slash_to_input(ok("/remind @ana x in 2 hours"), &s2, NOW),
        Ok(Input::AddReminder { user: Some(u), .. }) if u == uid("U3")
    ));
    // Me needs no lookup.
    assert!(matches!(
        slash_to_input(ok("/remind me x in 2 hours"), &s, NOW),
        Ok(Input::AddReminder { user: None, .. })
    ));
}

#[test]
fn maps_dnd_status_and_presence_to_inputs() {
    let s = state();
    assert!(matches!(
        slash_to_input(ok("/dnd 2h"), &s, NOW),
        Ok(Input::Snooze {
            minutes: 120,
            now_unix
        }) if now_unix == NOW
    ));
    assert!(matches!(
        slash_to_input(ok("/dnd"), &s, NOW),
        Ok(Input::Snooze {
            minutes: 60,
            now_unix
        }) if now_unix == NOW
    ));
    assert!(matches!(
        slash_to_input(ok("/dnd off"), &s, NOW),
        Ok(Input::EndSnooze)
    ));
    assert!(matches!(
        slash_to_input(ok("/away"), &s, NOW),
        Ok(Input::SetPresence(PresenceSetting::Away))
    ));
    assert!(matches!(
        slash_to_input(ok("/active"), &s, NOW),
        Ok(Input::SetPresence(PresenceSetting::Auto))
    ));
    assert!(matches!(
        slash_to_input(ok("/status clear"), &s, NOW),
        Ok(Input::SetStatus(None))
    ));
    match slash_to_input(ok("/status :coffee: brewing"), &s, NOW) {
        Ok(Input::SetStatus(Some(st))) => {
            assert_eq!(&*st.text, "brewing");
            assert_eq!(st.emoji.as_ref().map(|e| &*e.shortcode), Some("coffee"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn parses_invite_topic_leave_mute_msg() {
    assert_eq!(
        ok("/invite @ana @bo #dev"),
        SlashCommand::Invite {
            people: vec!["ana".into(), "bo".into()],
            channel: Some("dev".into()),
        }
    );
    assert_eq!(
        ok("/invite @ana"),
        SlashCommand::Invite {
            people: vec!["ana".into()],
            channel: None,
        }
    );
    assert!(matches!(err("/invite"), SlashError::Usage(_)));
    assert!(matches!(err("/invite #dev"), SlashError::Usage(_)));
    assert!(matches!(err("/invite ana"), SlashError::Usage(_)));
    assert_eq!(
        ok("/topic  Ship it  "),
        SlashCommand::Topic("Ship it".into())
    );
    assert!(matches!(err("/topic"), SlashError::Usage(_)));
    assert_eq!(ok("/leave"), SlashCommand::Leave);
    assert!(matches!(err("/leave now"), SlashError::Usage(_)));
    assert_eq!(ok("/mute"), SlashCommand::Mute);
    assert!(matches!(err("/mute x"), SlashError::Usage(_)));
    assert_eq!(
        ok("/msg @ana hello there"),
        SlashCommand::Msg {
            to: MsgTo::Person("ana".into()),
            text: "hello there".into(),
        }
    );
    assert_eq!(
        ok("/msg #dev"),
        SlashCommand::Msg {
            to: MsgTo::Channel("dev".into()),
            text: String::new(),
        }
    );
    assert!(matches!(err("/msg"), SlashError::Usage(_)));
    assert!(matches!(err("/msg ana hi"), SlashError::Usage(_)));
    assert_eq!(
        ok("/me  waves hello "),
        SlashCommand::Me("waves hello".into())
    );
    assert!(matches!(err("/me"), SlashError::Usage(_)));
    assert!(matches!(err("/me   "), SlashError::Usage(_)));
}

#[test]
fn me_maps_to_a_me_message_in_the_open_conversation() {
    let s = state();
    for here in ["C2", "D1"] {
        match run_in("/me waves", here, &s) {
            Ok(SlashAction::Apply(Input::SendMe { conversation, text })) => {
                assert_eq!(conversation, cid(here));
                assert_eq!(&*text, "waves");
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn me_is_only_requested_when_the_provider_has_it() {
    let mut s = state();
    let input = Input::SendMe {
        conversation: cid("C1"),
        text: "waves".into(),
    };
    let fx = reduce(&mut s, input.clone());
    assert!(fx.iter().all(|e| !matches!(e, domain::Effect::Call(_))));
    s.caps.me_messages = true;
    let fx = reduce(&mut s, input);
    assert!(
        fx.iter()
            .any(|e| matches!(e, domain::Effect::Call(domain::ProviderCall::SendMe { .. })))
    );
}

/// The admin call a command run in `here` asks for.
fn admin(input: &str, here: &str, s: &WorkspaceState) -> Result<AdminCall, SlashError> {
    match run_in(input, here, s)? {
        SlashAction::Apply(Input::Admin(a)) => Ok(a),
        other => panic!("{input:?}: {other:?}"),
    }
}

/// The notify prefs a command run in `here` sets, and whether the provider keeps them.
fn prefs(input: &str, here: &str, s: &WorkspaceState) -> (ConversationId, ConversationPrefs, bool) {
    match run_in(input, here, s) {
        Ok(SlashAction::Apply(Input::SetNotifyPrefs {
            conversation,
            prefs,
        })) => (conversation, prefs, true),
        Ok(SlashAction::Apply(Input::SetLocalNotifyPrefs {
            conversation,
            prefs,
        })) => (conversation, prefs, false),
        other => panic!("{input:?}: {other:?}"),
    }
}

fn message(input: &str, s: &WorkspaceState) -> Result<(MessageTarget, Option<String>), SlashError> {
    match run_in(input, "C1", s)? {
        SlashAction::Message { to, text } => Ok((to, text)),
        other => panic!("{input:?}: {other:?}"),
    }
}

#[test]
fn invite_resolves_people_and_channel() {
    let s = state();
    assert_eq!(
        admin("/invite @ana @bo", "C1", &s),
        Ok(AdminCall::Invite {
            conversation: cid("C1"),
            users: vec![uid("U1"), uid("U2")],
        })
    );
    assert_eq!(
        admin("/invite @ana #dev", "C1", &s),
        Ok(AdminCall::Invite {
            conversation: cid("C2"),
            users: vec![uid("U1")],
        })
    );
    assert_eq!(
        admin("/invite @nobody", "C1", &s),
        Err(SlashError::UnknownName("nobody".into()))
    );
    assert_eq!(
        admin("/invite @ana #nope", "C1", &s),
        Err(SlashError::UnknownName("nope".into()))
    );
}

#[test]
fn topic_and_leave_act_on_the_open_channel() {
    let s = state();
    assert_eq!(
        admin("/topic Ship it", "C1", &s),
        Ok(AdminCall::SetTopic {
            conversation: cid("C1"),
            topic: "Ship it".into(),
        })
    );
    assert_eq!(admin("/leave", "C2", &s), Ok(AdminCall::Leave(cid("C2"))));
}

#[test]
fn channel_only_commands_refuse_a_direct_message() {
    let s = state();
    for (line, name) in [
        ("/invite @ana", "invite"),
        ("/topic x", "topic"),
        ("/leave", "leave"),
    ] {
        assert_eq!(
            admin(line, "D1", &s),
            Err(SlashError::NotHere(name.into())),
            "{line}"
        );
    }
    // A direct conversation as the invite target is refused too.
    assert_eq!(
        admin("/invite @ana #dm", "C1", &s),
        Err(SlashError::NotHere("invite".into()))
    );
}

#[test]
fn mute_toggles_through_the_provider_or_locally() {
    let mut s = state();
    s.caps.notify_prefs = true;
    let on = ConversationPrefs {
        muted: true,
        ..Default::default()
    };
    assert_eq!(prefs("/mute", "C1", &s), (cid("C1"), on, true));
    s.notify_prefs.insert(cid("C1"), on);
    assert_eq!(
        prefs("/mute", "C1", &s),
        (cid("C1"), ConversationPrefs::default(), true)
    );
    // Muted by the provider without prefs: the command unmutes.
    s.notify_prefs.clear();
    s.conversations.get_mut(&cid("C2")).unwrap().is_muted = true;
    assert_eq!(
        prefs("/mute", "C2", &s),
        (cid("C2"), ConversationPrefs::default(), true)
    );
    // No provider levels: Parla keeps its own.
    s.caps.notify_prefs = false;
    assert_eq!(prefs("/mute", "C1", &s), (cid("C1"), on, false));
}

#[test]
fn msg_targets() {
    let s = state();
    // A known direct message resolves to its conversation.
    assert_eq!(
        message("/msg @ana hi there", &s),
        Ok((
            MessageTarget::Conversation(cid("D1")),
            Some("hi there".into())
        ))
    );
    // No direct message yet: the provider has to open it.
    assert_eq!(
        message("/msg @bo", &s),
        Ok((MessageTarget::Direct(uid("U2")), None))
    );
    assert_eq!(
        message("/msg #dev ship it", &s),
        Ok((
            MessageTarget::Conversation(cid("C2")),
            Some("ship it".into())
        ))
    );
    assert_eq!(
        message("/msg @nobody hi", &s),
        Err(SlashError::UnknownName("nobody".into()))
    );
    assert_eq!(
        message("/msg #nope", &s),
        Err(SlashError::UnknownName("nope".into()))
    );
}

fn run(text: &str, s: &WorkspaceState) -> Result<Input, SlashError> {
    slash_to_input(ok(text), s, NOW)
}

#[test]
fn a_provider_without_repeat_or_others_refuses_them_by_name() {
    let mut s = state();
    s.caps.reminders = true;
    assert_eq!(
        run("/remind @ana x in 2 hours", &s).unwrap_err(),
        SlashError::RemindOthersUnsupported
    );
    assert_eq!(
        run("/remind #ops x in 2 hours", &s).unwrap_err(),
        SlashError::RemindOthersUnsupported
    );
    assert_eq!(
        run("/remind me stretch every monday", &s).unwrap_err(),
        SlashError::RemindRepeatUnsupported
    );
    assert!(run("/remind me stretch in 2 hours", &s).is_ok());
    // With the capabilities, both go through.
    s.caps.reminder_repeat = true;
    s.caps.reminder_for_others = true;
    assert!(run("/remind @ana x in 2 hours", &s).is_ok());
    assert!(run("/remind me stretch every monday", &s).is_ok());
}

#[test]
fn collapse_and_expand_parse_without_arguments() {
    assert_eq!(ok("/collapse"), SlashCommand::Collapse);
    assert_eq!(ok("/EXPAND"), SlashCommand::Expand);
    assert!(matches!(err("/collapse now"), SlashError::Usage(_)));
    assert!(matches!(err("/expand all"), SlashError::Usage(_)));
}

#[test]
fn collapse_and_expand_set_previews_of_the_open_conversation() {
    let st = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100);
    for (cmd, want) in [
        (SlashCommand::Collapse, true),
        (SlashCommand::Expand, false),
    ] {
        match to_action(cmd, &st, NOW, &cid("c1")) {
            Ok(SlashAction::Apply(Input::SetPreviewsCollapsed {
                conversation,
                collapsed,
            })) => {
                assert_eq!(conversation, cid("c1"));
                assert_eq!(collapsed, want);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
}
