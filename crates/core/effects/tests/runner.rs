//! `Runner::start` for each round-trip effect: success, provider error and
//! out of reach, with the exact `Settled` and the exact provider calls.

use std::sync::Arc;

use domain::test_support::{Call, Op, cid, cmid, mid, msg, ts, uid};
use domain::{
    CallOutput, Effect, EmojiRef, Input, Load, Loaded, PersistOp, ProviderCall, ProviderError,
};
use effects::Settled;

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
    for e in [
        Effect::MarkRead {
            conversation: cid("c1"),
            ts: ts("1.0"),
        },
        Effect::Persist(PersistOp::DeleteConversation(cid("c1"))),
        Effect::WakeAt(None),
        Effect::Reload(cid("c1")),
    ] {
        let back = r.runner.start(e).err().expect("handed back");
        assert!(matches!(
            back,
            Effect::MarkRead { .. } | Effect::Persist(_) | Effect::WakeAt(None) | Effect::Reload(_)
        ));
    }
    assert_eq!(r.fake.request_count(), 0);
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
    let Settled::Input(Input::HistoryFailed(c)) = r.run(e) else {
        panic!("not failed");
    };
    assert_eq!(c, cid("c1"));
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
fn user_groups_ok() {
    // The fake cannot fail this call (no `Op`), so only the answer is checked.
    let r = rig(50);
    let Settled::Input(Input::UserGroupsLoaded(all)) = r.run(Effect::FetchUserGroups) else {
        panic!("not loaded");
    };
    assert!(all.is_empty());
    assert!(r.fake.calls().is_empty());
}
