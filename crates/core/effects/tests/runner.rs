//! `Runner::start` for each round-trip effect: success, provider error and
//! out of reach, with the exact `Settled` and the exact provider calls.

use std::sync::Arc;

use domain::test_support::{Call, Op, cid, cmid, mid, msg, ts, uid};
use domain::{
    CallOutput, Effect, EmojiRef, Input, Load, Loaded, PersistOp, ProviderCall, ProviderError,
    SavedChange, SavedFilter,
};
use effects::Settled;

use store::Store;

use crate::support::{Rig, rig, rig_with, texts};

/// A provider that can pin, snooze and watch presence.
fn capable() -> Rig {
    rig_with(
        50,
        domain::Capabilities {
            pins: true,
            dnd: true,
            presence_watch: true,
            ..Default::default()
        },
    )
}

fn err() -> ProviderError {
    ProviderError::Network("down".into())
}

fn emoji() -> EmojiRef {
    EmojiRef {
        shortcode: Arc::from("tada"),
        unicode: None,
        skin_tone: None,
    }
}

#[test]
fn not_a_round_trip_goes_back_to_the_host() {
    let r = rig(50);
    let local = domain::LocalSchedule {
        id: domain::ScheduleId("s1".into()),
        conversation: cid("c1"),
        thread: None,
        text: "later".into(),
        files: Vec::new(),
        post_at: 10,
        created_ms: 5,
        state: domain::LocalScheduleState::Pending,
    };
    let reminder = domain::Reminder {
        id: domain::ReminderId("r1".into()),
        text: "tea".into(),
        due: Some(1),
        recurring: false,
        interval_secs: 0,
        completed: false,
        fired: true,
        for_user: uid("u1"),
        link: None,
        snoozed_until: None,
    };
    let ring = domain::Ring {
        conversation: cid("c1"),
        live_call: domain::LiveCallId("h1".into()),
        from: uid("u2"),
        since: std::time::Instant::now(),
    };
    let host_run = [
        Effect::Persist(PersistOp::DeleteConversation(cid("c1"))),
        Effect::ConfirmGone(vec![cid("c1")]),
        Effect::MarkRead {
            conversation: cid("c1"),
            ts: ts("1.0"),
        },
        Effect::Outbox(domain::OutboxOp::Remove(cmid("m1"))),
        Effect::MaybeNotify {
            conversation: cid("c1"),
            message: mid("c1", "1.0"),
        },
        Effect::Reload(cid("c1")),
        Effect::SendLocal(local),
        Effect::AskLate(vec![domain::ScheduleId("s1".into())]),
        Effect::RetryOutbox { after_secs: 3 },
        Effect::WakeAt(None),
        Effect::ReminderDue(reminder),
        Effect::StartRing(ring),
        Effect::StopRing {
            conversation: cid("c1"),
            reason: domain::RingEnd::Cancelled,
        },
        Effect::OpenLiveCall {
            conversation: cid("c1"),
        },
        Effect::SendTyping {
            conversation: cid("c1"),
            thread: None,
        },
        Effect::TypingWakeAt(None),
        Effect::Changed(domain::Changed::Members),
    ];
    for e in host_run {
        let sent = format!("{e:?}");
        let back = r.runner.start(e).err().expect("handed back");
        assert_eq!(format!("{back:?}"), sent);
    }
    assert_eq!(r.fake.request_count(), 0);
    assert!(r.fake.calls().is_empty());
}

#[test]
fn call_ok_and_error() {
    let r = capable();
    let c = ProviderCall::SetPinned {
        id: mid("c1", "1.0"),
        pinned: true,
    };
    let Settled::Input(Input::CallFinished { call, result }) = r.run(Effect::Call(c.clone()))
    else {
        panic!("not settled with an input");
    };
    assert!(matches!(call, ProviderCall::SetPinned { pinned: true, .. }));
    assert!(matches!(result, Ok(CallOutput::None)));

    r.fake.fail_next(Op::SetPinned, err());
    let Settled::Input(Input::CallFinished { result, .. }) = r.run(Effect::Call(c)) else {
        panic!("not settled with an input");
    };
    assert_eq!(result.unwrap_err(), err());
}

#[test]
fn call_out_of_reach_is_unsupported() {
    let r = rig(50);
    let Settled::Input(Input::CallFinished { result, .. }) =
        r.run(Effect::Call(ProviderCall::WatchPresence(vec![uid("u2")])))
    else {
        panic!("not settled with an input");
    };
    assert_eq!(result.unwrap_err(), ProviderError::Unsupported);
    assert!(r.fake.calls().is_empty());
}

#[test]
fn call_writes_reach_the_provider_once() {
    let r = capable();
    r.run(Effect::Call(ProviderCall::WatchPresence(vec![uid("u2")])));
    assert_eq!(r.fake.calls(), vec![Call::WatchPresence(vec![uid("u2")])]);
}

#[test]
fn load_ok_and_error() {
    let r = capable();
    let Settled::Input(Input::Loaded(Ok(Loaded::Dnd(_)))) = r.run(Effect::Load(Load::Dnd)) else {
        panic!("not a loaded dnd");
    };
    r.fake.fail_next(Op::Dnd, err());
    let Settled::Input(Input::Loaded(Err((load, e)))) = r.run(Effect::Load(Load::Dnd)) else {
        panic!("not a failed load");
    };
    assert!(matches!(load, Load::Dnd));
    assert_eq!(e, err());
}

#[test]
fn history_first_page_ok_and_failed() {
    let r = rig(2);
    r.fake.add_messages(
        &cid("c1"),
        vec![
            msg("c1", "1.0", "a"),
            msg("c1", "2.0", "b"),
            msg("c1", "3.0", "c"),
        ],
    );
    let e = Effect::FetchHistory {
        conversation: cid("c1"),
        before: None,
    };
    let Settled::Input(Input::HistoryLoaded { conversation, page }) = r.run(e.clone()) else {
        panic!("not loaded");
    };
    assert_eq!(conversation, cid("c1"));
    assert_eq!(texts(&page.messages), ["b", "c"]);
    assert!(page.has_more);
    assert_eq!(r.fake.request_count(), 1);

    r.fake.fail_next(Op::History, err());
    let Settled::InputFailed { input, error } = r.run(e) else {
        panic!("not failed");
    };
    assert!(matches!(input, Input::HistoryFailed(c) if c == cid("c1")));
    assert_eq!(error, Some(err()));
}

#[test]
fn history_below_a_row_is_an_older_page_even_when_empty() {
    let r = rig(2);
    r.fake.add_messages(
        &cid("c1"),
        vec![msg("c1", "1.0", "a"), msg("c1", "2.0", "b")],
    );
    let e = Effect::FetchHistory {
        conversation: cid("c1"),
        before: Some(ts("2.0")),
    };
    let Settled::Input(Input::OlderLoaded {
        conversation,
        before,
        page,
    }) = r.run(e)
    else {
        panic!("not an older page");
    };
    assert_eq!((conversation, before), (cid("c1"), ts("2.0")));
    assert_eq!(texts(&page.messages), ["a"]);
    // Nothing below the oldest row: still an older page, never the newest.
    let e = Effect::FetchHistory {
        conversation: cid("c1"),
        before: Some(ts("1.0")),
    };
    let Settled::Input(Input::OlderLoaded { page, .. }) = r.run(e) else {
        panic!("an empty older page must stay one");
    };
    assert!(page.messages.is_empty());
}

#[test]
fn history_older_page_error_is_a_plain_failure() {
    let r = rig(2);
    r.fake.fail_next(Op::History, err());
    let e = Effect::FetchHistory {
        conversation: cid("c1"),
        before: Some(ts("2.0")),
    };
    let Settled::Failed { effect, error } = r.run(e) else {
        panic!("not failed");
    };
    assert!(matches!(
        effect,
        Effect::FetchHistory {
            before: Some(_),
            ..
        }
    ));
    assert_eq!(error, Some(err()));
}

#[test]
fn between_ok_and_error() {
    let r = rig(50);
    r.fake.add_messages(
        &cid("c1"),
        vec![
            msg("c1", "1.0", "a"),
            msg("c1", "2.0", "b"),
            msg("c1", "3.0", "c"),
        ],
    );
    let e = Effect::FetchBetween {
        conversation: cid("c1"),
        after: None,
        before: ts("3.0"),
    };
    let Settled::Input(Input::GapPageLoaded {
        after,
        before,
        page,
        ..
    }) = r.run(e.clone())
    else {
        panic!("not loaded");
    };
    assert_eq!((after, before), (None, ts("3.0")));
    assert_eq!(texts(&page.messages), ["b", "a"]);
    assert_eq!(
        r.fake.calls(),
        vec![Call::HistoryBetween {
            conversation: cid("c1"),
            after: ts("0.000000"),
            before: Some(ts("3.0")),
        }]
    );

    r.fake.fail_next(Op::HistoryBetween, err());
    let Settled::Failed { effect, error } = r.run(e) else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::FetchBetween { .. }));
    assert_eq!(error, Some(err()));
}

#[test]
fn send_ok_and_error() {
    let r = rig(50);
    let e = Effect::CallSend {
        conversation: cid("c1"),
        text: Arc::from("hi"),
        id: cmid("k1"),
    };
    let Settled::Input(Input::SendFinished {
        conversation,
        id,
        result,
    }) = r.run(e.clone())
    else {
        panic!("not finished");
    };
    assert_eq!((conversation, id), (cid("c1"), cmid("k1")));
    assert_eq!(&*result.unwrap().text, "hi");
    assert_eq!(
        r.fake.calls(),
        vec![Call::Send {
            conversation: cid("c1"),
            text: "hi".into(),
            thread: None,
            id: cmid("k1"),
        }]
    );

    r.fake.fail_next(Op::Send, err());
    let Settled::Input(Input::SendFinished { result, .. }) = r.run(e) else {
        panic!("not finished");
    };
    assert_eq!(result.unwrap_err(), err());
    assert_eq!(r.fake.calls().len(), 1, "the failed send is not recorded");
}

#[test]
fn reply_ok_and_error() {
    let r = rig(50);
    let e = Effect::CallReply {
        root: mid("c1", "1.0"),
        text: Arc::from("re"),
        broadcast: true,
        id: cmid("k2"),
    };
    let Settled::Input(Input::SendFinished {
        conversation,
        id,
        result,
    }) = r.run(e.clone())
    else {
        panic!("not finished");
    };
    assert_eq!((conversation, id), (cid("c1"), cmid("k2")));
    assert!(result.is_ok());
    assert_eq!(
        r.fake.calls(),
        vec![Call::Reply {
            conversation: cid("c1"),
            root: ts("1.0"),
            text: "re".into(),
            broadcast: true,
            id: cmid("k2"),
        }]
    );

    r.fake.fail_next(Op::Reply, err());
    let Settled::Input(Input::SendFinished { result, .. }) = r.run(e) else {
        panic!("not finished");
    };
    assert_eq!(result.unwrap_err(), err());
}

#[test]
fn replies_ok_and_error() {
    let r = rig(50);
    let mut reply = msg("c1", "2.0", "re");
    reply.thread_root = Some(ts("1.0"));
    r.fake
        .add_messages(&cid("c1"), vec![msg("c1", "1.0", "root"), reply]);
    let e = Effect::FetchReplies {
        root: mid("c1", "1.0"),
        after: None,
    };
    let Settled::Input(Input::RepliesLoaded { root, page }) = r.run(e.clone()) else {
        panic!("not loaded");
    };
    assert_eq!(root, mid("c1", "1.0"));
    assert_eq!(texts(&page.messages), ["root", "re"]);

    r.fake.fail_next(Op::Replies, err());
    let Settled::Failed { effect, error } = r.run(e) else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::FetchReplies { after: None, .. }));
    assert_eq!(error, Some(err()));
}

#[test]
fn react_ok_and_error() {
    let r = rig(50);
    let e = Effect::CallReact {
        id: mid("c1", "1.0"),
        emoji: emoji(),
        add: true,
    };
    let Settled::Input(Input::ReactFinished {
        id,
        emoji: got,
        add,
        result,
    }) = r.run(e.clone())
    else {
        panic!("not finished");
    };
    assert_eq!((id, got, add), (mid("c1", "1.0"), emoji(), true));
    assert!(result.is_ok());
    assert_eq!(
        r.fake.calls(),
        vec![Call::React {
            id: mid("c1", "1.0"),
            emoji: emoji(),
            add: true,
        }]
    );

    r.fake.fail_next(Op::React, err());
    let Settled::Input(Input::ReactFinished { result, .. }) = r.run(e) else {
        panic!("not finished");
    };
    assert_eq!(result.unwrap_err(), err());
}

#[test]
fn edit_ok_and_error() {
    let r = rig(50);
    let e = Effect::CallEdit {
        id: mid("c1", "1.0"),
        text: Arc::from("new"),
    };
    assert!(matches!(r.run(e.clone()), Settled::Done));
    assert_eq!(
        r.fake.calls(),
        vec![Call::Edit {
            id: mid("c1", "1.0"),
            text: "new".into(),
        }]
    );
    r.fake.fail_next(Op::Edit, err());
    let Settled::Failed { effect, error } = r.run(e) else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::CallEdit { .. }));
    assert_eq!(error, Some(err()));
    assert_eq!(r.fake.calls().len(), 1);
}

#[test]
fn delete_ok_and_error() {
    let r = rig(50);
    let e = Effect::CallDelete {
        id: mid("c1", "1.0"),
    };
    assert!(matches!(r.run(e.clone()), Settled::Done));
    assert_eq!(r.fake.calls(), vec![Call::Delete(mid("c1", "1.0"))]);
    r.fake.fail_next(Op::Delete, err());
    let Settled::Failed { effect, error } = r.run(e) else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::CallDelete { .. }));
    assert_eq!(error, Some(err()));
}

#[test]
fn delete_file_marks_the_file_deleted_on_success_and_fails_with_the_effect() {
    let r = rig_with(
        50,
        domain::Capabilities {
            delete_files: true,
            ..Default::default()
        },
    );
    let file = domain::FileId(Arc::from("F1"));
    let e = Effect::CallDeleteFile { file: file.clone() };
    let Settled::Input(Input::Provider(domain::ProviderEvent::FileDeleted(done))) =
        r.run(e.clone())
    else {
        panic!("not applied as a deleted file");
    };
    assert_eq!(done, file);
    assert_eq!(r.fake.calls(), vec![Call::DeleteFile(file)]);
    r.fake.fail_next(Op::DeleteFile, err());
    let Settled::Failed { effect, error } = r.run(e) else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::CallDeleteFile { .. }));
    assert_eq!(error, Some(err()));
}

#[test]
fn mark_thread_read_ok_and_error() {
    let r = rig(50);
    let e = Effect::MarkThreadRead {
        root: mid("c1", "1.0"),
        ts: ts("5.0"),
    };
    assert!(matches!(r.run(e.clone()), Settled::Done));
    assert_eq!(
        r.fake.calls(),
        vec![Call::MarkThreadRead {
            conversation: cid("c1"),
            root: ts("1.0"),
            ts: ts("5.0"),
        }]
    );
    r.fake.fail_next(Op::MarkThreadRead, err());
    let Settled::Failed { effect, error } = r.run(e) else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::MarkThreadRead { .. }));
    assert_eq!(error, Some(err()));
}

#[test]
fn custom_emoji_ok_and_error() {
    let r = rig(50);
    let Settled::Input(Input::CustomEmojiLoaded(all)) = r.run(Effect::FetchCustomEmoji) else {
        panic!("not loaded");
    };
    assert!(all.is_empty());
    r.fake.fail_next(Op::CustomEmoji, err());
    let Settled::Failed { effect, error } = r.run(Effect::FetchCustomEmoji) else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::FetchCustomEmoji));
    assert_eq!(error, Some(err()));
}

#[test]
fn app_commands_ok_and_error() {
    let r = rig_with(
        50,
        domain::Capabilities {
            app_commands: true,
            ..Default::default()
        },
    );
    r.fake.add_app_command(domain::AppCommand {
        name: "echo".into(),
        description: String::new(),
        usage: String::new(),
        app: "Echo".into(),
        key: "A1".into(),
    });
    let Settled::Input(Input::AppCommandsLoaded(all)) = r.run(Effect::FetchAppCommands) else {
        panic!("not loaded");
    };
    assert_eq!(all.len(), 1);
    r.fake.fail_next(Op::AppCommands, err());
    let Settled::Failed { effect, error } = r.run(Effect::FetchAppCommands) else {
        panic!("not failed");
    };
    assert!(matches!(effect, Effect::FetchAppCommands));
    assert_eq!(error, Some(err()));
}

#[test]
fn running_an_app_command_is_a_direct_call_that_is_not_retried() {
    let r = rig_with(
        50,
        domain::Capabilities {
            app_commands: true,
            ..Default::default()
        },
    );
    let cmd = domain::AppCommand {
        name: "echo".into(),
        description: String::new(),
        usage: String::new(),
        app: "Echo".into(),
        key: "A1".into(),
    };
    r.fake
        .set_app_command_error(Some(domain::AppCommandError::NoAnswer));
    let failed = futures::executor::block_on(effects::run_app_command(
        &*r.fake,
        &cid("c1"),
        None,
        &cmd,
        "hi",
    ));
    assert_eq!(failed, Err(domain::AppCommandError::NoAnswer));
    assert!(r.fake.calls().is_empty());
    r.fake.set_app_command_error(None);
    futures::executor::block_on(effects::run_app_command(
        &*r.fake,
        &cid("c1"),
        None,
        &cmd,
        "hi",
    ))
    .unwrap();
    assert_eq!(r.fake.calls().len(), 1);
}

#[test]
fn user_groups_ok() {
    let r = rig(50);
    let Settled::Input(Input::UserGroupsLoaded(all)) = r.run(Effect::FetchUserGroups) else {
        panic!("not loaded");
    };
    assert!(all.is_empty());
    assert!(r.fake.calls().is_empty());
}

#[test]
fn user_groups_failure_settles_the_reducer_wait() {
    let r = rig(50);
    r.fake.fail_next(Op::UserGroups, err());
    let Settled::InputFailed {
        input: Input::UserGroupsFailed,
        error: Some(e),
    } = r.run(Effect::FetchUserGroups)
    else {
        panic!("not a failed group read");
    };
    assert_eq!(e, err());
}

/// A provider that accepts every write the table below makes.
fn open() -> Rig {
    rig_with(
        50,
        domain::Capabilities {
            scheduled_send: true,
            reminders: true,
            reminder_snooze: true,
            status: true,
            presence: true,
            presence_watch: true,
            open_direct: true,
            dnd: true,
            live_calls: true,
            live_call_invite: true,
            pins: true,
            saved: true,
            saved_manage: true,
            saved_archive: true,
            bookmarks: true,
            thread_follow: true,
            notify_prefs: true,
            channel_admin: true,
            remove_member: true,
            conversation_stars: true,
            thread_inbox: true,
            member_lookup: true,
            conversation_lookup: true,
            ..Default::default()
        },
    )
}

fn prefs() -> domain::ConversationPrefs {
    domain::ConversationPrefs {
        level: domain::NotifyLevel::default(),
        muted: true,
    }
}

#[test]
fn every_call_reaches_the_provider_as_that_call() {
    let sched = domain::ScheduledMessage {
        id: domain::ScheduleId("s1".into()),
        conversation: cid("c1"),
        thread: None,
        text: "t".into(),
        post_at: 9,
    };
    let table: Vec<(ProviderCall, Call)> = vec![
        (
            ProviderCall::Schedule {
                conversation: cid("c1"),
                thread: Some(ts("1.0")),
                text: "hi".into(),
                post_at: 9,
            },
            Call::Schedule {
                conversation: cid("c1"),
                thread: Some(ts("1.0")),
                text: "hi".into(),
                post_at: 9,
            },
        ),
        (
            ProviderCall::DeleteScheduled(sched),
            Call::DeleteScheduled(domain::ScheduleId("s1".into())),
        ),
        (
            ProviderCall::AddReminder {
                text: "tea".into(),
                when: "in 5".into(),
                due: None,
                user: Some(uid("u2")),
            },
            Call::AddReminder {
                text: "tea".into(),
                when: "in 5".into(),
                due: None,
                user: Some(uid("u2")),
            },
        ),
        (
            ProviderCall::SnoozeReminder {
                id: domain::ReminderId("r1".into()),
                until: 900,
            },
            Call::SnoozeReminder {
                id: domain::ReminderId("r1".into()),
                until: 900,
            },
        ),
        (
            ProviderCall::CompleteReminder(domain::ReminderId("r1".into())),
            Call::CompleteReminder(domain::ReminderId("r1".into())),
        ),
        (
            ProviderCall::DeleteReminder(domain::ReminderId("r1".into())),
            Call::DeleteReminder(domain::ReminderId("r1".into())),
        ),
        (ProviderCall::SetStatus(None), Call::SetStatus(None)),
        (
            ProviderCall::SetPresence(domain::PresenceSetting::Away),
            Call::SetPresence(domain::PresenceSetting::Away),
        ),
        (
            ProviderCall::WatchPresence(vec![uid("u2")]),
            Call::WatchPresence(vec![uid("u2")]),
        ),
        (
            ProviderCall::OpenDirect(uid("u2")),
            Call::OpenDirect(uid("u2")),
        ),
        (ProviderCall::Snooze(30), Call::Snooze(30)),
        (ProviderCall::EndSnooze, Call::EndSnooze),
        (
            ProviderCall::SetNotifyPrefs {
                conversation: cid("c1"),
                prefs: prefs(),
            },
            Call::SetNotifyPrefs {
                conversation: cid("c1"),
                prefs: prefs(),
            },
        ),
        (
            ProviderCall::DeclineLiveCall {
                conversation: cid("c1"),
                id: domain::LiveCallId("h1".into()),
            },
            Call::DeclineLiveCall {
                conversation: cid("c1"),
                id: domain::LiveCallId("h1".into()),
            },
        ),
        (
            ProviderCall::InviteToLiveCall {
                conversation: cid("c1"),
                id: domain::LiveCallId("h1".into()),
                users: vec![uid("u2")],
            },
            Call::InviteToLiveCall {
                conversation: cid("c1"),
                id: domain::LiveCallId("h1".into()),
                users: vec![uid("u2")],
            },
        ),
        (
            ProviderCall::SetPinned {
                id: mid("c1", "1.0"),
                pinned: true,
            },
            Call::SetPinned {
                id: mid("c1", "1.0"),
                pinned: true,
            },
        ),
        (
            ProviderCall::SetSaved {
                id: mid("c1", "1.0"),
                saved: true,
            },
            Call::SetSaved {
                id: mid("c1", "1.0"),
                saved: true,
            },
        ),
        (
            ProviderCall::UpdateSaved {
                id: mid("c1", "1.0"),
                change: SavedChange {
                    done: Some(true),
                    ..Default::default()
                },
            },
            Call::UpdateSaved {
                id: mid("c1", "1.0"),
                change: SavedChange {
                    done: Some(true),
                    ..Default::default()
                },
            },
        ),
        (
            ProviderCall::AddBookmark {
                conversation: cid("c1"),
                title: "t".into(),
                link: "https://example.test".into(),
            },
            Call::AddBookmark {
                conversation: cid("c1"),
                title: "t".into(),
                link: "https://example.test".into(),
            },
        ),
        (
            ProviderCall::EditBookmark {
                conversation: cid("c1"),
                id: domain::BookmarkId("b1".into()),
                title: "t2".into(),
                link: "https://example.test/2".into(),
            },
            Call::EditBookmark {
                conversation: cid("c1"),
                id: domain::BookmarkId("b1".into()),
                title: "t2".into(),
                link: "https://example.test/2".into(),
            },
        ),
        (
            ProviderCall::RemoveBookmark {
                conversation: cid("c1"),
                id: domain::BookmarkId("b1".into()),
            },
            Call::RemoveBookmark {
                conversation: cid("c1"),
                id: domain::BookmarkId("b1".into()),
            },
        ),
        (
            ProviderCall::SetThreadFollowed {
                root: mid("c1", "1.0"),
                follow: true,
                last_read: Some(ts("2.0")),
            },
            Call::SetThreadFollowed {
                root: mid("c1", "1.0"),
                follow: true,
            },
        ),
        (
            ProviderCall::SetConversationStarred {
                conversation: cid("c1"),
                starred: true,
            },
            Call::SetConversationStarred {
                conversation: cid("c1"),
                starred: true,
            },
        ),
    ];
    for (call, expected) in table {
        let r = open();
        let label = format!("{call:?}");
        let Settled::Input(Input::CallFinished { result, .. }) = r.run(Effect::Call(call)) else {
            panic!("{label}: not settled with an input");
        };
        assert!(result.is_ok(), "{label}: {result:?}");
        assert_eq!(r.fake.calls(), vec![expected], "{label}");
    }
}

#[test]
fn every_admin_call_reaches_the_provider_as_that_call() {
    use domain::AdminCall;
    let table = vec![
        AdminCall::Create {
            name: "new".into(),
            private: true,
        },
        AdminCall::Join(cid("c1")),
        AdminCall::Leave(cid("c1")),
        AdminCall::Archive(cid("c1")),
        AdminCall::Unarchive(cid("c1")),
        AdminCall::Rename {
            conversation: cid("c1"),
            name: "renamed".into(),
        },
        AdminCall::SetTopic {
            conversation: cid("c1"),
            topic: "topic".into(),
        },
        AdminCall::SetPurpose {
            conversation: cid("c1"),
            purpose: "purpose".into(),
        },
        AdminCall::Invite {
            conversation: cid("c1"),
            users: vec![uid("u2")],
        },
        AdminCall::Remove {
            conversation: cid("c1"),
            user: uid("u2"),
        },
    ];
    for a in table {
        let r = open();
        let label = format!("{a:?}");
        let Settled::Input(Input::CallFinished { call, result }) =
            r.run(Effect::Call(ProviderCall::Admin(a.clone())))
        else {
            panic!("{label}: not settled with an input");
        };
        assert!(matches!(call, ProviderCall::Admin(_)), "{label}");
        assert!(result.is_ok(), "{label}: {result:?}");
        assert_eq!(r.fake.calls(), vec![Call::Admin(a)], "{label}");
    }

    // A failing admin write comes back as the error, whatever its kind.
    let r = open();
    r.fake.fail_next(Op::Admin, err());
    let Settled::Input(Input::CallFinished { result, .. }) = r.run(Effect::Call(
        ProviderCall::Admin(AdminCall::Join(cid("c1"))),
    )) else {
        panic!("not settled with an input");
    };
    assert_eq!(result.unwrap_err(), err());
}

#[test]
fn every_load_asks_the_provider_once_and_answers_as_that_load() {
    let table: Vec<(Load, &str)> = vec![
        (Load::Scheduled, "Scheduled("),
        (Load::Reminders, "Reminders("),
        (Load::Dnd, "Dnd("),
        (Load::DndUsers(vec![uid("u2")]), "DndUsers("),
        (Load::NotifyPrefs, "NotifyPrefs("),
        (Load::Profile(uid("u1")), "Profile("),
        (Load::LiveCalls, "LiveCalls("),
        (Load::Pins(cid("c1")), "Pins("),
        (Load::Bookmarks(cid("c1")), "Bookmarks("),
        (
            Load::Saved {
                filter: SavedFilter::InProgress,
                cursor: None,
            },
            "Saved(",
        ),
        (Load::ThreadInbox { cursor: None }, "ThreadInbox("),
        (Load::Message(mid("c1", "1.0")), "Message("),
        (Load::Conversation(cid("c1")), "Conversation("),
        (Load::Members(vec![uid("u1")]), "Members {"),
        (
            Load::ConversationMembers(cid("c1")),
            "ConversationMembers {",
        ),
    ];
    for (load, prefix) in table {
        let r = open();
        let label = format!("{load:?}");
        let setup = r.fake.clone();
        setup.set_profile(domain::Profile {
            user: uid("u1"),
            display_name: "Ann".into(),
            own_display_name: Default::default(),
            real_name: "Ann".into(),
            title: None,
            pronouns: None,
            tz: None,
            status: None,
            email: None,
            phone: None,
            fields: Vec::new(),
            image: None,
            is_bot: false,
            deleted: false,
        });
        setup.add_member(domain::test_support::member("u1", "Ann"));
        setup.add_lookup_member(domain::test_support::member("u2", "Bo"));
        setup.add_conversation(domain::test_support::conv("c1", "general"));
        setup.add_messages(&cid("c1"), vec![msg("c1", "1.0", "a")]);
        let before = r.fake.request_count();
        let Settled::Input(Input::Loaded(result)) = r.run(Effect::Load(load)) else {
            panic!("{label}: not settled with a load");
        };
        let loaded = result.unwrap_or_else(|(_, e)| panic!("{label}: {e:?}"));
        let shown = format!("{loaded:?}");
        assert!(shown.starts_with(prefix), "{label}: {shown}");
        assert!(r.fake.request_count() > before, "{label}");
    }
}

#[test]
fn activity_load_and_mark_read_reach_the_provider() {
    let r = rig_with(
        50,
        domain::Capabilities {
            activity: true,
            ..Default::default()
        },
    );
    let item = domain::ActivityItem {
        key: Arc::from("a"),
        kind: domain::ActivityKind::Mention,
        at: ts("1.1"),
        unread: true,
        conversation: cid("c1"),
        message: None,
        thread: None,
        actor: None,
        reaction: None,
        count: 0,
    };
    r.fake.set_activity(vec![item.clone()]);
    let Settled::Input(Input::Loaded(Ok(Loaded::Activity(page)))) =
        r.run(Effect::Load(Load::Activity { cursor: None }))
    else {
        panic!("not a loaded feed");
    };
    assert_eq!(page.items, vec![item.clone()]);
    let Settled::Input(Input::CallFinished { result, .. }) =
        r.run(Effect::Call(ProviderCall::MarkActivityRead(item)))
    else {
        panic!("not a finished call");
    };
    assert!(result.is_ok());
    assert_eq!(
        r.fake.calls(),
        vec![Call::MarkActivityRead {
            key: Arc::from("a")
        }]
    );
}

fn older_fx(before: &str) -> Effect {
    Effect::FetchOlder {
        conversation: cid("c1"),
        before: ts(before),
    }
}

fn keep(r: &Rig, ms: Vec<domain::Message>) {
    futures::executor::block_on(r.store.apply(
        &r.runner.workspace,
        PersistOp::Messages {
            conversation: cid("c1"),
            messages: ms,
        },
    ))
    .expect("stored");
}

#[test]
fn older_from_the_store_asks_nothing_of_the_provider() {
    let r = rig(50);
    keep(
        &r,
        vec![
            msg("c1", "1.0", "a"),
            msg("c1", "2.0", "b"),
            msg("c1", "3.0", "c"),
        ],
    );
    let Settled::Input(Input::OlderLoaded {
        conversation,
        before,
        page,
    }) = r.run(older_fx("3.0"))
    else {
        panic!("not an older page");
    };
    assert_eq!((conversation, before), (cid("c1"), ts("3.0")));
    assert_eq!(texts(&page.messages), ["a", "b"]);
    assert!(page.has_more);
    assert_eq!(r.fake.request_count(), 0);
}

#[test]
fn older_from_the_provider_when_the_store_has_nothing_below() {
    let r = rig(2);
    r.fake.add_messages(
        &cid("c1"),
        vec![
            msg("c1", "1.0", "a"),
            msg("c1", "2.0", "b"),
            msg("c1", "3.0", "c"),
        ],
    );
    let Settled::Input(Input::OlderLoaded { before, page, .. }) = r.run(older_fx("3.0")) else {
        panic!("not an older page");
    };
    assert_eq!(before, ts("3.0"));
    assert_eq!(texts(&page.messages), ["a", "b"]);
}

#[test]
fn older_provider_error_tells_the_reducer() {
    let r = rig(2);
    r.fake.fail_next(Op::History, err());
    let Settled::InputFailed { input, error } = r.run(older_fx("3.0")) else {
        panic!("not failed");
    };
    assert!(matches!(input, Input::OlderFailed { conversation } if conversation == cid("c1")));
    assert_eq!(error, Some(err()));
}

fn with_hole(r: &Rig) {
    keep(
        r,
        vec![
            msg("c1", "1.0", "a"),
            msg("c1", "2.0", "b"),
            msg("c1", "8.0", "h"),
            msg("c1", "9.0", "i"),
        ],
    );
    futures::executor::block_on(r.store.apply(
        &r.runner.workspace,
        PersistOp::AddGap(domain::Gap {
            conversation: cid("c1"),
            after: ts("2.0"),
            before: ts("8.0"),
        }),
    ))
    .expect("gap stored");
    r.fake.add_messages(
        &cid("c1"),
        vec![msg("c1", "3.0", "x"), msg("c1", "4.0", "y")],
    );
}

#[test]
fn older_across_a_hole_fills_it_then_lets_load_more_go() {
    let r = rig(50);
    with_hole(&r);
    let Settled::Inputs(inputs) = r.run(older_fx("8.0")) else {
        panic!("not a hole fill");
    };
    let [
        Input::GapPageLoaded {
            after,
            before,
            page,
            ..
        },
        Input::OlderFailed { conversation },
    ] = &inputs[..]
    else {
        panic!("gap page then the older release: {inputs:?}");
    };
    assert_eq!((after, before), (&Some(ts("2.0")), &ts("8.0")));
    assert_eq!(texts(&page.messages), ["y", "x"]);
    assert_eq!(conversation, &cid("c1"));
}

#[test]
fn older_across_a_hole_error_tells_the_reducer() {
    let r = rig(50);
    with_hole(&r);
    r.fake.fail_next(Op::HistoryBetween, err());
    let Settled::InputFailed { input, error } = r.run(older_fx("8.0")) else {
        panic!("not failed");
    };
    assert!(matches!(input, Input::OlderFailed { .. }));
    assert_eq!(error, Some(err()));
}
